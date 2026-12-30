use crate::{AuthError, OAuthProvider, ProviderConfig};

/// Validates the provider-specific read-only response used by native login.
pub fn validate_native_identity(
    config: &ProviderConfig,
    status: u16,
    body: &[u8],
) -> Result<(), AuthError> {
    if status != 200 {
        return Err(AuthError::Http("OAuth validation rejected".into()));
    }
    let text = std::str::from_utf8(body)
        .map_err(|_| AuthError::Json("invalid validation UTF-8".into()))?;
    let json = liucast_encoding::parse_json(text)
        .map_err(|_| AuthError::Json("invalid validation JSON".into()))?;
    let valid = match config.provider {
        OAuthProvider::Twitch => {
            json.get("client_id").and_then(|value| value.as_str())
                == Some(config.client_id.as_str())
                && json
                    .get("user_id")
                    .and_then(|value| value.as_str())
                    .is_some_and(|value| !value.is_empty())
                && json
                    .get("expires_in")
                    .and_then(|value| value.as_f64())
                    .is_some_and(|value| value > 0.0)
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
    Ok(())
}
