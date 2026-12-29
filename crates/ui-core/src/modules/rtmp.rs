//! RTMP: generic RTMP/RTMPS transport module derived from the transport layer.

use liucast_transport::TransportProtocol;

use super::{state_from_transport, transport_status, UiModuleKind, UiModuleState, UiModuleStatus};

pub fn status() -> UiModuleStatus {
    let (state, detail) = match transport_status(TransportProtocol::Rtmp) {
        Some((availability, reason)) => (state_from_transport(availability), reason),
        None => (
            UiModuleState::Unavailable,
            "transporte RTMP no disponible".into(),
        ),
    };
    UiModuleStatus {
        kind: UiModuleKind::Rtmp,
        state,
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtmp_is_live_with_reason_from_transport_layer() {
        let status = status();
        assert_eq!(status.kind, UiModuleKind::Rtmp);
        assert_eq!(status.state, UiModuleState::Live);
        assert!(!status.detail.is_empty());
    }
}
