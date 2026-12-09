//! JWT issuance and validation (HS256, stateless access tokens).
//!
//! Tokens carry the user id, issued-at/expiry and the user's `auth_version`
//! (`av`). Roles are re-read from the database on every request, so role
//! changes take effect immediately without waiting for token expiry; the
//! `av` claim is checked against `users.auth_version` the same way, so a
//! password change (self or admin reset) invalidates every outstanding
//! session at once.
//!
//! Migration note: tokens issued before the `av` claim existed simply lack
//! it. A missing claim is treated as version 0 — the default for every
//! user — so pre-deploy tokens keep working until their TTL expires or the
//! user's version is bumped (password change / admin reset).

use chrono::Utc;
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Validation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::ApiError;

/// Claims carried in every issued token.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// Subject: the user id.
    pub sub: String,
    /// Issued-at (UNIX seconds).
    pub iat: i64,
    /// Expiry (UNIX seconds).
    pub exp: i64,
    /// Auth version at issuance — must equal `users.auth_version` for the
    /// token to be accepted. Defaults to 0 when absent (pre-deploy tokens).
    #[serde(default)]
    pub av: i64,
}

pub struct AccessToken {
    pub token: String,
    pub expires_at: i64,
}

/// Issue a token bound to the user's current auth version.
pub fn issue(
    user_id: Uuid,
    auth_version: i64,
    secret: &str,
    ttl_secs: i64,
) -> Result<AccessToken, ApiError> {
    let now = Utc::now().timestamp();
    let claims = Claims {
        sub: user_id.to_string(),
        iat: now,
        exp: now + ttl_secs,
        av: auth_version,
    };
    let token = encode(
        &jsonwebtoken::Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_ref()),
    )
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(AccessToken {
        token,
        expires_at: claims.exp,
    })
}

pub fn decode_token(token: &str, secret: &str) -> Result<Claims, ApiError> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.required_spec_claims = ["exp".to_string(), "sub".to_string()].into_iter().collect();
    validation.leeway = 0;

    let data = decode::<Claims>(
        token,
        &DecodingKey::from_secret(secret.as_ref()),
        &validation,
    )
    .map_err(|_| ApiError::Unauthorized("invalid or expired token".to_string()))?;
    Ok(data.claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let secret = "test-secret";
        let user_id = Uuid::new_v4();
        let token = issue(user_id, 3, secret, 900).unwrap().token;
        let claims = decode_token(&token, secret).unwrap();
        assert_eq!(claims.sub, user_id.to_string());
        assert_eq!(claims.av, 3);
    }

    #[test]
    fn missing_av_claim_decodes_as_version_zero() {
        // A token forged without the `av` claim (pre-deploy shape) must
        // decode with av = 0, not fail validation.
        let secret = "test-secret";
        #[derive(Serialize)]
        struct LegacyClaims {
            sub: String,
            iat: i64,
            exp: i64,
        }
        let now = Utc::now().timestamp();
        let token = encode(
            &jsonwebtoken::Header::default(),
            &LegacyClaims {
                sub: Uuid::new_v4().to_string(),
                iat: now,
                exp: now + 900,
            },
            &EncodingKey::from_secret(secret.as_ref()),
        )
        .unwrap();
        let claims = decode_token(&token, secret).unwrap();
        assert_eq!(claims.av, 0);
    }
}
