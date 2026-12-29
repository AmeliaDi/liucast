//! Per-destination UI modules with explicit `Live`, `Contract` and
//! `Unavailable` states. Each platform or protocol owns its status derivation
//! so a connector can change without touching the studio state machine.

mod rtmp;
mod srt;
mod tiktok;
mod twitch;
mod youtube;

use liucast_platform::{PlatformKind, PlatformRegistry};
use liucast_transport::{protocol_statuses, TransportAvailability, TransportProtocol};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum UiModuleKind {
    Twitch,
    YouTube,
    TikTok,
    Rtmp,
    Srt,
}

impl UiModuleKind {
    pub const ALL: [Self; 5] = [
        Self::Twitch,
        Self::YouTube,
        Self::TikTok,
        Self::Rtmp,
        Self::Srt,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Twitch => "twitch",
            Self::YouTube => "youtube",
            Self::TikTok => "tiktok",
            Self::Rtmp => "rtmp",
            Self::Srt => "srt",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UiModuleState {
    Live,
    Contract,
    Unavailable,
}

impl UiModuleState {
    /// Short Spanish label shown in the studio UI.
    pub const fn label_es(self) -> &'static str {
        match self {
            Self::Live => "EN VIVO",
            Self::Contract => "CONTRATO",
            Self::Unavailable => "NO DISP.",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UiModuleStatus {
    pub kind: UiModuleKind,
    pub state: UiModuleState,
    pub detail: String,
}

impl UiModuleStatus {
    pub fn registry() -> Vec<Self> {
        vec![
            twitch::status(),
            youtube::status(),
            tiktok::status(),
            rtmp::status(),
            srt::status(),
        ]
    }
}

pub(super) fn transport_status(
    protocol: TransportProtocol,
) -> Option<(TransportAvailability, String)> {
    protocol_statuses()
        .into_iter()
        .find(|status| status.protocol == protocol)
        .map(|status| (status.availability, status.reason))
}

pub(super) const fn state_from_transport(availability: TransportAvailability) -> UiModuleState {
    match availability {
        TransportAvailability::Live => UiModuleState::Live,
        TransportAvailability::Contract => UiModuleState::Contract,
        TransportAvailability::Unavailable => UiModuleState::Unavailable,
    }
}

pub(super) fn social_platform_status(
    platform: PlatformKind,
    live_detail: &'static str,
) -> (UiModuleState, String) {
    let platforms = PlatformRegistry::new();
    if platforms.connector(platform).is_none() {
        return (
            UiModuleState::Unavailable,
            "conector de plataforma no disponible".into(),
        );
    }
    match transport_status(TransportProtocol::Rtmp) {
        Some((availability, reason)) => {
            let state = state_from_transport(availability);
            if state == UiModuleState::Live {
                (state, live_detail.into())
            } else {
                (state, reason)
            }
        }
        None => (
            UiModuleState::Unavailable,
            "transporte RTMP no disponible".into(),
        ),
    }
}
