//! JWT issuance and validation (HS256, stateless access tokens).
//!
//! Tokens carry only the user id + issued-at/expiry. Roles are re-read from
//! the database on every request, so role changes take effect immediately
//! without waiting for token expiry.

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
}

pub struct AccessToken {
    pub token: String,
    pub expires_at: i64,
}

pub fn issue(user_id: Uuid, secret: &str, ttl_secs: i64) -> Result<AccessToken, ApiError> {
    let now = Utc::now().timestamp();
    let claims = Claims {
        sub: user_id.to_string(),
        iat: now,
        exp: now + ttl_secs,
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
        let token = issue(user_id, secret, 900).unwrap().token;
        let claims = decode_token(&token, secret).unwrap();
        assert_eq!(claims.sub, user_id.to_string());
    }
}
