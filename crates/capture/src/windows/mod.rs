//! Windows capture backends: DXGI Desktop Duplication video, WASAPI audio and
//! an honest `Detected` probe for Windows.Graphics.Capture.
//!
//! DXGI and WASAPI are `Live`: `open_video`/`open_audio` spawn a dedicated COM
//! thread that captures frames/buffers into a bounded queue. WGC stays
//! `Detected` because the capture item/frame pool requires WinRT activation
//! that this build does not implement yet.

mod com;
mod dxgi;
mod wasapi;

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;

use crate::{
    AudioCaptureSettings, AudioCaptureSource, CaptureAvailability, CaptureBackend,
    CaptureBackendInfo, CaptureBackendKind, CaptureError, NativeCaptureBackend,
    VideoCaptureSettings, VideoCaptureSource,
};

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

fn backend_info(
    kind: CaptureBackendKind,
    name: &str,
    video: bool,
    audio: bool,
    live: bool,
    live_reason: &str,
    missing_reason: &str,
) -> CaptureBackendInfo {
    CaptureBackendInfo {
        kind,
        name: name.into(),
        video,
        audio,
        availability: if live {
            CaptureAvailability::Live
        } else {
            CaptureAvailability::Unavailable
        },
        reason: if live {
            live_reason.into()
        } else {
            missing_reason.into()
        },
    }
}

struct DxgiBackend {
    info: CaptureBackendInfo,
}

impl CaptureBackend for DxgiBackend {
    fn info(&self) -> CaptureBackendInfo {
        self.info.clone()
    }

    fn open_video(
        &self,
        settings: &VideoCaptureSettings,
    ) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
        dxgi::open_dxgi_video(settings)
    }
}

struct WasapiBackend {
    info: CaptureBackendInfo,
}

impl CaptureBackend for WasapiBackend {
    fn info(&self) -> CaptureBackendInfo {
        self.info.clone()
    }

    fn open_audio(
        &self,
        settings: &AudioCaptureSettings,
    ) -> Result<Box<dyn AudioCaptureSource>, CaptureError> {
        wasapi::open_wasapi_audio(settings)
    }
}

fn detected_backend(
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
    let dxgi_runtime = library_exists("dxgi.dll") && library_exists("d3d11.dll");
    let wgc_runtime = library_exists("combase.dll");
    let wasapi_runtime = library_exists("mmdevapi.dll") && library_exists("ole32.dll");
    vec![
        Box::new(DxgiBackend {
            info: backend_info(
                CaptureBackendKind::DxgiDesktopDuplication,
                "DXGI Desktop Duplication",
                true,
                false,
                dxgi_runtime,
                "IDXGIOutputDuplication with D3D11 staging readback (BGRA/RGBA)",
                "dxgi.dll or d3d11.dll not found",
            ),
        }),
        detected_backend(
            CaptureBackendKind::WindowsGraphicsCapture,
            "Windows.Graphics.Capture probe",
            true,
            false,
            wgc_runtime,
            "WGC runtime detected; capture item/frame pool is not implemented",
            "WGC runtime not found",
        ),
        Box::new(WasapiBackend {
            info: backend_info(
                CaptureBackendKind::Wasapi,
                "WASAPI audio capture",
                false,
                true,
                wasapi_runtime,
                "IAudioCaptureClient shared-mode capture (PCM S16_LE; loopback when device contains `loopback`)",
                "mmdevapi.dll or ole32.dll not found",
            ),
        }),
    ]
}
