//! Public user profiles (Phase 25 — roadmap 4: visible contributor identity).
//!
//! `GET /api/users/{handle}/profile` is PUBLIC (no auth — the same class as
//! browse/statement detail) and returns ONLY the public surface: handle,
//! role (public — browse shows it), joined date, reputation, contribution
//! history (published + open statements with their curation state) and
//! submission COUNTS. The leak rule is pinned by the phase-25 leak-scan
//! test: no email, no user id, no password hash, no `auth_version`, no
//! rate-limit state, no raw submission data ever leaves through this path.
//!
//! Scope decisions (documented):
//!   * Contribution history = PUBLISHED, OPEN statements only — the exact
//!     browse visibility rule (`status = 'published' AND closed_at IS
//!     NULL`). Drafts are private; a closed (taken-down) statement must not
//!     resurrect on a profile. Each row carries the curation badge it would
//!     show in browse (`category`); `curation_status`/`status` ride the
//!     contract (both are already public on the browse DTO).
//!   * Submission activity = counts only (`total` + `scored`) — the spec's
//!     public-safe shape. No per-submission rows, no scores, no statement
//!     references.
//!   * Unknown handles answer 404 (the same shape as a missing statement —
//!     nothing to hide: handles are public via browse author links).
//!
//! Not rate-limited: a public read, like browse/statement detail (the
//! Phase 10 limiter guards writes).

use axum::{
    extract::{Path, State},
    Json,
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::error::ApiError;
use crate::models::{
    CurationStatus, Role, StatementCategory, StatementStatus, UserProfile, UserProfileStatement,
    UserProfileSubmissions,
};
use crate::state::AppState;

/// Internal row — carries the user id for the follow-up queries ONLY. The
/// id never reaches the response (the `UserProfile` DTO is built
/// explicitly from the public fields below).
#[derive(sqlx::FromRow)]
struct ProfileRow {
    id: Uuid,
    handle: String,
    role: Role,
    created_at: DateTime<Utc>,
    reputation: i32,
}

#[derive(sqlx::FromRow)]
struct ProfileStatementRow {
    slug: String,
    title: String,
    category: StatementCategory,
    curation_status: CurationStatus,
    status: StatementStatus,
    created_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct ProfileSubmissionCounts {
    total: i64,
    scored: i64,
}

/// GET /api/users/{handle}/profile — the public profile (no auth).
pub async fn get_user_profile(
    State(state): State<AppState>,
    Path(handle): Path<String>,
) -> Result<Json<UserProfile>, ApiError> {
    // Handles are stored normalized (trim + lowercase — handlers/auth.rs
    // `normalize_handle`); normalize the request the same way so a
    // capitalized/whitespaced URL still finds the account. An invalid shape
    // simply matches nothing → the same 404 (no separate validation needed).
    let handle = handle.trim().to_ascii_lowercase();

    let user = sqlx::query_as::<_, ProfileRow>(
        "SELECT id, handle, role, created_at, reputation FROM users WHERE handle = $1",
    )
    .bind(&handle)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("user not found".to_string()))?;

    // Contribution history — published + open only (the documented scope
    // decision above), newest first.
    let statement_rows = sqlx::query_as::<_, ProfileStatementRow>(
        "SELECT slug, title, category, curation_status, status, created_at \
         FROM statements \
         WHERE author_id = $1 AND status = 'published' AND closed_at IS NULL \
         ORDER BY created_at DESC, id DESC",
    )
    .bind(user.id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    // Submission activity — counts only (one aggregate query; no raw
    // submission data is read into the response).
    let counts = sqlx::query_as::<_, ProfileSubmissionCounts>(
        "SELECT COUNT(*)::bigint AS total, \
                COUNT(*) FILTER (WHERE status = 'scored')::bigint AS scored \
         FROM submissions WHERE user_id = $1",
    )
    .bind(user.id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(UserProfile {
        handle: user.handle,
        role: user.role,
        joined_at: user.created_at,
        reputation: user.reputation,
        statements: statement_rows
            .into_iter()
            .map(|row| UserProfileStatement {
                slug: row.slug,
                title: row.title,
                category: row.category,
                curation_status: row.curation_status,
                status: row.status,
                created_at: row.created_at,
            })
            .collect(),
        submissions: UserProfileSubmissions {
            total: counts.total,
            scored: counts.scored,
        },
    }))
}
