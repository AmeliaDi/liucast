//! Minimal COM/FFI helpers shared by the Windows capture backends.
//!
//! Every interface layout mirrors the Windows SDK headers; vtable slot indexes
//! are counted from the `DECLSPEC_XFGVIRT` declarations in `dxgi.h`,
//! `dxgi1_2.h`, `d3d11.h`, `mmdeviceapi.h` and `audioclient.h`. Call sites pass
//! the exact function signature declared by the header to `com_method!`, so the
//! vtable pointer is transmuted to a typed function pointer at compile time.

use std::ffi::c_void;

pub(super) type Hresult = i32;
pub(super) type QueryInterfaceFn =
    unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hresult;
pub(super) type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl Guid {
    pub(super) const fn new(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
        Self {
            data1,
            data2,
            data3,
            data4,
        }
    }
}

macro_rules! com_method {
    ($object:expr, $index:expr, $ty:ty) => {{
        // SAFETY: the caller passes a live COM interface pointer and the exact
        // function-pointer type declared by the interface header for `$index`.
        let vtable = unsafe { *($object as *const *const *const c_void) };
        let slot = unsafe { *vtable.add($index) };
        let function: $ty = unsafe { std::mem::transmute::<*const c_void, $ty>(slot) };
        function
    }};
}
pub(super) use com_method;

/// Owns a COM interface pointer and releases it with `IUnknown::Release`.
pub(super) struct ComPtr(*mut c_void);

impl ComPtr {
    pub(super) fn new(pointer: *mut c_void) -> Option<Self> {
        if pointer.is_null() {
            None
        } else {
            Some(Self(pointer))
        }
    }

    pub(super) fn as_ptr(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let release: ReleaseFn = com_method!(self.0, 2, ReleaseFn);
            // SAFETY: the pointer was returned by a COM method and is owned
            // exclusively by this wrapper.
            unsafe {
                let _ = release(self.0);
            }
        }
    }
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, co_init: u32) -> Hresult;
    fn CoUninitialize();
}

/// Balances `CoInitializeEx` on the current thread when this scope drops.
pub(super) struct ComScope {
    initialized: bool,
}

impl ComScope {
    pub(super) fn enter() -> Result<Self, String> {
        const COINIT_MULTITHREADED: u32 = 0;
        const RPC_E_CHANGED_MODE: u32 = 0x8001_0106;
        // SAFETY: COM is initialized for the dedicated capture thread only.
        let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_MULTITHREADED) };
        if hr >= 0 {
            Ok(Self { initialized: true })
        } else if hr as u32 == RPC_E_CHANGED_MODE {
            // The thread already lives in a different apartment; COM still works.
            Ok(Self { initialized: false })
        } else {
            Err(format!("CoInitializeEx failed: hr=0x{:08X}", hr as u32))
        }
    }
}

impl Drop for ComScope {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: balances the successful CoInitializeEx from `enter`.
            unsafe {
                CoUninitialize();
            }
        }
    }
}
