//! Private monotonic deadlines for freshly authorized OAuth sessions.
use liucast_auth::{AuthError, OAuthTokens};
use std::time::{Duration, Instant};

const CHECK_INTERVAL: Duration = Duration::from_secs(50 * 60);

pub(super) struct Session {
    pub(super) tokens: OAuthTokens,
    expires: Option<Instant>,
    check_at: Instant,
}

impl Session {
    pub(super) fn new(tokens: OAuthTokens, validated_at: Instant) -> Result<Self, AuthError> {
        if tokens.access_token.is_empty() || tokens.expires_in == Some(0) {
            return Err(AuthError::InvalidConfig(
                "OAuth token missing or expired".into(),
            ));
        }
        let expires = tokens
            .expires_in
            .map(|seconds| {
                validated_at
                    .checked_add(Duration::from_secs(seconds))
                    .ok_or_else(|| AuthError::InvalidConfig("OAuth expiry is out of range".into()))
            })
            .transpose()?;
        let mut session = Self {
            tokens,
            expires,
            check_at: validated_at,
        };
        session.checked(validated_at, None)?;
        Ok(session)
    }

    pub(super) fn expired(&self, now: Instant) -> bool {
        self.expires.is_some_and(|expires| now >= expires)
    }

    pub(super) fn due(&self, now: Instant) -> bool {
        now >= self.check_at
    }

    pub(super) fn fresh(&self, now: Instant) -> bool {
        !self.expired(now) && !self.due(now)
    }

    pub(super) fn checked(
        &mut self,
        validated_at: Instant,
        remaining: Option<u64>,
    ) -> Result<(), AuthError> {
        if let Some(seconds) = remaining {
            if seconds == 0 {
                return Err(AuthError::InvalidConfig(
                    "OAuth validation reports an expired token".into(),
                ));
            }
            let expires = validated_at
                .checked_add(Duration::from_secs(seconds))
                .ok_or_else(|| AuthError::InvalidConfig("OAuth expiry is out of range".into()))?;
            self.expires = Some(
                self.expires
                    .map_or(expires, |previous| previous.min(expires)),
            );
        }
        if self.expired(validated_at) {
            return Err(AuthError::InvalidConfig(
                "OAuth session expired during validation".into(),
            ));
        }
        let next = validated_at.checked_add(CHECK_INTERVAL).ok_or_else(|| {
            AuthError::InvalidConfig("OAuth validation deadline is out of range".into())
        })?;
        self.check_at = self.expires.map_or(next, |expires| expires.min(next));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(expires_in: Option<u64>) -> OAuthTokens {
        OAuthTokens {
            access_token: "fixture-private".into(),
            refresh_token: None,
            expires_in,
            token_type: "bearer".into(),
            scope: None,
        }
    }

    #[test]
    fn expiration_is_absolute_and_revalidation_cannot_extend_it() {
        let start = Instant::now();
        let mut session = Session::new(tokens(Some(3600)), start).unwrap();
        assert!(session.fresh(start + Duration::from_secs(2999)));
        assert!(session.due(start + Duration::from_secs(3000)));
        session
            .checked(start + Duration::from_secs(3001), Some(3600))
            .unwrap();
        assert!(session.fresh(start + Duration::from_secs(3599)));
        assert!(!session.fresh(start + Duration::from_secs(3600)));
        assert!(session
            .checked(start + Duration::from_secs(3600), None)
            .is_err());
    }

    #[test]
    fn provider_lifetime_shortens_unknown_expiry_without_reviving_expired_tokens() {
        let start = Instant::now();
        let mut session = Session::new(tokens(None), start).unwrap();
        session
            .checked(start + Duration::from_secs(10), Some(20))
            .unwrap();
        assert!(session.fresh(start + Duration::from_secs(29)));
        assert!(!session.fresh(start + Duration::from_secs(30)));
        assert!(session
            .checked(start + Duration::from_secs(30), Some(3600))
            .is_err());
    }

    #[test]
    fn unknown_expiry_still_requires_fresh_validation_and_invalid_tokens_fail() {
        let start = Instant::now();
        let mut session = Session::new(tokens(None), start).unwrap();
        assert!(!session.fresh(start + CHECK_INTERVAL));
        session.checked(start + CHECK_INTERVAL, None).unwrap();
        assert!(session.fresh(start + CHECK_INTERVAL));
        assert!(Session::new(tokens(Some(0)), start).is_err());
        assert!(Session::new(tokens(Some(u64::MAX)), start).is_err());
        let mut empty = tokens(Some(60));
        empty.access_token.clear();
        assert!(Session::new(empty, start).is_err());
    }
}
