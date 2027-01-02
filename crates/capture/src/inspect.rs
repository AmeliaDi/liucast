//! Non-invasive peripheral inspect used by `liucast diagnose`.
//!
//! Default cycles never open an xdg-desktop-portal ScreenCast session, never
//! map DRM framebuffers and never start a capture thread. Tokens and restore
//! handles stay inside the portal module and are not copied into these reports.

use crate::CaptureAvailability;
#[cfg(target_os = "windows")]
use crate::{CaptureBackendKind, CaptureRegistry};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DisplayInspect {
    pub portal_wayland: bool,
    pub portal_session_bus: bool,
    pub portal_dbus: bool,
    pub portal_session: bool,
    pub portal_timeout_ms: u32,
    pub portal_width: u32,
    pub portal_height: u32,
    pub portal_stride: u32,
    pub portal_format: u32,
    pub portal_error: String,
    pub pipewire_library: bool,
    pub pipewire_socket: bool,
    pub drm_cards: Vec<DrmCardInspect>,
    pub video_devices: Vec<String>,
    pub dxgi: CaptureAvailability,
    pub wgc: CaptureAvailability,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DrmCardInspect {
    pub path: String,
    pub crtcs: u32,
    pub connectors: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: u32,
    pub master: bool,
    pub error: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioInspect {
    pub library: bool,
    pub device: String,
    pub rate: u32,
    pub channels: u16,
    pub latency_us: u32,
    pub recover: bool,
    pub xruns: u32,
    pub error: String,
    pub wasapi: CaptureAvailability,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PeripheralInspect {
    pub display: DisplayInspect,
    pub audio: AudioInspect,
}

pub fn inspect_peripherals(portal_session: bool) -> PeripheralInspect {
    PeripheralInspect {
        display: inspect_display(portal_session),
        audio: inspect_audio(),
    }
}

#[cfg(target_os = "windows")]
fn backend_availability(kind: CaptureBackendKind) -> CaptureAvailability {
    CaptureRegistry::platform()
        .backends()
        .into_iter()
        .find(|info| info.kind == kind)
        .map(|info| info.availability)
        .unwrap_or(CaptureAvailability::Unavailable)
}

#[cfg(target_os = "linux")]
fn inspect_display(portal_session: bool) -> DisplayInspect {
    let portal = if portal_session {
        crate::linux::inspect_portal_session()
    } else {
        crate::linux::inspect_portal_idle()
    };
    let (pipewire_library, pipewire_socket) = crate::linux::inspect_pipewire();
    let drm_cards = crate::linux::inspect_drm()
        .into_iter()
        .map(|card| DrmCardInspect {
            path: card.path,
            crtcs: card.crtcs,
            connectors: card.connectors,
            width: card.width,
            height: card.height,
            stride: card.stride,
            format: card.format,
            master: card.master,
            error: card.error,
        })
        .collect();
    DisplayInspect {
        portal_wayland: portal.wayland,
        portal_session_bus: portal.session_bus,
        portal_dbus: portal.dbus,
        portal_session: portal.session,
        portal_timeout_ms: portal.timeout_ms,
        portal_width: portal.width,
        portal_height: portal.height,
        portal_stride: portal.stride,
        portal_format: portal.format,
        portal_error: portal.error,
        pipewire_library,
        pipewire_socket,
        drm_cards,
        video_devices: crate::linux::enumerate_video_devices()
            .into_iter()
            .map(|d| d.path.to_string_lossy().into_owned())
            .collect(),
        dxgi: CaptureAvailability::Unavailable,
        wgc: CaptureAvailability::Unavailable,
    }
}

#[cfg(target_os = "windows")]
fn inspect_display(_portal_session: bool) -> DisplayInspect {
    DisplayInspect {
        portal_wayland: false,
        portal_session_bus: false,
        portal_dbus: false,
        portal_session: false,
        portal_timeout_ms: 0,
        portal_width: 0,
        portal_height: 0,
        portal_stride: 0,
        portal_format: 0,
        portal_error: String::new(),
        pipewire_library: false,
        pipewire_socket: false,
        drm_cards: Vec::new(),
        video_devices: Vec::new(),
        dxgi: backend_availability(CaptureBackendKind::DxgiDesktopDuplication),
        wgc: backend_availability(CaptureBackendKind::WindowsGraphicsCapture),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn inspect_display(_portal_session: bool) -> DisplayInspect {
    DisplayInspect {
        portal_wayland: false,
        portal_session_bus: false,
        portal_dbus: false,
        portal_session: false,
        portal_timeout_ms: 0,
        portal_width: 0,
        portal_height: 0,
        portal_stride: 0,
        portal_format: 0,
        portal_error: "Pending: macOS ScreenCaptureKit backend is not implemented".into(),
        pipewire_library: false,
        pipewire_socket: false,
        drm_cards: Vec::new(),
        video_devices: Vec::new(),
        dxgi: CaptureAvailability::Unavailable,
        wgc: CaptureAvailability::Unavailable,
    }
}

#[cfg(target_os = "linux")]
fn inspect_audio() -> AudioInspect {
    let alsa = crate::linux::inspect_alsa();
    AudioInspect {
        library: alsa.library,
        device: alsa.device,
        rate: alsa.rate,
        channels: alsa.channels,
        latency_us: alsa.latency_us,
        recover: alsa.recover,
        xruns: 0,
        error: alsa.error,
        wasapi: CaptureAvailability::Unavailable,
    }
}

#[cfg(target_os = "windows")]
fn inspect_audio() -> AudioInspect {
    let wasapi = backend_availability(CaptureBackendKind::Wasapi);
    AudioInspect {
        library: wasapi != CaptureAvailability::Unavailable,
        device: "wasapi-default".into(),
        rate: if wasapi == CaptureAvailability::Live {
            48_000
        } else {
            0
        },
        channels: if wasapi == CaptureAvailability::Live {
            2
        } else {
            0
        },
        latency_us: 0,
        recover: false,
        xruns: 0,
        error: String::new(),
        wasapi,
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn inspect_audio() -> AudioInspect {
    AudioInspect {
        library: false,
        device: String::new(),
        rate: 0,
        channels: 0,
        latency_us: 0,
        recover: false,
        xruns: 0,
        error: "Pending: macOS Core Audio backend is not implemented".into(),
        wasapi: CaptureAvailability::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_inspect_does_not_open_a_portal_session() {
        let inspect = inspect_peripherals(false);
        assert!(!inspect.display.portal_session);
        assert!(!inspect
            .display
            .portal_error
            .to_ascii_lowercase()
            .contains("token"));
        assert!(!inspect.audio.device.to_ascii_lowercase().contains("token"));
    }
}
