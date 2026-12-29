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
