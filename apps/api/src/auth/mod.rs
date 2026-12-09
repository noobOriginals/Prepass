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

/// Internal row for authentication: the public user fields plus the
/// `auth_version` gate (never serialized). `leaderboard_opt_out` rides it
/// so the constructed `User` DTO is complete (Phase 29).
#[derive(sqlx::FromRow)]
struct AuthRow {
    id: Uuid,
    email: String,
    handle: String,
    role: crate::models::Role,
    created_at: chrono::DateTime<chrono::Utc>,
    auth_version: i32,
    leaderboard_opt_out: bool,
}

impl AuthUser {
    /// Extract and verify the bearer token, then load the user row.
    ///
    /// Besides signature/expiry validation, the token's `av` claim must
    /// match the user's current `auth_version` — a password change (self or
    /// admin reset) bumps the version and invalidates every outstanding
    /// session with a distinguishable `session_expired` error. Tokens
    /// without an `av` claim (pre-deploy) are treated as version 0.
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
        let row = sqlx::query_as::<_, AuthRow>(
            "SELECT id, email, handle, role, created_at, auth_version, leaderboard_opt_out \
             FROM users WHERE id = $1",
        )
        .bind(user_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::Unauthorized("user no longer exists".to_string()))?;

        if claims.av != row.auth_version as i64 {
            return Err(ApiError::SessionExpired(
                "session expired — your password was changed since this session started; please sign in again".to_string(),
            ));
        }

        Ok(AuthUser(User {
            id: row.id,
            email: row.email,
            handle: row.handle,
            role: row.role,
            created_at: row.created_at,
            leaderboard_opt_out: row.leaderboard_opt_out,
        }))
    }

    /// Best-effort authentication for PUBLIC endpoints: returns `None` for a
    /// missing, invalid, expired or stale token instead of an error. Used
    /// where the caller's identity only refines an otherwise-public response
    /// (Phase 18: a closed statement's public detail is served to its owner
    /// only — everyone else gets the same 404 as a missing statement).
    pub async fn optional_from_headers(state: &AppState, headers: &HeaderMap) -> Option<Self> {
        Self::from_headers(state, headers).await.ok()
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
