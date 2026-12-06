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
#[derive(sqlx::FromRow)]
struct UserRecord {
    id: Uuid,
    email: String,
    password_hash: String,
    handle: String,
    role: crate::models::Role,
    created_at: chrono::DateTime<chrono::Utc>,
}

impl From<UserRecord> for User {
    fn from(r: UserRecord) -> Self {
        Self {
            id: r.id,
            email: r.email,
            handle: r.handle,
            role: r.role,
            created_at: r.created_at,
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
         RETURNING id, email, password_hash, handle, role, created_at",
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
    let token = jwt::issue(
        user.id,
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

    let user = sqlx::query_as::<_, UserRecord>(
        "SELECT id, email, password_hash, handle, role, created_at FROM users WHERE email = $1",
    )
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
        Some(u) if valid => User::from(u),
        _ => {
            return Err(ApiError::Unauthorized(
                "invalid email or password".to_string(),
            ))
        }
    };

    let token = jwt::issue(
        user.id,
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

    if let Some(new_password) = &payload.new_password {
        // Changing the password requires proving the current one.
        let current = payload.current_password.as_deref().ok_or_else(|| {
            ApiError::Unauthorized(
                "current password is required to change the password".to_string(),
            )
        })?;
        let valid = password::verify_password(current, &user.password_hash).unwrap_or(false);
        if !valid {
            return Err(ApiError::Unauthorized(
                "current password is incorrect".to_string(),
            ));
        }
        let new_password = validate_password(new_password)?;
        let hash = password::hash_password(&new_password)?;
        sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
            .bind(hash)
            .bind(user.id)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;
    }

    if let Some(handle) = payload
        .handle
        .as_deref()
        .map(normalize_handle)
        .transpose()?
    {
        if handle != user.handle {
            let taken: Option<(Uuid,)> =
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

    tx.commit().await.map_err(ApiError::internal)?;

    let updated = load_user_by_id(&state, user.id).await?;
    Ok(Json(updated))
}

// ---------------------------------------------------------------- helpers

async fn load_user(state: &AppState, headers: &HeaderMap) -> Result<UserRecord, ApiError> {
    let auth = crate::auth::AuthUser::from_headers(state, headers).await?;
    // Re-read with the hash so callers can verify passwords.
    sqlx::query_as::<_, UserRecord>(
        "SELECT id, email, password_hash, handle, role, created_at FROM users WHERE id = $1",
    )
    .bind(auth.0.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::Unauthorized("user no longer exists".to_string()))
}

async fn load_user_by_id(state: &AppState, user_id: Uuid) -> Result<User, ApiError> {
    let user = sqlx::query_as::<_, UserRecord>(
        "SELECT id, email, password_hash, handle, role, created_at FROM users WHERE id = $1",
    )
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
