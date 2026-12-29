//! Minimal `dlopen`/`dlsym` wrapper for optional Linux runtimes.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::mem::size_of;
use std::ptr;

const RTLD_NOW: c_int = 2;

#[cfg_attr(not(target_env = "musl"), link(name = "dl"))]
unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
    fn dlerror() -> *const c_char;
}

pub(crate) struct Library {
    handle: *mut c_void,
}

// SAFETY: a dlopen handle is process-global and this wrapper owns it
// exclusively. Function pointers obtained from it stay valid while it lives;
// no code unloads the library while a capture session holds it.
unsafe impl Send for Library {}

impl Library {
    pub(crate) fn open(name: &str) -> Result<Self, String> {
        let name = CString::new(name).map_err(|_| "library name contains NUL".to_string())?;
        // SAFETY: `name` is a valid NUL-terminated string for the call.
        let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
        if handle.is_null() {
            let error = dynamic_loader_error("load library");
            liucast_log::warn!(
                "capture::dl",
                "dlopen failed lib={} error={error}",
                name.to_string_lossy()
            );
            return Err(error);
        }
        liucast_log::debug!("capture::dl", "dlopen ok lib={}", name.to_string_lossy());
        Ok(Self { handle })
    }

    pub(crate) unsafe fn symbol<T: Copy>(&self, name: &str) -> Result<T, String> {
        if size_of::<T>() != size_of::<*mut c_void>() {
            return Err(format!(
                "internal function-pointer size mismatch for {name}"
            ));
        }
        let name = CString::new(name).map_err(|_| "symbol name contains NUL".to_string())?;
        // SAFETY: dlerror is cleared before dlsym; the handle is live.
        unsafe {
            let _ = dlerror();
        }
        // SAFETY: the library handle is live and `name` is NUL-terminated.
        let symbol = unsafe { dlsym(self.handle, name.as_ptr()) };
        // SAFETY: dlerror returns null or a thread-local NUL-terminated string.
        let error = unsafe { dlerror() };
        if !error.is_null() {
            // SAFETY: checked non-null above.
            let message = unsafe { CStr::from_ptr(error) }
                .to_string_lossy()
                .into_owned();
            return Err(format!("{name:?}: {message}"));
        }
        if symbol.is_null() {
            return Err(format!("{} resolved to null", name.to_string_lossy()));
        }
        // SAFETY: the caller requested the exact C signature exported by the
        // library; the pointer-size check above validates representation.
        Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&symbol) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: this object uniquely owns the live handle.
            let _ = unsafe { dlclose(self.handle) };
            self.handle = ptr::null_mut();
            liucast_log::debug!("capture::dl", "dlclose");
        }
    }
}

fn dynamic_loader_error(operation: &str) -> String {
    // SAFETY: dlerror returns null or a valid C string.
    let error = unsafe { dlerror() };
    if error.is_null() {
        operation.to_string()
    } else {
        // SAFETY: checked non-null above.
        format!(
            "{operation}: {}",
            unsafe { CStr::from_ptr(error) }.to_string_lossy()
        )
    }
}

pub(crate) fn library_available(library: &str, required_symbols: &[&str]) -> bool {
    // Availability of a shared library and its exported symbols is a property
    // of the running process image and cannot change at runtime (the libraries
    // are never unloaded while the process lives). Probing with dlopen+dlsym on
    // every call was a measurable cost: the UI snapshot path calls this per
    // frame, which produced ~646 dlopen/dlclose cycles in 7 minutes of QA.
    // Cache the result per (library, required symbols) pair.
    let key = probe_key(library, required_symbols);
    let cache = library_cache();
    if let Ok(guard) = cache.lock() {
        if let Some(available) = guard.get(&key) {
            return *available;
        }
    }
    let available = library_available_uncached(library, required_symbols);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, available);
    }
    available
}

fn probe_key(library: &str, required_symbols: &[&str]) -> String {
    let mut key = String::with_capacity(library.len() + required_symbols.len() * 16);
    key.push_str(library);
    key.push('\0');
    for symbol in required_symbols {
        key.push_str(symbol);
        key.push('\0');
    }
    key
}

fn library_cache() -> &'static std::sync::Mutex<std::collections::BTreeMap<String, bool>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeMap<String, bool>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
}

fn library_available_uncached(library: &str, required_symbols: &[&str]) -> bool {
    let Ok(handle) = Library::open(library) else {
        return false;
    };
    for symbol in required_symbols {
        let Ok(name) = CString::new(*symbol) else {
            return false;
        };
        // SAFETY: the handle is live and `name` is NUL-terminated.
        let found = unsafe { dlsym(handle.handle, name.as_ptr()) };
        if found.is_null() {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_probes_reuse_the_cached_result_without_reopening() {
        // A missing library must report false every time; the second call is
        // served from the cache and must not reopen the library.
        let name = "libliucast_definitely_missing_qa_0.0.0.so.0";
        assert!(!library_available(name, &["qa_symbol"]));
        assert!(!library_available(name, &["qa_symbol"]));
        assert!(library_cache()
            .lock()
            .unwrap()
            .contains_key(&probe_key(name, &["qa_symbol"])));
        // Different symbol sets are independent cache entries.
        assert!(!library_available(name, &["other_symbol"]));
        assert_eq!(
            library_cache()
                .lock()
                .unwrap()
                .get(&probe_key(name, &["other_symbol"])),
            Some(&false)
        );
    }

    #[test]
    fn present_libc_resolves_and_is_cached_true() {
        // libc is always loaded; looking up a well-known symbol must succeed
        // and be memoized as available.
        assert!(library_available("libc.so.6", &["malloc"]));
        assert_eq!(
            library_cache()
                .lock()
                .unwrap()
                .get(&probe_key("libc.so.6", &["malloc"])),
            Some(&true)
        );
    }
}
