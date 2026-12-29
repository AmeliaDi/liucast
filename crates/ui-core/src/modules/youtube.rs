//! YouTube: OAuth + RTMP/RTMPS module with the same transport gate as Twitch,
//! plus `liveChatMessages.list` polling with Bearer auth and quota backoff.

use liucast_platform::PlatformKind;

use super::{social_platform_status, UiModuleKind, UiModuleStatus};

pub fn status() -> UiModuleStatus {
    let (state, detail) = social_platform_status(
        PlatformKind::YouTube,
        "OAuth + RTMP/RTMPS + liveChatMessages polling (simulated tests only); real publish not validated",
    );
    UiModuleStatus {
        kind: UiModuleKind::YouTube,
        state,
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::UiModuleState;

    #[test]
    fn youtube_is_live_without_claiming_validated_publish() {
        let status = status();
        assert_eq!(status.kind, UiModuleKind::YouTube);
        assert_eq!(status.state, UiModuleState::Live);
        assert!(status.detail.contains("not validated"));
    }
}
