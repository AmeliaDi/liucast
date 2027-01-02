//! Linux capture backends: PipeWire/portal video, DRM/KMS fallback, ALSA audio.

mod alsa;
mod dbus;
mod dl;
mod drm;
mod pipewire;
mod pod;
pub mod v4l2;

use std::path::Path;

use crate::{
    AudioCaptureSettings, AudioCaptureSource, CaptureAvailability, CaptureBackend,
    CaptureBackendInfo, CaptureBackendKind, CaptureError, VideoCaptureSettings, VideoCaptureSource,
};

struct PipeWireBackend {
    info: CaptureBackendInfo,
}

impl CaptureBackend for PipeWireBackend {
    fn info(&self) -> CaptureBackendInfo {
        self.info.clone()
    }

    fn open_video(
        &self,
        settings: &VideoCaptureSettings,
    ) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
        let target = settings
            .source
            .clone()
            .or_else(|| std::env::var("LIOCAST_PIPEWIRE_TARGET").ok())
            .filter(|value| !value.is_empty());
        match target {
            Some(target) => pipewire::open_pipewire_video(settings, Some(&target), None),
            None => Err(CaptureError::NotLive {
                backend: CaptureBackendKind::PipeWire,
                reason: "PipeWire direct capture requires a node id/name in settings.source or LIOCAST_PIPEWIRE_TARGET; use the wayland-portal backend for desktop capture".into(),
            }),
        }
    }
}

struct WaylandPortalBackend {
    info: CaptureBackendInfo,
}

impl CaptureBackend for WaylandPortalBackend {
    fn info(&self) -> CaptureBackendInfo {
        self.info.clone()
    }

    fn open_video(
        &self,
        settings: &VideoCaptureSettings,
    ) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
        pipewire::open_portal_video(settings)
    }
}

struct DrmKmsBackend {
    info: CaptureBackendInfo,
}

impl CaptureBackend for DrmKmsBackend {
    fn info(&self) -> CaptureBackendInfo {
        self.info.clone()
    }

    fn open_video(
        &self,
        settings: &VideoCaptureSettings,
    ) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
        drm::open_drm_kms_video(settings)
    }
}

struct AlsaBackend {
    info: CaptureBackendInfo,
}

impl CaptureBackend for AlsaBackend {
    fn info(&self) -> CaptureBackendInfo {
        self.info.clone()
    }

    fn open_audio(
        &self,
        settings: &AudioCaptureSettings,
    ) -> Result<Box<dyn AudioCaptureSource>, CaptureError> {
        alsa::open_alsa_audio(settings)
    }
}

struct V4l2Backend {
    info: CaptureBackendInfo,
}

impl CaptureBackend for V4l2Backend {
    fn info(&self) -> CaptureBackendInfo {
        self.info.clone()
    }

    fn open_video(
        &self,
        settings: &VideoCaptureSettings,
    ) -> Result<Box<dyn VideoCaptureSource>, CaptureError> {
        v4l2::open_v4l2_video(settings)
    }
}

#[allow(dead_code)]
struct UnsupportedBackend {
    info: CaptureBackendInfo,
}

impl CaptureBackend for UnsupportedBackend {
    fn info(&self) -> CaptureBackendInfo {
        self.info.clone()
    }
}

fn runtime_file(name: &str) -> bool {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(|directory| std::path::PathBuf::from(directory).join(name).exists())
        .unwrap_or(false)
}

fn v4l2_devices() -> bool {
    std::fs::read_dir("/dev")
        .ok()
        .into_iter()
        .flat_map(|entries| entries.filter_map(Result::ok))
        .any(|entry| entry.file_name().to_string_lossy().starts_with("video"))
}

fn drm_cards() -> Vec<std::path::PathBuf> {
    let mut cards: Vec<_> = std::fs::read_dir("/dev/dri")
        .ok()
        .into_iter()
        .flat_map(|entries| entries.filter_map(Result::ok))
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.strip_prefix("card").is_some_and(|suffix| {
                        !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit())
                    })
                })
        })
        .collect();
    cards.sort();
    cards
}

fn drm_openable(cards: &[std::path::PathBuf]) -> bool {
    cards.iter().any(|card| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(card)
            .is_ok()
    })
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

pub(crate) fn backends() -> Vec<Box<dyn CaptureBackend>> {
    let pipewire_lib = dl::library_available(
        "libpipewire-0.3.so.0",
        &[
            "pw_init",
            "pw_stream_new_simple",
            "pw_context_connect_fd",
            "pw_stream_dequeue_buffer",
        ],
    );
    let dbus_lib = dl::library_available(
        "libdbus-1.so.3",
        &[
            "dbus_bus_get_private",
            "dbus_connection_send_with_reply_and_block",
            "dbus_bus_add_match",
        ],
    );
    let asound_lib = dl::library_available(
        "libasound.so.2",
        &[
            "snd_pcm_open",
            "snd_pcm_set_params",
            "snd_pcm_readi",
            "snd_strerror",
        ],
    );

    let pipewire_socket =
        std::env::var_os("PIPEWIRE_REMOTE").is_some() || runtime_file("pipewire-0");
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some() || runtime_file("wayland-0");
    let session_bus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() || runtime_file("bus");
    let cards = drm_cards();
    let drm_live = drm_openable(&cards);
    let alsa_node = Path::new("/dev/snd").is_dir();
    let v4l2 = v4l2_devices();

    let pipewire_live = pipewire_socket && pipewire_lib;
    let portal_live = wayland && session_bus && dbus_lib && pipewire_lib;

    let mut backends: Vec<Box<dyn CaptureBackend>> = vec![
        Box::new(PipeWireBackend {
            info: backend_info(
                CaptureBackendKind::PipeWire,
                "PipeWire native video capture",
                true,
                false,
                pipewire_live,
                "PipeWire daemon and libpipewire detected; streams raw BGRx/RGBx frames from an explicit node",
                if !pipewire_lib {
                    "libpipewire-0.3.so.0 is not available"
                } else {
                    "PipeWire socket not found"
                },
            ),
        }),
        Box::new(WaylandPortalBackend {
            info: backend_info(
                CaptureBackendKind::WaylandPortal,
                "xdg-desktop-portal ScreenCast + PipeWire",
                true,
                false,
                portal_live,
                "Wayland session, session D-Bus and libdbus/libpipewire detected; obtains a PipeWire remote/node through ScreenCast",
                if !wayland {
                    "Wayland session not found"
                } else if !session_bus {
                    "D-Bus session bus not found"
                } else if !dbus_lib {
                    "libdbus-1.so.3 is not available"
                } else {
                    "libpipewire-0.3.so.0 is not available"
                },
            ),
        }),
        Box::new(DrmKmsBackend {
            info: backend_info(
                CaptureBackendKind::DrmKms,
                "DRM/KMS framebuffer fallback",
                true,
                false,
                drm_live,
                "DRM card node accessible; snapshots active primary framebuffer when DRM master owns it (8-bit linear formats)",
                if cards.is_empty() {
                    "/dev/dri/card* not found"
                } else {
                    "/dev/dri/card* exists but is not openable for read/write"
                },
            ),
        }),
        Box::new(V4l2Backend {
            info: backend_info(
                CaptureBackendKind::V4l2,
                "V4L2 YUYV mmap capture",
                true,
                false,
                v4l2,
                "V4L2 YUYV mmap capture (requires --v4l2-device PATH or auto-detect /dev/video*)",
                "no /dev/video* device found",
            ),
        }),
        Box::new(AlsaBackend {
            info: backend_info(
                CaptureBackendKind::Alsa,
                "ALSA PCM capture",
                false,
                true,
                alsa_node && asound_lib,
                "libasound and /dev/snd detected; captures interleaved S16_LE frames into the mixer",
                if !asound_lib {
                    "libasound.so.2 is not available"
                } else {
                    "/dev/snd not found"
                },
            ),
        }),
    ];
    backends.shrink_to_fit();
    backends
}

pub(crate) fn inspect_drm() -> Vec<drm::DrmInspect> {
    drm::inspect_cards()
}

pub fn enumerate_video_devices() -> Vec<v4l2::V4l2DeviceInfo> {
    v4l2::enumerate_devices()
}

pub(crate) fn inspect_alsa() -> alsa::AlsaInspect {
    alsa::inspect_default()
}

pub(crate) fn inspect_pipewire() -> (bool, bool) {
    let library = dl::library_available(
        "libpipewire-0.3.so.0",
        &[
            "pw_init",
            "pw_stream_new_simple",
            "pw_context_connect_fd",
            "pw_stream_dequeue_buffer",
        ],
    );
    let socket = std::env::var_os("PIPEWIRE_REMOTE").is_some() || runtime_file("pipewire-0");
    (library, socket)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortalInspect {
    pub wayland: bool,
    pub session_bus: bool,
    pub dbus: bool,
    pub pipewire: bool,
    pub session: bool,
    pub timeout_ms: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: u32,
    pub error: String,
}

pub(crate) fn inspect_portal_idle() -> PortalInspect {
    let (wayland, session_bus, dbus, pipewire) = inspect_portal();
    PortalInspect {
        wayland,
        session_bus,
        dbus,
        pipewire,
        session: false,
        timeout_ms: 60_000,
        width: 0,
        height: 0,
        stride: 0,
        format: 0,
        error: String::new(),
    }
}

pub(crate) fn inspect_portal_session() -> PortalInspect {
    let mut report = inspect_portal_idle();
    match dbus::PortalSession::open() {
        Ok(session) => {
            report.session = true;
            report.width = session.stream.width;
            report.height = session.stream.height;
            report
        }
        Err(error) => {
            report.error = error.to_string();
            report
        }
    }
}

pub(crate) fn inspect_portal() -> (bool, bool, bool, bool) {
    let dbus = dl::library_available(
        "libdbus-1.so.3",
        &[
            "dbus_bus_get_private",
            "dbus_connection_send_with_reply_and_block",
            "dbus_bus_add_match",
        ],
    );
    let pipewire = inspect_pipewire().0;
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some() || runtime_file("wayland-0");
    let session_bus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() || runtime_file("bus");
    (wayland, session_bus, dbus, pipewire)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore]
    fn real_portal_video_and_alsa_audio_capture() {
        let registry = crate::CaptureRegistry::platform();
        let backends = registry.backends();
        let video_info = backends
            .iter()
            .find(|info| info.kind == CaptureBackendKind::WaylandPortal)
            .unwrap();
        assert_eq!(
            video_info.availability,
            CaptureAvailability::Live,
            "{}",
            video_info.reason
        );
        let mut video = registry
            .open_video(
                CaptureBackendKind::WaylandPortal,
                &VideoCaptureSettings::new(0, 0, 30),
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut frames = 0;
        while frames < 3 {
            assert!(Instant::now() < deadline, "portal video capture timed out");
            match video.next_frame() {
                Ok(frame) => {
                    assert!(frame.width > 0 && frame.height > 0);
                    assert!(!frame.data.is_empty());
                    assert!(matches!(
                        frame.format,
                        liucast_codec::PixelFormat::Bgra8 | liucast_codec::PixelFormat::Rgba8
                    ));
                    assert!(video.last_frame_instant().is_some());
                    frames += 1;
                }
                Err(CaptureError::Timeout) => continue,
                Err(error) => panic!("portal capture failed: {error}"),
            }
        }
        let audio_info = backends
            .iter()
            .find(|info| info.kind == CaptureBackendKind::Alsa)
            .unwrap();
        assert_eq!(
            audio_info.availability,
            CaptureAvailability::Live,
            "{}",
            audio_info.reason
        );
        let mut audio = registry
            .open_audio(
                CaptureBackendKind::Alsa,
                &AudioCaptureSettings::new(48_000, 2),
            )
            .unwrap();
        let mut bytes = 0_usize;
        while bytes < 9_600 {
            match audio.next_buffer() {
                Ok(buffer) => {
                    assert_eq!(buffer.sample_rate, 48_000);
                    assert_eq!(buffer.channels, 2);
                    assert!(audio.last_buffer_start_instant().is_some());
                    bytes += buffer.data.len();
                }
                Err(CaptureError::Timeout) => continue,
                Err(error) => panic!("ALSA capture failed: {error}"),
            }
        }
    }
}
