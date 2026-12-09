//! Auth handlers: register, login, me, update me.
//!
//! Password storage is Argon2id (see `auth::password`); sessions are
//! stateless HS256 JWTs (see `auth::jwt`).
//!
//! Rule: `password_hash` never leaves the database — every handler
//! converts the internal [`UserRecord`] into the public [`User`] DTO.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use uuid::Uuid;

use crate::audit;
use crate::auth::{jwt, password};
use crate::error::ApiError;
use crate::models::{AuthResponse, LoginRequest, RegisterRequest, UpdateUserRequest, User};
use crate::state::AppState;

const EMAIL_MAX_LEN: usize = 254;
const PASSWORD_MIN_LEN: usize = 8;
const PASSWORD_MAX_LEN: usize = 72; // argon2 crate hard limit
const HANDLE_MIN_LEN: usize = 3;
const HANDLE_MAX_LEN: usize = 32;

/// Internal user row including the password hash (never serialized).
/// `auth_version` gates issued tokens (Phase 10) — see `auth::jwt`.
/// `leaderboard_opt_out` rides it so the public `User` DTO can carry the
/// caller's own privacy setting (Phase 29).
#[derive(sqlx::FromRow)]
struct UserRecord {
    id: Uuid,
    email: String,
    password_hash: String,
    handle: String,
    role: crate::models::Role,
    created_at: chrono::DateTime<chrono::Utc>,
    auth_version: i32,
    leaderboard_opt_out: bool,
}

const USER_RECORD_SELECT: &str =
    "SELECT id, email, password_hash, handle, role, created_at, auth_version, \
     leaderboard_opt_out FROM users";

impl From<UserRecord> for User {
    fn from(r: UserRecord) -> Self {
        Self {
            id: r.id,
            email: r.email,
            handle: r.handle,
            role: r.role,
            created_at: r.created_at,
            leaderboard_opt_out: r.leaderboard_opt_out,
        }
    }
}

pub async fn register(
    State(state): State<AppState>,
    Json(payload): Json<RegisterRequest>,
) -> Result<(StatusCode, Json<AuthResponse>), ApiError> {
    let email = normalize_email(&payload.email)?;
    let handle = normalize_handle(&payload.handle)?;
    let password = validate_password(&payload.password)?;

    // Per-email registration throttle (Phase 10) — checked after input
    // validation (invalid payloads are rejected before any expensive work,
    // so they cost an attacker nothing to send) and before hashing. Valid
    // attempts are recorded regardless of outcome, mirroring the login
    // throttle. Budget: REGISTER_THROTTLE_MAX per email per window
    // (default 5/hour — enough for typos + retries, tight enough to stop
    // spam-account creation). `.max(1)`: a 0 budget would disable
    // registration; config load clamps + warns, this is the safety net.
    if !state
        .register_throttle
        .check(&email, state.config.register_throttle_max.max(1))
    {
        return Err(ApiError::TooManyRequests(
            "too many registration attempts — try again later".to_string(),
        ));
    }

    let existing: Option<(Uuid,)> =
        sqlx::query_as("SELECT id FROM users WHERE email = $1 OR handle = $2")
            .bind(&email)
            .bind(&handle)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    if existing.is_some() {
        return Err(ApiError::Conflict(
            "email or handle already in use".to_string(),
        ));
    }

    let password_hash = password::hash_password(&password).map_err(ApiError::internal)?;

    let user = sqlx::query_as::<_, UserRecord>(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ($1, $2, $3, 'user')
         RETURNING id, email, password_hash, handle, role, created_at, auth_version, \
                  leaderboard_opt_out",
    )
    .bind(&email)
    .bind(&password_hash)
    .bind(&handle)
    .fetch_one(&state.pool)
    .await
    .map_err(|e| match unique_violation(&e) {
        Some(msg) => ApiError::Conflict(msg),
        None => ApiError::internal(e),
    })?;

    let user: User = user.into();
    // New users start at auth_version 0 (the column default).
    let token = jwt::issue(
        user.id,
        0,
        &state.config.jwt_secret,
        state.config.jwt_access_ttl_secs,
    )?
    .token;

    Ok((StatusCode::CREATED, Json(AuthResponse { token, user })))
}

pub async fn login(
    State(state): State<AppState>,
    Json(payload): Json<LoginRequest>,
) -> Result<Json<AuthResponse>, ApiError> {
    let email = payload.email.trim().to_lowercase();
    let password = &payload.password;

    // Per-email login throttle — checked before any work so brute-force
    // attempts are rejected cheaply (argon2id cost is deliberately bounded,
    // not zero). Attempts are recorded regardless of outcome.
    if !state.login_throttle.check(&email) {
        return Err(ApiError::TooManyRequests(
            "too many login attempts — try again later".to_string(),
        ));
    }

    if password.is_empty() {
        return Err(ApiError::Unauthorized(
            "invalid email or password".to_string(),
        ));
    }

    let user = sqlx::query_as::<_, UserRecord>(&format!("{USER_RECORD_SELECT} WHERE email = $1"))
        .bind(&email)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    // Always run the hash verification so response time does not reveal
    // whether the email exists.
    let valid = match &user {
        Some(u) => password::verify_password(password, &u.password_hash).unwrap_or(false),
        None => false,
    };

    let user = match user {
        Some(u) if valid => u,
        _ => {
            return Err(ApiError::Unauthorized(
                "invalid email or password".to_string(),
            ))
        }
    };

    // The token is bound to the user's current auth version: a later
    // password change (self or admin) invalidates it (Phase 10).
    let auth_version = user.auth_version as i64;
    let user: User = user.into();
    let token = jwt::issue(
        user.id,
        auth_version,
        &state.config.jwt_secret,
        state.config.jwt_access_ttl_secs,
    )?
    .token;

    Ok(Json(AuthResponse { token, user }))
}

pub async fn me(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<User>, ApiError> {
    let user = load_user(&state, &headers).await?;
    Ok(Json(User::from(user)))
}

pub async fn update_me(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<UpdateUserRequest>,
) -> Result<Json<User>, ApiError> {
    let user = load_user(&state, &headers).await?;

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let mut password_changed = false;

    if let Some(new_password) = &payload.new_password {
        // Changing the password requires proving the current one.
        //
        // Phase 22: both failure modes below are 400 (bad_request), NOT
        // 401 — the caller IS authenticated (a valid session token); the
        // request's proof-of-possession is what fails. A 401 here would
        // trip the Phase 10 frontend session machinery (drop the token +
        // "session expired" redirect) on a mere typo, killing a healthy
        // session. The session-invalidating paths keep their own codes
        // (stale tokens → session_expired; the change itself bumps the
        // version — Phase 10 mechanism, unchanged).
        let current = payload
            .current_password
            .as_deref()
            .ok_or(ApiError::BadRequest(
                "current password is required to change the password".to_string(),
            ))?;
        let valid = password::verify_password(current, &user.password_hash).unwrap_or(false);
        if !valid {
            return Err(ApiError::BadRequest(
                "current password is incorrect".to_string(),
            ));
        }
        let new_password = validate_password(new_password)?;
        let hash = password::hash_password(&new_password)?;
        // Bump the auth version + record the change time: every outstanding
        // session (this one included) is invalidated with the old password —
        // the caller signs in again with the new one (Phase 10).
        sqlx::query(
            "UPDATE users SET password_hash = $1, auth_version = auth_version + 1, \
             password_changed_at = now() WHERE id = $2",
        )
        .bind(hash)
        .bind(user.id)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
        password_changed = true;
    }

    if let Some(handle) = payload
        .handle
        .as_deref()
        .map(normalize_handle)
        .transpose()?
    {
        if handle != user.handle {
            // Phase 22 fix: `query_scalar` decodes the SINGLE column — the
            // bare `Uuid` is the correct type here. The previous
            // `query_scalar::<_, (Uuid,)>` never decoded (sqlx's tuple
            // Decode impls start at 2-tuples), so the taken-handle 409 path
            // 500'd instead — a latent bug this phase's account test was
            // the first to exercise.
            let taken: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM users WHERE handle = $1 AND id != $2")
                    .bind(&handle)
                    .bind(user.id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(ApiError::internal)?;
            if taken.is_some() {
                return Err(ApiError::Conflict("handle already taken".to_string()));
            }
        }
        sqlx::query("UPDATE users SET handle = $1 WHERE id = $2")
            .bind(&handle)
            .bind(user.id)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
    }

    // Phase 29: the leaderboard privacy switch (migration 0016). Absent =
    // no change; `true` hides the user from the PUBLIC leaderboards (the
    // self/admin-view exceptions live in handlers/leaderboard.rs).
    if let Some(opt_out) = payload.leaderboard_opt_out {
        sqlx::query("UPDATE users SET leaderboard_opt_out = $1 WHERE id = $2")
            .bind(opt_out)
            .bind(user.id)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
    }

    tx.commit().await.map_err(ApiError::internal)?;

    // Audit the self password change (Phase 10 — recorded because it is a
    // privileged mutation of the account's credentials; the actor is the
    // user themself).
    if password_changed {
        audit::record(
            &state.pool,
            Some(user.id),
            audit::ACTION_PASSWORD_CHANGED,
            Some("user"),
            Some(user.id),
            serde_json::json!({ "method": "self" }),
        )
        .await;
        tracing::info!(user_id = %user.id, "self password changed — sessions invalidated");
    }

    let updated = load_user_by_id(&state, user.id).await?;
    Ok(Json(updated))
}

// ---------------------------------------------------------------- helpers

async fn load_user(state: &AppState, headers: &HeaderMap) -> Result<UserRecord, ApiError> {
    let auth = crate::auth::AuthUser::from_headers(state, headers).await?;
    // Re-read with the hash so callers can verify passwords.
    sqlx::query_as::<_, UserRecord>(&format!("{USER_RECORD_SELECT} WHERE id = $1"))
        .bind(auth.0.id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::Unauthorized("user no longer exists".to_string()))
}

async fn load_user_by_id(state: &AppState, user_id: Uuid) -> Result<User, ApiError> {
    let user = sqlx::query_as::<_, UserRecord>(&format!("{USER_RECORD_SELECT} WHERE id = $1"))
        .bind(user_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::Unauthorized("user no longer exists".to_string()))?;
    Ok(user.into())
}

fn normalize_email(email: &str) -> Result<String, ApiError> {
    let email = email.trim().to_lowercase();
    if email.is_empty() || email.len() > EMAIL_MAX_LEN || !email.contains('@') {
        return Err(ApiError::BadRequest("invalid email address".to_string()));
    }
    Ok(email)
}

fn normalize_handle(handle: &str) -> Result<String, ApiError> {
    let handle = handle.trim().to_lowercase();
    let len = handle.chars().count();
    if !(HANDLE_MIN_LEN..=HANDLE_MAX_LEN).contains(&len)
        || !handle
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(ApiError::BadRequest(
            "invalid handle: 3-32 characters, letters, digits, underscores only".to_string(),
        ));
    }
    Ok(handle)
}

fn validate_password(password: &str) -> Result<String, ApiError> {
    let len = password.chars().count();
    if !(PASSWORD_MIN_LEN..=PASSWORD_MAX_LEN).contains(&len) {
        return Err(ApiError::BadRequest(format!(
            "password must be between {PASSWORD_MIN_LEN} and {PASSWORD_MAX_LEN} characters"
        )));
    }
    Ok(password.to_string())
}

/// Map a Postgres unique-violation to a human message; other errors → None.
fn unique_violation(e: &sqlx::Error) -> Option<String> {
    match e {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            Some("email or handle already in use".to_string())
        }
        _ => None,
    }
}
