use crate::{AuthError, OAuthProvider, ProviderConfig};

/// Validates native identity and returns remaining lifetime when the provider supplies it.
pub fn validate_native_identity(
    config: &ProviderConfig,
    status: u16,
    body: &[u8],
) -> Result<Option<u64>, AuthError> {
    if status != 200 {
        return Err(AuthError::Http("OAuth validation rejected".into()));
    }
    let text = std::str::from_utf8(body)
        .map_err(|_| AuthError::Json("invalid validation UTF-8".into()))?;
    let json = liucast_encoding::parse_json(text)
        .map_err(|_| AuthError::Json("invalid validation JSON".into()))?;
    let lifetime = json
        .get("expires_in")
        .and_then(|value| value.as_f64())
        .filter(|value| {
            value.is_finite() && value.fract() == 0.0 && *value > 0.0 && *value <= u32::MAX as f64
        })
        .map(|value| value as u64);
    let valid = match config.provider {
        OAuthProvider::Twitch => {
            json.get("client_id").and_then(|value| value.as_str())
                == Some(config.client_id.as_str())
                && json
                    .get("user_id")
                    .and_then(|value| value.as_str())
                    .is_some_and(|value| !value.is_empty())
                && lifetime.is_some()
        }
        OAuthProvider::YouTube => {
            matches!(json.get("items"), Some(liucast_encoding::JsonValue::Array(items)) if items.iter().any(|item| item.get("id").and_then(|value| value.as_str()).is_some_and(|id| !id.is_empty())))
        }
        OAuthProvider::TikTok => false,
    };
    if !valid {
        return Err(AuthError::InvalidConfig(
            "OAuth identity validation failed".into(),
        ));
    }
    Ok(if config.provider == OAuthProvider::Twitch {
        lifetime
    } else {
        None
    })
}
