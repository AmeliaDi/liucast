use super::CaptureBackend;
#[cfg(target_os = "windows")]
use super::{CaptureAvailability, CaptureBackendInfo, CaptureBackendKind, NativeCaptureBackend};

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    pub(crate) fn backends() -> Vec<Box<dyn CaptureBackend>> {
        crate::linux::backends()
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
    }

    fn library_exists(name: &str) -> bool {
        let wide: Vec<u16> = std::ffi::OsStr::new(name)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: the string is NUL-terminated and the module is freed.
        unsafe {
            let module = LoadLibraryW(wide.as_ptr());
            if module.is_null() {
                return false;
            }
            let _ = FreeLibrary(module);
            true
        }
    }

    fn backend(
        kind: CaptureBackendKind,
        name: &str,
        video: bool,
        audio: bool,
        detected: bool,
        detected_reason: &str,
        missing_reason: &str,
    ) -> Box<dyn CaptureBackend> {
        Box::new(NativeCaptureBackend {
            info: CaptureBackendInfo {
                kind,
                name: name.into(),
                video,
                audio,
                availability: if detected {
                    CaptureAvailability::Detected
                } else {
                    CaptureAvailability::Unavailable
                },
                reason: if detected {
                    detected_reason.into()
                } else {
                    missing_reason.into()
                },
            },
        })
    }

    pub(crate) fn backends() -> Vec<Box<dyn CaptureBackend>> {
        let dxgi = library_exists("dxgi.dll") && library_exists("d3d11.dll");
        let wgc = library_exists("combase.dll");
        let wasapi = library_exists("mmdevapi.dll") || library_exists("AUDIOSES.dll");
        vec![
            backend(
                CaptureBackendKind::DxgiDesktopDuplication,
                "DXGI Desktop Duplication probe",
                true,
                false,
                dxgi,
                "DXGI/D3D11 runtime detected; Desktop Duplication session is not implemented",
                "DXGI/D3D11 runtime not found",
            ),
            backend(
                CaptureBackendKind::WindowsGraphicsCapture,
                "Windows.Graphics.Capture probe",
                true,
                false,
                wgc,
                "WGC runtime detected; capture item/frame pool is not implemented",
                "WGC runtime not found",
            ),
            backend(
                CaptureBackendKind::Wasapi,
                "WASAPI audio probe",
                false,
                true,
                wasapi,
                "WASAPI runtime detected; audio client/capture is not implemented",
                "WASAPI runtime not found",
            ),
        ]
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod platform {
    use super::*;

    pub(crate) fn backends() -> Vec<Box<dyn CaptureBackend>> {
        Vec::new()
    }
}

pub(crate) use platform::backends;
