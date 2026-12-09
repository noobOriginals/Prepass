//! Generalized per-user write rate limiter (Phase 10).
//!
//! Write endpoints that cost real server work (statement creation, curation
//! submission → sandbox auto-check) are capped per user per hour. The budget
//! for each action lives in `rate_limit_configs` (key/value, admin-editable
//! via `PUT /api/admin/rate-limit/{key}`); the window itself is an in-memory
//! sliding window keyed `(user_id, action)`.
//!
//! Why in-memory: the budgets guard against churn/abuse, not exact accounting
//! — the same trade-off the login/registration throttles make (per-process,
//! resets on restart). Limits are read from the database on every check (no
//! caching): at this scale that is one indexed primary-key lookup per write,
//! and it makes admin edits take effect immediately.
//!
//! The Phase 5 submission limiter (`submission_per_user_hour`) is unchanged —
//! it counts actual submission rows in the database, which is the right
//! accounting for a persisted resource. This module covers the newer write
//! endpoints where no such row exists yet at check time.

use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

/// Window length for every per-user action limit. The seeded config keys are
/// named `*_per_user_hour` to match.
pub const ACTION_WINDOW: std::time::Duration = std::time::Duration::from_secs(3600);

/// Config key + seeded default for `POST /api/statements` (drafting churn).
pub const KEY_STATEMENT_CREATE: &str = "statement_create_per_user_hour";
pub const DEFAULT_STATEMENT_CREATE: i32 = 10;

/// Config key + seeded default for curation submissions (each one triggers a
/// sandbox auto-check, so the budget is deliberately tighter).
pub const KEY_CURATION_SUBMIT: &str = "curation_submit_per_user_hour";
pub const DEFAULT_CURATION_SUBMIT: i32 = 5;

/// Config key + seeded default for on-demand statement validation (Phase
/// 20): every validation runs the reference solutions against all subtasks
/// in the sandbox — the same cost class as a curation submit. Seeded in
/// migration 0009; admin-editable via the same surface.
pub const KEY_STATEMENT_VALIDATE: &str = "statement_validate_per_user_hour";
pub const DEFAULT_STATEMENT_VALIDATE: i32 = 10;

/// Config key + seeded default for the Phase 23 generator endpoints
/// (`generate-tests` + `stress-test` — one key, one cost class): every run
/// fans out over up to 50 seeds, each seed one sandbox generator run + one
/// run per reference solution (the stress run adds the selected solution's
/// judging pass). Seeded tighter than validation/curation for exactly that
/// fan-out. Seeded in migration 0010; admin-editable via the same surface.
pub const KEY_STATEMENT_GENERATE: &str = "statement_generate_per_user_hour";
pub const DEFAULT_STATEMENT_GENERATE: i32 = 5;

/// Config key + seeded default for the Phase 24 curation comment endpoint
/// (`POST /api/curation/requests/{id}/comments`): every comment is a write
/// on the request's conversation. Comments are CHEAP writes (no sandbox
/// work — unlike curation-submit/validation), so the budget is looser than
/// those, but finite (anti-spam on a two-party thread). Mark-seen and
/// checklist saves are deliberately NOT rate-limited (idempotent
/// UI/editor state, not content creation — documented). Seeded in migration
/// 0011; admin-editable via the same surface.
pub const KEY_CURATION_COMMENT: &str = "curation_comment_per_user_hour";
pub const DEFAULT_CURATION_COMMENT: i32 = 20;

/// Reject the caller with 429 when their hourly budget for `key` is
/// exhausted. The limit is read from `rate_limit_configs` per check; a
/// missing row (should not happen — migrations seed every key) falls back to
/// the seeded default and is logged.
pub async fn enforce(state: &AppState, user_id: Uuid, key: &str) -> Result<(), ApiError> {
    let limit = match read_limit(state, key).await? {
        Some(limit) => limit,
        None => {
            let default = seeded_default(key);
            tracing::warn!(
                key,
                "missing rate_limit_configs row; falling back to seeded default {default}"
            );
            default
        }
    };

    let window_key = format!("{user_id}:{key}");
    if state
        .user_action_throttle
        .check(&window_key, limit.max(0) as u32)
    {
        Ok(())
    } else {
        Err(ApiError::TooManyRequests(format!(
            "rate limit exceeded — at most {limit} per hour for this action; try again later"
        )))
    }
}

async fn read_limit(state: &AppState, key: &str) -> Result<Option<i32>, ApiError> {
    let row = sqlx::query_as::<_, (i32,)>("SELECT value FROM rate_limit_configs WHERE key = $1")
        .bind(key)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    Ok(row.map(|(value,)| value))
}

fn seeded_default(key: &str) -> i32 {
    match key {
        KEY_STATEMENT_CREATE => DEFAULT_STATEMENT_CREATE,
        KEY_CURATION_SUBMIT => DEFAULT_CURATION_SUBMIT,
        KEY_STATEMENT_VALIDATE => DEFAULT_STATEMENT_VALIDATE,
        KEY_STATEMENT_GENERATE => DEFAULT_STATEMENT_GENERATE,
        KEY_CURATION_COMMENT => DEFAULT_CURATION_COMMENT,
        other => {
            tracing::error!(key = other, "no seeded default for rate-limit key");
            1
        }
    }
}
