//! Twitch: OAuth + RTMP/RTMPS module. The connector is real and the RTMP
//! transport is live; chat and a real publish are not validated yet.

use liucast_platform::PlatformKind;

use super::{social_platform_status, UiModuleKind, UiModuleStatus};

pub fn status() -> UiModuleStatus {
    let (state, detail) = social_platform_status(
        PlatformKind::Twitch,
        "OAuth and RTMP/RTMPS module; chat and real publish are not validated",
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
