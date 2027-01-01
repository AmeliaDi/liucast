#[cfg(target_os = "linux")]
mod platform {
    use crate::CaptureBackend;

    pub(crate) fn backends() -> Vec<Box<dyn CaptureBackend>> {
        crate::linux::backends()
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use crate::CaptureBackend;

    pub(crate) fn backends() -> Vec<Box<dyn CaptureBackend>> {
        crate::windows::backends()
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod platform {
    use crate::{
        CaptureAvailability, CaptureBackend, CaptureBackendInfo, CaptureBackendKind,
        NativeCaptureBackend,
    };

    fn pending(
        kind: CaptureBackendKind,
        name: &str,
        video: bool,
        audio: bool,
        reason: &str,
    ) -> Box<dyn CaptureBackend> {
        Box::new(NativeCaptureBackend {
            info: CaptureBackendInfo {
                kind,
                name: name.into(),
                video,
                audio,
                availability: CaptureAvailability::Pending,
                reason: reason.into(),
            },
        })
    }

    pub(crate) fn backends() -> Vec<Box<dyn CaptureBackend>> {
        vec![
            pending(
                CaptureBackendKind::ScreenCaptureKit,
                "ScreenCaptureKit",
                true,
                false,
                "Pending: macOS ScreenCaptureKit backend is not implemented",
            ),
            pending(
                CaptureBackendKind::CoreAudio,
                "Core Audio",
                false,
                true,
                "Pending: macOS Core Audio backend is not implemented",
            ),
        ]
    }
}

pub(crate) use platform::backends;
