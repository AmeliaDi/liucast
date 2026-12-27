//! SRT: contract module. Packet codecs and handshake structures exist, but
//! caller/listener sessions are not implemented.

use liucast_transport::TransportProtocol;

use super::{state_from_transport, transport_status, UiModuleKind, UiModuleState, UiModuleStatus};

pub fn status() -> UiModuleStatus {
    let (state, detail) = match transport_status(TransportProtocol::Srt) {
        Some((availability, reason)) => (state_from_transport(availability), reason),
        None => (
            UiModuleState::Unavailable,
            "SRT transport is unavailable".into(),
        ),
    };
    UiModuleStatus {
        kind: UiModuleKind::Srt,
        state,
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_is_contract_not_live() {
        let status = status();
        assert_eq!(status.kind, UiModuleKind::Srt);
        assert_eq!(status.state, UiModuleState::Contract);
        assert!(!status.detail.is_empty());
    }
}
