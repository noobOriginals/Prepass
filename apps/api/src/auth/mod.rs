//! Authentication primitives: Argon2id password hashing, JWT issuance and
//! validation, and request authentication/role gating.
//!
//! Roles are checked against the database on every request (never trusted
//! from the token alone), so role changes take effect on the next request.

pub mod jwt;
pub mod password;
pub mod throttle;

use axum::http::{header::AUTHORIZATION, HeaderMap};
use uuid::Uuid;

use crate::error::ApiError;
use crate::models::{Role, User};
use crate::state::AppState;

/// The authenticated caller, loaded fresh from the database.
#[derive(Debug, Clone)]
pub struct AuthUser(pub User);

impl AuthUser {
    /// Extract and verify the bearer token, then load the user row.
    pub async fn from_headers(state: &AppState, headers: &HeaderMap) -> Result<Self, ApiError> {
        let token = headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .ok_or_else(|| {
                ApiError::Unauthorized("missing or malformed Authorization header".to_string())
            })?;

        let claims = jwt::decode_token(token, &state.config.jwt_secret)?;
        let user_id = Uuid::parse_str(&claims.sub)
            .map_err(|_| ApiError::Unauthorized("malformed subject in token".to_string()))?;
        let user = sqlx::query_as::<_, User>(
            "SELECT id, email, handle, role, created_at FROM users WHERE id = $1",
        )
        .bind(user_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::Unauthorized("user no longer exists".to_string()))?;

        Ok(AuthUser(user))
    }

    /// Reject the caller unless their role is in the allowed set.
    pub fn require_role(&self, allowed: &[Role]) -> Result<(), ApiError> {
        if allowed.contains(&self.0.role) {
            Ok(())
        } else {
            Err(ApiError::Forbidden(
                "you do not have permission to perform this action".to_string(),
            ))
        }
    }

    pub fn id(&self) -> Uuid {
        self.0.id
    }
}
