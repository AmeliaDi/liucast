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
    use crate::CaptureBackend;

    pub(crate) fn backends() -> Vec<Box<dyn CaptureBackend>> {
        Vec::new()
    }
}

pub(crate) use platform::backends;
