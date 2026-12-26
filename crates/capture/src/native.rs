use super::{
    CaptureAvailability, CaptureBackend, CaptureBackendInfo, CaptureBackendKind,
    NativeCaptureBackend,
};

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    fn path_exists(path: impl AsRef<std::path::Path>) -> bool {
        path.as_ref().exists()
    }

    fn runtime_file(name: &str) -> bool {
        std::env::var_os("XDG_RUNTIME_DIR")
            .map(|directory| std::path::PathBuf::from(directory).join(name).exists())
            .unwrap_or(false)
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
        let pipewire = std::env::var_os("PIPEWIRE_REMOTE").is_some() || runtime_file("pipewire-0");
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some() || runtime_file("wayland-0");
        let drm = path_exists("/dev/dri");
        let v4l2 = std::fs::read_dir("/dev")
            .ok()
            .into_iter()
            .flat_map(|entries| entries.filter_map(Result::ok))
            .any(|entry| entry.file_name().to_string_lossy().starts_with("video"));
        let alsa = path_exists("/dev/snd");
        vec![
            backend(
                CaptureBackendKind::PipeWire,
                "PipeWire capture probe",
                true,
                true,
                pipewire,
                "PipeWire socket detected; portal/node negotiation and DMA-BUF import are not implemented",
                "PipeWire socket not found",
            ),
            backend(
                CaptureBackendKind::WaylandPortal,
                "xdg-desktop-portal Wayland probe",
                true,
                false,
                wayland,
                "Wayland session detected; screencast portal/PipeWire session is not implemented",
                "Wayland session not found",
            ),
            backend(
                CaptureBackendKind::DrmKms,
                "DRM/KMS capture probe",
                true,
                false,
                drm,
                "DRM device detected; plane/framebuffer capture is not implemented",
                "DRM device not found",
            ),
            backend(
                CaptureBackendKind::V4l2,
                "V4L2 camera probe",
                true,
                false,
                v4l2,
                "V4L2 device detected; streaming/ioctl capture is not implemented",
                "no /dev/video* device found",
            ),
            backend(
                CaptureBackendKind::Alsa,
                "ALSA audio probe",
                false,
                true,
                alsa,
                "ALSA device tree detected; PCM capture is not implemented",
                "/dev/snd not found",
            ),
        ]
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
