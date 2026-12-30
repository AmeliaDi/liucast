//! Explicit refresh grants, bounded by current grant and identity lifetimes.
use liucast_auth::{AuthError, OAuthTokens, ProviderConfig, SystemOAuthClient};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

pub(super) fn renew(
    config: ProviderConfig,
    previous: OAuthTokens,
    cancelled: Arc<AtomicBool>,
    check: impl FnOnce(ProviderConfig, OAuthTokens, Arc<AtomicBool>) -> Result<OAuthTokens, AuthError>,
) -> Result<OAuthTokens, AuthError> {
    renew_with(
        config,
        previous,
        cancelled,
        |config, token| {
            SystemOAuthClient::new(config.clone(), Duration::from_secs(30))?.refresh(token)
        },
        check,
    )
}

pub(super) fn renew_with(
    config: ProviderConfig,
    previous: OAuthTokens,
    cancelled: Arc<AtomicBool>,
    refresh: impl FnOnce(&ProviderConfig, &str) -> Result<OAuthTokens, AuthError>,
    check: impl FnOnce(ProviderConfig, OAuthTokens, Arc<AtomicBool>) -> Result<OAuthTokens, AuthError>,
) -> Result<OAuthTokens, AuthError> {
    if cancelled.load(Ordering::Acquire) {
        return Err(AuthError::Cancelled);
    }
    let refresh_token = previous
        .refresh_token
        .as_deref()
        .filter(|token| !token.is_empty())
        .ok_or(AuthError::MissingField("refresh_token"))?;
    let started = Instant::now();
    let tokens = refresh(&config, refresh_token)?;
    if cancelled.load(Ordering::Acquire) {
        return Err(AuthError::Cancelled);
    }
    if tokens.refresh_token.as_deref() == Some("") {
        return Err(AuthError::MissingField("refresh_token"));
    }
    let grant_lifetime = tokens.expires_in;
    let mut tokens = check(config, tokens, Arc::clone(&cancelled))?;
    let grant_remaining = grant_lifetime
        .map(|seconds| seconds.saturating_sub(started.elapsed().as_secs().saturating_add(1)));
    tokens.expires_in = match (grant_remaining, tokens.expires_in) {
        (Some(grant), Some(identity)) => Some(grant.min(identity)),
        (grant, identity) => grant.or(identity),
    };
    if cancelled.load(Ordering::Acquire) {
        return Err(AuthError::Cancelled);
    }
    if tokens.expires_in == Some(0) {
        return Err(AuthError::InvalidConfig(
            "OAuth renewal expired during validation".into(),
        ));
    }
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(refresh: Option<&str>, expires_in: Option<u64>) -> OAuthTokens {
        OAuthTokens {
            access_token: "fixture-access".into(),
            refresh_token: refresh.map(str::to_string),
            expires_in,
            token_type: "bearer".into(),
            scope: None,
        }
    }

    #[test]
    fn renewal_keeps_rotated_or_previous_refresh_and_bounds_both_lifetimes() {
        for rotation in [None, Some("fixture-rotated")] {
            for (grant, identity, bound) in [
                (Some(120), Some(30), Some(30)),
                (Some(20), None, Some(19)),
                (None, Some(30), Some(30)),
                (None, None, None),
            ] {
                let result = renew_with(
                    liucast_auth::OAuthProvider::YouTube.config(
                        "client",
                        "http://127.0.0.1/callback",
                        vec![],
                    ),
                    tokens(Some("fixture-previous"), Some(1)),
                    Arc::new(AtomicBool::new(false)),
                    |_, previous| {
                        assert_eq!(previous, "fixture-previous");
                        Ok(tokens(rotation.or(Some("fixture-previous")), grant))
                    },
                    |_, mut tokens, _| {
                        tokens.expires_in = identity;
                        Ok(tokens)
                    },
                )
                .unwrap();
                assert_eq!(
                    result.refresh_token.as_deref(),
                    rotation.or(Some("fixture-previous"))
                );
                match bound {
                    Some(bound) => {
                        assert!(result.expires_in.is_some_and(|ttl| ttl > 0 && ttl <= bound))
                    }
                    None => assert!(result.expires_in.is_none()),
                }
            }
        }
    }

    #[test]
    fn missing_refresh_and_failed_or_expired_grants_never_return_publishable_tokens() {
        let config = liucast_auth::OAuthProvider::Twitch.config(
            "client",
            "http://127.0.0.1/callback",
            vec![],
        );
        for previous in [None, Some("")] {
            assert!(matches!(
                renew_with(
                    config.clone(),
                    tokens(previous, None),
                    Arc::new(AtomicBool::new(false)),
                    |_, _| panic!("missing refresh must not issue a grant"),
                    |_, _, _| panic!("missing refresh must not validate")
                ),
                Err(AuthError::MissingField("refresh_token"))
            ));
        }
        assert!(renew_with(
            config.clone(),
            tokens(Some("fixture-previous"), None),
            Arc::new(AtomicBool::new(false)),
            |_, _| Err(AuthError::Http("fixture-rejection".into())),
            |_, _, _| panic!("rejected grant must not validate")
        )
        .is_err());
        assert!(renew_with(
            config.clone(),
            tokens(Some("fixture-previous"), None),
            Arc::new(AtomicBool::new(false)),
            |_, _| Ok(tokens(Some(""), Some(60))),
            |_, _, _| panic!("empty rotation must not validate")
        )
        .is_err());
        assert!(renew_with(
            config.clone(),
            tokens(Some("fixture-previous"), None),
            Arc::new(AtomicBool::new(false)),
            |_, _| Ok(tokens(None, Some(0))),
            |_, mut tokens, _| {
                tokens.expires_in = None;
                Ok(tokens)
            }
        )
        .is_err());
        assert!(renew_with(
            config,
            tokens(Some("fixture-previous"), None),
            Arc::new(AtomicBool::new(false)),
            |_, _| Ok(tokens(None, Some(60))),
            |_, _, _| Err(AuthError::Http("fixture-identity-rejection".into()))
        )
        .is_err());
    }

    #[test]
    fn cancellation_before_grant_or_after_remote_rotation_discards_result() {
        let config = liucast_auth::OAuthProvider::Twitch.config(
            "client",
            "http://127.0.0.1/callback",
            vec![],
        );
        assert!(matches!(
            renew_with(
                config.clone(),
                tokens(Some("fixture-previous"), None),
                Arc::new(AtomicBool::new(true)),
                |_, _| panic!("cancelled grant must not start"),
                |_, _, _| panic!("cancelled grant must not validate")
            ),
            Err(AuthError::Cancelled)
        ));
        let cancelled = Arc::new(AtomicBool::new(false));
        let result = renew_with(
            config,
            tokens(Some("fixture-previous"), None),
            Arc::clone(&cancelled),
            |_, _| {
                cancelled.store(true, Ordering::Release);
                Ok(tokens(Some("fixture-rotated"), Some(60)))
            },
            |_, _, _| panic!("cancellation after grant must stop identity request"),
        );
        assert!(matches!(result, Err(AuthError::Cancelled)));
        let cancelled = Arc::new(AtomicBool::new(false));
        let result = renew_with(
            liucast_auth::OAuthProvider::Twitch.config(
                "client",
                "http://127.0.0.1/callback",
                vec![],
            ),
            tokens(Some("fixture-previous"), None),
            Arc::clone(&cancelled),
            |_, _| Ok(tokens(Some("fixture-rotated"), Some(60))),
            |_, tokens, _| {
                cancelled.store(true, Ordering::Release);
                Ok(tokens)
            },
        );
        assert!(matches!(result, Err(AuthError::Cancelled)));
    }
}
