//! Twitch: OAuth + RTMP/RTMPS module and live chat over IRC (WSS/TLS 1.3 or
//! raw TLS). The connector is real, the RTMP transport is live, and chat
//! parsing is covered by simulated-server tests; a real publish is not
//! validated yet.

use liucast_platform::PlatformKind;

use super::{social_platform_status, UiModuleKind, UiModuleStatus};

pub fn status() -> UiModuleStatus {
    let (state, detail) = social_platform_status(
        PlatformKind::Twitch,
        "OAuth + RTMP/RTMPS + IRC chat (WSS/TLS 1.3; simulated tests only); real publish not validated",
    );
    UiModuleStatus {
        kind: UiModuleKind::Twitch,
        state,
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::UiModuleState;

    #[test]
    fn twitch_is_live_without_claiming_validated_publish() {
        let status = status();
        assert_eq!(status.kind, UiModuleKind::Twitch);
        assert_eq!(status.state, UiModuleState::Live);
        assert!(status.detail.contains("not validated"));
    }
}
