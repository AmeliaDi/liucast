//! TikTok: contract module. Live API and ingest require approval; no public
//! access is assumed, so this module never reports `Live` on its own.

use liucast_platform::{ApiAccess, PlatformKind, PlatformRegistry};

use super::{UiModuleKind, UiModuleState, UiModuleStatus};

pub fn status() -> UiModuleStatus {
    let descriptor = PlatformRegistry::new()
        .connector(PlatformKind::TikTok)
        .map(|connector| connector.descriptor());
    let (state, detail) = match descriptor {
        Some(descriptor) if descriptor.api_access == ApiAccess::RequiresApproval => (
            UiModuleState::Contract,
            "la API en vivo y la ingesta requieren aprobacion de TikTok",
        ),
        Some(_) => (
            UiModuleState::Contract,
            "el acceso a TikTok no se asume publico",
        ),
        None => (
            UiModuleState::Unavailable,
            "conector de plataforma no disponible",
        ),
    };
    UiModuleStatus {
        kind: UiModuleKind::TikTok,
        state,
        detail: detail.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiktok_requires_approval_and_never_claims_live_access() {
        let status = status();
        assert_eq!(status.kind, UiModuleKind::TikTok);
        assert_eq!(status.state, UiModuleState::Contract);
        assert!(status.detail.contains("aprobacion"));
    }
}
