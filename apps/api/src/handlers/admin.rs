//! Admin handlers: role management, jobs/submissions overview, the
//! admin-editable rate-limit configs (Phase 7; generalized to all keys +
//! audited in Phase 10), audit events, and admin password resets.
//!
//! Read access (`stats`, `rate-limit`, `users`) is granted to admins and
//! moderators — moderators are the oversight role. Writes (role changes,
//! rate-limit edits, password resets) and the audit trail are admin-only.

use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    Json,
};
use chrono::DateTime;
use rand::Rng;
use serde::Deserialize;
use uuid::Uuid;

use crate::audit;
use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::models::{
    AdminPasswordResetResponse, AdminStatementSummary, AdminStats, AuditActor, AuditEventView,
    CloseStatementRequest, CurationStatus, JudgeRunStats, ListAuditEventsQuery, RateLimitView,
    Role, StatementCategory, StatementStatus, SubmissionStats, UpdateRateLimitRequest,
    UpdateUserRoleRequest, User,
};
use crate::pagination::{Page, Pagination};
use crate::queue;
use crate::state::AppState;

/// Hard ceiling for a sane rate limit — beyond this the admin UI mistake
/// (e.g. a typo) should be rejected rather than stored. The DB constraint
/// (value > 0) remains the floor.
const RATE_LIMIT_MAX_VALUE: i32 = 1000;

/// Length of the server-generated temporary password. The spec floor is ≥8
/// chars; we generate 20 from a 57-char unambiguous alphabet (≈116 bits of
/// entropy) — margin over the floor, and it avoids admin-typed weak
/// passwords entirely (the generated one is shown once, never stored).
const TEMP_PASSWORD_LEN: usize = 20;

/// Unambiguous alphabet: no `0/O`, `1/l/I` — admins read this off a screen
/// and type it into a login form once.
const TEMP_PASSWORD_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";

/// Length cap for a statement close reason (Phase 18). Moderators record
/// WHY a statement is taken down; the reason is shown back in the admin
/// tooling and recorded in the audit event. 500 chars is generous for a
/// moderation note and bounds the stored/audited payload.
const MAX_CLOSE_REASON_LEN: usize = 500;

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

    // queue_depth / processing_depth are best-effort: unreachable or
    // unconfigured queues report null (the UI renders "—", never a fake 0).
    let queue_depth = queue::queue_depth(&state.config.redis_url, &state.config.redis_queue).await;
    let processing_depth =
        queue::processing_depth(&state.config.redis_url, &state.config.redis_queue).await;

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
        processing_depth,
    }))
}

// ---------------------------------------------------------------- rate limits

/// Build the admin view of one rate-limit row, resolving `updated_by` to a
/// handle.
async fn rate_limit_view(state: &AppState, key: &str) -> Result<RateLimitView, ApiError> {
    let row = sqlx::query_as::<_, (i32, Option<Uuid>, DateTime<chrono::Utc>)>(
        "SELECT value, updated_by, updated_at FROM rate_limit_configs WHERE key = $1",
    )
    .bind(key)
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
        // Every key is seeded by migrations; a missing row would mean the
        // key is not one this app enforces. Callers 404 before getting here
        // for writes; reads simply omit unknown keys.
        None => return Err(ApiError::NotFound("rate-limit key not found".to_string())),
    };

    Ok(RateLimitView {
        key: key.to_string(),
        value,
        updated_by,
        updated_at,
    })
}

/// GET /api/admin/rate-limit — every configured rate-limit key with its
/// value and audit trail (Phase 10: generalized from the single submission
/// key; the admin UI renders all of them).
pub async fn list_rate_limits(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<RateLimitView>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin, Role::Moderator])?;

    let keys = sqlx::query_scalar::<_, String>("SELECT key FROM rate_limit_configs ORDER BY key")
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    let mut items = Vec::with_capacity(keys.len());
    for key in keys {
        items.push(rate_limit_view(&state, &key).await?);
    }

    Ok(Json(items))
}

/// PUT /api/admin/rate-limit/{key} — set one rate limit.
///
/// Admin only. The key must be one this app seeds/enforces (an unknown key
/// would configure nothing, so it is a 404, not an upsert). The change is
/// audited twice: the row's own `updated_by`/`updated_at` trail and an
/// `audit_events` entry with the old/new values (docs/PLAN.md §7).
pub async fn update_rate_limit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(body): Json<UpdateRateLimitRequest>,
) -> Result<Json<RateLimitView>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin])?;

    if body.value < 1 || body.value > RATE_LIMIT_MAX_VALUE {
        return Err(ApiError::BadRequest(format!(
            "value must be between 1 and {RATE_LIMIT_MAX_VALUE}"
        )));
    }

    // The key set is code-defined (enforcement looks up specific keys);
    // editing an unknown key would silently do nothing.
    let existing: Option<(i32,)> =
        sqlx::query_as("SELECT value FROM rate_limit_configs WHERE key = $1")
            .bind(&key)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let (old_value,) =
        existing.ok_or_else(|| ApiError::NotFound("rate-limit key not found".to_string()))?;

    let caller_id = caller.id();
    sqlx::query(
        "INSERT INTO rate_limit_configs (key, value, updated_by) VALUES ($1, $2, $3)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_by = EXCLUDED.updated_by",
    )
    .bind(&key)
    .bind(body.value)
    .bind(caller_id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    audit::record(
        &state.pool,
        Some(caller_id),
        audit::ACTION_RATE_LIMIT_UPDATED,
        Some("rate_limit_config"),
        None,
        serde_json::json!({ "key": key, "old_value": old_value, "new_value": body.value }),
    )
    .await;

    tracing::info!(
        admin_id = %caller_id,
        key = %key,
        old_value,
        new_value = body.value,
        "rate limit updated"
    );

    Ok(Json(rate_limit_view(&state, &key).await?))
}

// ---------------------------------------------------------------- audit events

/// GET /api/admin/audit-events — the privileged-mutation trail, newest
/// first, paginated, optionally filtered by exact action (admin only).
pub async fn list_audit_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListAuditEventsQuery>,
) -> Result<Json<Page<AuditEventView>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin])?;

    let pagination = Pagination::new(query.page, query.per_page)?;

    let (total, items) = if let Some(action) = query.action.as_deref().filter(|a| !a.is_empty()) {
        let total =
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM audit_events WHERE action = $1")
                .bind(action)
                .fetch_one(&state.pool)
                .await
                .map_err(ApiError::internal)?;

        let items = sqlx::query_as::<_, AuditEventRow>(
            "SELECT ae.id, ae.actor_id, u.handle AS actor_handle, ae.action, ae.target_type,
                    ae.target_id, ae.detail, ae.created_at
             FROM audit_events ae
             LEFT JOIN users u ON u.id = ae.actor_id
             WHERE ae.action = $1
             ORDER BY ae.created_at DESC, ae.id DESC
             LIMIT $2 OFFSET $3",
        )
        .bind(action)
        .bind(pagination.limit())
        .bind(pagination.offset())
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;

        (total, items)
    } else {
        let total = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM audit_events")
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;

        let items = sqlx::query_as::<_, AuditEventRow>(
            "SELECT ae.id, ae.actor_id, u.handle AS actor_handle, ae.action, ae.target_type,
                    ae.target_id, ae.detail, ae.created_at
             FROM audit_events ae
             LEFT JOIN users u ON u.id = ae.actor_id
             ORDER BY ae.created_at DESC, ae.id DESC
             LIMIT $1 OFFSET $2",
        )
        .bind(pagination.limit())
        .bind(pagination.offset())
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;

        (total, items)
    };

    Ok(Json(Page {
        items: items.into_iter().map(AuditEventRow::into_view).collect(),
        page: pagination.page,
        per_page: pagination.per_page,
        total,
    }))
}

#[derive(sqlx::FromRow)]
struct AuditEventRow {
    id: Uuid,
    actor_id: Option<Uuid>,
    actor_handle: Option<String>,
    action: String,
    target_type: Option<String>,
    target_id: Option<Uuid>,
    detail: serde_json::Value,
    created_at: DateTime<chrono::Utc>,
}

impl AuditEventRow {
    fn into_view(self) -> AuditEventView {
        AuditEventView {
            id: self.id,
            actor_id: self.actor_id,
            actor_handle: self.actor_handle,
            action: self.action,
            target_type: self.target_type,
            target_id: self.target_id,
            detail: self.detail,
            created_at: self.created_at,
        }
    }
}

// ---------------------------------------------------------------- password reset

/// Generate the one-time temporary password: server-side CSPRNG, 20 chars
/// from an unambiguous alphabet (shown once, never stored in plaintext).
fn generate_temp_password() -> String {
    let mut rng = rand::thread_rng();
    (0..TEMP_PASSWORD_LEN)
        .map(|_| TEMP_PASSWORD_ALPHABET[rng.gen_range(0..TEMP_PASSWORD_ALPHABET.len())] as char)
        .collect()
}

/// POST /api/admin/users/{id}/reset-password — admin password reset
/// (Phase 10).
///
/// The temporary password is **server-generated** (≥16 chars — this uses 20)
/// and returned exactly once. Decision rationale: an admin-typed password
/// would be a weak-password vector (and would have to be communicated
/// insecurely); a generated one satisfies the spec's length floor with
/// margin, is random, and the response makes clear it is shown once and
/// never stored in plaintext. The reset bumps `auth_version` +
/// `password_changed_at`, invalidating every session the target holds, and
/// records an audit event (the password itself is never recorded).
pub async fn reset_user_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<AdminPasswordResetResponse>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin])?;

    let target = sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    if target.is_none() {
        return Err(ApiError::NotFound("user not found".to_string()));
    }

    let temp_password = generate_temp_password();
    let hash = crate::auth::password::hash_password(&temp_password).map_err(ApiError::internal)?;

    // Bump the auth version so every outstanding session of the target dies
    // with the old password; `password_changed_at` records when.
    sqlx::query(
        "UPDATE users SET password_hash = $1, auth_version = auth_version + 1, \
         password_changed_at = now() WHERE id = $2",
    )
    .bind(hash)
    .bind(id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    audit::record(
        &state.pool,
        Some(caller.id()),
        audit::ACTION_ADMIN_PASSWORD_RESET,
        Some("user"),
        Some(id),
        serde_json::json!({}),
    )
    .await;

    tracing::info!(admin_id = %caller.id(), target_id = %id, "admin password reset");

    let user = sqlx::query_as::<_, User>(
        "SELECT id, email, handle, role, created_at FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(AdminPasswordResetResponse {
        user,
        temp_password,
    }))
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

    audit::record(
        &state.pool,
        Some(caller.id()),
        audit::ACTION_ROLE_CHANGED,
        Some("user"),
        Some(id),
        serde_json::json!({ "from": current_role.to_string(), "to": role.to_string() }),
    )
    .await;

    tracing::info!(
        admin_id = %caller.id(),
        target_id = %id,
        from = %current_role,
        to = %role,
        "user role changed"
    );

    Ok(Json(user))
}

// ---------------------------------------------------------------- statement tooling (Phase 18)

/// The `?status=` filter for GET /api/admin/statements.
///
/// Closed representation (Phase 18 design decision): closed =
/// `closed_at IS NOT NULL` — a closed statement keeps its `status` value
/// (it was published when it was closed), so "published" as a filter means
/// published AND open, and "closed" cuts across the status column. No new
/// enum value and no migration are needed (the close columns were planted
/// by migration 0007).
#[derive(Debug, Clone, Copy)]
enum AdminStatusFilter {
    Draft,
    Published,
    Closed,
}

fn parse_status_filter(raw: Option<&str>) -> Result<Option<AdminStatusFilter>, ApiError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    match raw.to_ascii_lowercase().as_str() {
        "draft" => Ok(Some(AdminStatusFilter::Draft)),
        "published" => Ok(Some(AdminStatusFilter::Published)),
        "closed" => Ok(Some(AdminStatusFilter::Closed)),
        _ => Err(ApiError::BadRequest(format!(
            "invalid status filter: {raw} (expected draft|published|closed)"
        ))),
    }
}

/// Escape a user-supplied string for use inside an ILIKE pattern: the LIKE
/// meta-characters (`%`, `_`) and the escape character itself (`\`) are
/// backslash-escaped, and the query pins `ESCAPE '\'`. Without this a
/// search for "100%" or "a_b" would silently match far more than intended.
fn escape_ilike_pattern(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

#[derive(sqlx::FromRow)]
struct AdminStatementRow {
    id: Uuid,
    slug: String,
    title: String,
    status: StatementStatus,
    category: StatementCategory,
    curation_status: CurationStatus,
    author_handle: String,
    closed_at: Option<DateTime<chrono::Utc>>,
    closed_reason: Option<String>,
    closed_by_handle: Option<String>,
    submission_count: i64,
    created_at: DateTime<chrono::Utc>,
}

impl AdminStatementRow {
    fn into_view(self) -> AdminStatementSummary {
        AdminStatementSummary {
            id: self.id,
            slug: self.slug,
            title: self.title,
            status: self.status,
            category: self.category,
            curation_status: self.curation_status,
            author_handle: self.author_handle,
            closed_at: self.closed_at,
            closed_reason: self.closed_reason,
            closed_by_handle: self.closed_by_handle,
            submission_count: self.submission_count,
            created_at: self.created_at,
        }
    }
}

const ADMIN_STATEMENT_SELECT: &str = "
    SELECT s.id, s.slug, s.title, s.status, s.category, s.curation_status,
           u.handle AS author_handle, s.closed_at, s.closed_reason,
           cb.handle AS closed_by_handle,
           (SELECT COUNT(*)::bigint FROM submissions sub WHERE sub.statement_id = s.id) AS submission_count,
           s.created_at
    FROM statements s
    JOIN users u ON u.id = s.author_id
    LEFT JOIN users cb ON cb.id = s.closed_by
";

/// Load one statement for the close/reopen responses (the row just mutated —
/// a missing row here would mean the statement was deleted mid-request,
/// which the FK graph does not allow for statements).
async fn admin_statement_view(
    state: &AppState,
    id: Uuid,
) -> Result<AdminStatementSummary, ApiError> {
    sqlx::query_as::<_, AdminStatementRow>(&format!("{ADMIN_STATEMENT_SELECT} WHERE s.id = $1"))
        .bind(id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .map(AdminStatementRow::into_view)
        .ok_or_else(|| ApiError::Internal("statement vanished after mutation".to_string()))
}

/// GET /api/admin/statements — the moderation statement list (admin +
/// moderator).
///
/// `?q=` searches the title (case-insensitive, LIKE-meta-characters escaped);
/// `?status=` filters by lifecycle state — `draft`, `published` (published
/// AND open) or `closed` (closed_at IS NOT NULL, cutting across the status
/// column). Newest first. Paginated like every other list endpoint.
pub async fn list_admin_statements(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListAdminStatementsQuery>,
) -> Result<Json<Page<AdminStatementSummary>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin, Role::Moderator])?;

    let pagination = Pagination::new(query.page, query.per_page)?;
    let status_filter = parse_status_filter(query.status.as_deref())?;

    // The `q` predicate is always present (placeholder $1): an empty search
    // term compiles to `ILIKE '%%'`, which matches every (non-null) title —
    // so the limit/offset placeholders stay fixed at $2/$3.
    let pattern = escape_ilike_pattern(query.q.as_deref().unwrap_or(""));
    let mut conditions = vec!["s.title ILIKE '%' || $1 || '%' ESCAPE '\\'"];
    if let Some(filter) = status_filter {
        conditions.push(match filter {
            AdminStatusFilter::Draft => "s.status = 'draft'",
            AdminStatusFilter::Published => "s.status = 'published' AND s.closed_at IS NULL",
            AdminStatusFilter::Closed => "s.closed_at IS NOT NULL",
        });
    }
    let where_sql = format!(" WHERE {}", conditions.join(" AND "));

    let items = sqlx::query_as::<_, AdminStatementRow>(&format!(
        "{ADMIN_STATEMENT_SELECT}{where_sql} ORDER BY s.created_at DESC, s.id DESC LIMIT $2 OFFSET $3"
    ))
    .bind(&pattern)
    .bind(pagination.limit())
    .bind(pagination.offset())
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let total =
        sqlx::query_scalar::<_, i64>(&format!("SELECT COUNT(*) FROM statements s{where_sql}"))
            .bind(&pattern)
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;

    Ok(Json(Page {
        items: items
            .into_iter()
            .map(AdminStatementRow::into_view)
            .collect(),
        page: pagination.page,
        per_page: pagination.per_page,
        total,
    }))
}

/// POST /api/admin/statements/{id}/close — take a statement down (admin +
/// moderator).
///
/// Sets `closed_by`/`closed_at`/`closed_reason` (the Phase 17 columns,
/// planted inert). The statement KEEPS its `status` value — closed is
/// represented by `closed_at IS NOT NULL`, not by a status transition (see
/// [`AdminStatusFilter`]). Effects: the statement vanishes from browse,
/// public detail (non-owners), new submissions and reference solutions;
/// owners keep their views + results. The reason is required (it is the
/// moderation record) and the action is audited (`statement_closed`).
pub async fn close_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<CloseStatementRequest>,
) -> Result<Json<AdminStatementSummary>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin, Role::Moderator])?;

    let reason = body
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError::BadRequest(
                "a close reason is required — it is the moderation record for the takedown"
                    .to_string(),
            )
        })?;
    if reason.chars().count() > MAX_CLOSE_REASON_LEN {
        return Err(ApiError::BadRequest(format!(
            "close reason must be at most {MAX_CLOSE_REASON_LEN} characters"
        )));
    }

    let current: Option<(Option<DateTime<chrono::Utc>>,)> =
        sqlx::query_as("SELECT closed_at FROM statements WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let Some((closed_at,)) = current else {
        return Err(ApiError::NotFound("statement not found".to_string()));
    };
    if closed_at.is_some() {
        return Err(ApiError::Conflict(
            "statement is already closed".to_string(),
        ));
    }

    sqlx::query(
        "UPDATE statements SET closed_by = $2, closed_at = now(), closed_reason = $3 WHERE id = $1",
    )
    .bind(id)
    .bind(caller.id())
    .bind(reason)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    audit::record(
        &state.pool,
        Some(caller.id()),
        audit::ACTION_STATEMENT_CLOSED,
        Some("statement"),
        Some(id),
        serde_json::json!({ "reason": reason }),
    )
    .await;

    tracing::info!(admin_id = %caller.id(), statement_id = %id, "statement closed");

    Ok(Json(admin_statement_view(&state, id).await?))
}

/// POST /api/admin/statements/{id}/reopen — clear a takedown (admin +
/// moderator). Clears `closed_by`/`closed_at`/`closed_reason`; the statement
/// returns to exactly the state it was closed from (it keeps its `status`,
/// which was `published` at close time). Audited (`statement_reopened`,
/// carrying the reason that was cleared).
pub async fn reopen_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<AdminStatementSummary>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    caller.require_role(&[Role::Admin, Role::Moderator])?;

    let current: Option<(Option<DateTime<chrono::Utc>>, Option<String>)> =
        sqlx::query_as("SELECT closed_at, closed_reason FROM statements WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let Some((closed_at, closed_reason)) = current else {
        return Err(ApiError::NotFound("statement not found".to_string()));
    };
    if closed_at.is_none() {
        return Err(ApiError::Conflict("statement is not closed".to_string()));
    }

    sqlx::query(
        "UPDATE statements SET closed_by = NULL, closed_at = NULL, closed_reason = NULL WHERE id = $1",
    )
    .bind(id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    audit::record(
        &state.pool,
        Some(caller.id()),
        audit::ACTION_STATEMENT_REOPENED,
        Some("statement"),
        Some(id),
        serde_json::json!({ "closed_reason": closed_reason }),
    )
    .await;

    tracing::info!(admin_id = %caller.id(), statement_id = %id, "statement reopened");

    Ok(Json(admin_statement_view(&state, id).await?))
}

#[derive(Debug, Deserialize)]
pub struct ListAdminStatementsQuery {
    /// Title search (case-insensitive, ILIKE with escaped meta-characters).
    #[serde(default)]
    pub q: Option<String>,
    /// `draft` | `published` (published AND open) | `closed`.
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
}
