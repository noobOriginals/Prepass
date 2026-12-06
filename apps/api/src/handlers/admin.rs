//! Admin handlers (Phase 7): role management, jobs/submissions overview,
//! and the admin-configurable rate limit with an audit trail.
//!
//! Read access (`stats`, `rate-limit`, `users`) is granted to admins and
//! moderators — moderators are the oversight role. Writes (role changes,
//! rate-limit edits) are admin-only.

use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use chrono::DateTime;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::models::{
    AdminStats, AuditActor, JudgeRunStats, RateLimitView, Role, SubmissionStats,
    UpdateRateLimitRequest, UpdateUserRoleRequest, User,
};
use crate::queue;
use crate::state::AppState;

/// The key whose value admins may edit (docs/PLAN.md §1 decision 11/17).
const RATE_LIMIT_KEY: &str = "submission_per_user_hour";

/// Hard ceiling for a sane rate limit — beyond this the admin UI mistake
/// (e.g. a typo) should be rejected rather than stored. The DB constraint
/// (value > 0) remains the floor.
const RATE_LIMIT_MAX_VALUE: i32 = 1000;

/// Mirrors the seeded default (migrations/0003). Only returned when the
/// rate_limit_configs row is missing — migrations always seed it.
const DEFAULT_RATE_LIMIT: i32 = 15;

// ---------------------------------------------------------------- stats

/// GET /api/admin/stats — jobs/submissions overview: counts by status,
/// throughput (hour/24h/7d), judge-run durations and the current queue depth.
pub async fn get_stats(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<AdminStats>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin, Role::Moderator])?;

    let users = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users")
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    let (total, queued, compiling, running, scored, failed, last_hour, last_24h, last_7d) =
        sqlx::query_as::<_, (i64, i64, i64, i64, i64, i64, i64, i64, i64)>(
            "SELECT COUNT(*) AS total,
                    COUNT(*) FILTER (WHERE status = 'queued') AS queued,
                    COUNT(*) FILTER (WHERE status = 'compiling') AS compiling,
                    COUNT(*) FILTER (WHERE status = 'running') AS running,
                    COUNT(*) FILTER (WHERE status = 'scored') AS scored,
                    COUNT(*) FILTER (WHERE status = 'failed') AS failed,
                    COUNT(*) FILTER (WHERE created_at >= now() - interval '1 hour') AS last_hour,
                    COUNT(*) FILTER (WHERE created_at >= now() - interval '24 hours') AS last_24h,
                    COUNT(*) FILTER (WHERE created_at >= now() - interval '7 days') AS last_7d
             FROM submissions",
        )
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    let (runs_total, runs_24h, avg_duration_ms) = sqlx::query_as::<_, (i64, i64, Option<f64>)>(
        "SELECT COUNT(*) AS total,
                COUNT(*) FILTER (WHERE created_at >= now() - interval '24 hours') AS last_24h,
                AVG(duration_ms)::double precision AS avg_duration_ms
         FROM judge_runs",
    )
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    // queue_depth is best-effort: unreachable/unconfigured queues report null.
    let queue_depth = queue::queue_depth(&state.config.redis_url, &state.config.redis_queue).await;

    Ok(Json(AdminStats {
        users,
        submissions: SubmissionStats {
            total,
            queued,
            compiling,
            running,
            scored,
            failed,
            last_hour,
            last_24h,
            last_7d,
        },
        judge_runs: JudgeRunStats {
            total: runs_total,
            last_24h: runs_24h,
            avg_duration_ms: avg_duration_ms.map(|ms| ms.round() as i64),
        },
        queue_depth,
    }))
}

// ---------------------------------------------------------------- rate limit

async fn rate_limit_view(state: &AppState) -> Result<RateLimitView, ApiError> {
    let row = sqlx::query_as::<_, (i32, Option<Uuid>, DateTime<chrono::Utc>)>(
        "SELECT value, updated_by, updated_at FROM rate_limit_configs WHERE key = $1",
    )
    .bind(RATE_LIMIT_KEY)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let (value, updated_by, updated_at) = match row {
        Some((value, updated_by, updated_at)) => {
            let actor = match updated_by {
                Some(id) => {
                    let actor = sqlx::query_as::<_, (Uuid, String)>(
                        "SELECT id, handle FROM users WHERE id = $1",
                    )
                    .bind(id)
                    .fetch_optional(&state.pool)
                    .await
                    .map_err(ApiError::internal)?
                    .map(|(id, handle)| AuditActor { id, handle });
                    actor
                }
                None => None,
            };
            (value, actor, updated_at)
        }
        None => (DEFAULT_RATE_LIMIT, None, chrono::Utc::now()),
    };

    Ok(RateLimitView {
        key: RATE_LIMIT_KEY.to_string(),
        value,
        updated_by,
        updated_at,
    })
}

/// GET /api/admin/rate-limit — current limit + who last changed it.
pub async fn get_rate_limit(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<RateLimitView>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin, Role::Moderator])?;

    Ok(Json(rate_limit_view(&state).await?))
}

/// PUT /api/admin/rate-limit — set the global submission rate limit.
/// Admin only. The change is auditable via `updated_by` / `updated_at`
/// (docs/PLAN.md §7).
pub async fn update_rate_limit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<UpdateRateLimitRequest>,
) -> Result<Json<RateLimitView>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin])?;

    if body.value < 1 || body.value > RATE_LIMIT_MAX_VALUE {
        return Err(ApiError::BadRequest(format!(
            "value must be between 1 and {RATE_LIMIT_MAX_VALUE}"
        )));
    }

    let caller_id = caller.id();
    sqlx::query(
        "INSERT INTO rate_limit_configs (key, value, updated_by) VALUES ($1, $2, $3)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_by = EXCLUDED.updated_by",
    )
    .bind(RATE_LIMIT_KEY)
    .bind(body.value)
    .bind(caller_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    tracing::info!(
        admin_id = %caller_id,
        value = body.value,
        "rate limit updated"
    );

    Ok(Json(rate_limit_view(&state).await?))
}

// ---------------------------------------------------------------- role changes

/// PATCH /api/admin/users/{id}/role — change a user's role (admin only).
///
/// Guards: you cannot change your own role (lockout prevention), and the
/// last remaining admin cannot be demoted. The change takes effect on the
/// next request — roles are re-read from the database per request.
pub async fn update_user_role(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateUserRoleRequest>,
) -> Result<Json<User>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin])?;

    let role = body.role.parse::<Role>().map_err(|_| {
        ApiError::BadRequest(format!(
            "invalid role {:?} — expected one of: user, author, curator, moderator, admin",
            body.role
        ))
    })?;

    if id == caller.id() {
        return Err(ApiError::BadRequest(
            "cannot change your own role — demote your own admin account from another admin"
                .to_string(),
        ));
    }

    let target = sqlx::query_as::<_, (Uuid, Role)>("SELECT id, role FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::NotFound("user not found".to_string()))?;

    let (_, current_role) = target;

    if current_role == Role::Admin && role != Role::Admin {
        let admins =
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM users WHERE role = 'admin'")
                .fetch_one(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        if admins <= 1 {
            return Err(ApiError::BadRequest(
                "cannot demote the last admin — promote another admin first".to_string(),
            ));
        }
    }

    let user = sqlx::query_as::<_, User>(
        "UPDATE users SET role = $1 WHERE id = $2
         RETURNING id, email, handle, role, created_at",
    )
    .bind(role)
    .bind(id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    tracing::info!(
        admin_id = %caller.id(),
        target_id = %id,
        from = %current_role,
        to = %role,
        "user role changed"
    );

    Ok(Json(user))
}
