//! Curation workflow (Phase 6): submit-for-curation, auto-check recording,
//! and curator review (approve / reject).
//!
//! Flow (docs/PLAN.md §6):
//!   author submits (published, user_uploaded statement with reference
//!   solutions) → auto-check enqueued → worker runs the reference solution(s)
//!   against ALL subtasks → pending (awaiting curator) or rejected (with the
//!   failure detail; author may fix and resubmit) → curator approves (the
//!   statement moves to the Curated category) or rejects (with a note).
//!
//! Visibility:
//!   - Submit + author request list: statement owner only.
//!   - Curator list/detail/approve/reject: curators + admins only.
//!   - Curator detail additionally served to the statement owner (reviewer
//!     sees hidden subtasks + reference solutions; owner already owns them).
//!
//! The auto-check runs in the worker (never on the API host). Hidden subtask
//! data and reference solutions never leave through the public API; the
//! curation detail is served only to the two authorized roles above.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::handlers::statements;
use crate::models::{
    CurationDecision, CurationDecisionRequest, CurationRequest, CurationRequestDetail,
    CurationStatus, Language, ReferenceSolution, Role, StatementCategory, StatementStatus,
};
use crate::pagination::{Page, Pagination};
use crate::queue;
use crate::rate_limit;
use crate::state::AppState;

// ---------------------------------------------------------------- row types

#[derive(sqlx::FromRow)]
struct StatementRow {
    id: Uuid,
    language: Language,
    category: StatementCategory,
    curation_status: CurationStatus,
    status: StatementStatus,
    author_id: Uuid,
    reference_solutions: sqlx::types::Json<Vec<ReferenceSolution>>,
    /// Phase 18 close lifecycle: non-null means the statement is closed.
    closed_at: Option<DateTime<Utc>>,
}

/// Lightweight statement lifecycle probe for the approve/reject paths
/// (Phase 18) — status + close fields only, no subtask/reference loading.
#[derive(sqlx::FromRow)]
struct StatementLifecycle {
    status: StatementStatus,
    closed_at: Option<DateTime<Utc>>,
}

async fn load_statement_lifecycle(
    state: &AppState,
    statement_id: Uuid,
) -> Result<Option<StatementLifecycle>, ApiError> {
    sqlx::query_as::<_, StatementLifecycle>(
        "SELECT status, closed_at FROM statements WHERE id = $1",
    )
    .bind(statement_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)
}

#[derive(sqlx::FromRow)]
struct RequestRow {
    id: Uuid,
    statement_id: Uuid,
    statement_slug: String,
    statement_title: String,
    submitter_id: Uuid,
    submitter_handle: String,
    reviewer_id: Option<Uuid>,
    reviewer_handle: Option<String>,
    decision: CurationDecision,
    note: Option<String>,
    decided_at: Option<DateTime<Utc>>,
    reference_solution_passed: Option<bool>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    /// Phase 19: the revision pinned at submit time (NULL for legacy rows).
    revision_no: Option<i32>,
    /// Phase 19: the statement's current revision (correlated subquery —
    /// every statement has a revision baseline, so this is always >= 1).
    current_revision_no: i32,
}

// ---------------------------------------------------------------- helpers

async fn load_statement_by_slug(
    state: &AppState,
    slug: &str,
) -> Result<Option<StatementRow>, ApiError> {
    sqlx::query_as::<_, StatementRow>(
        "SELECT id, language, category, curation_status, status, author_id, reference_solutions, closed_at \
         FROM statements WHERE slug = $1",
    )
    .bind(slug)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)
}

fn request_row_to_dto(row: &RequestRow) -> CurationRequest {
    CurationRequest {
        id: row.id,
        statement_id: row.statement_id,
        statement_slug: row.statement_slug.clone(),
        statement_title: row.statement_title.clone(),
        submitter_id: row.submitter_id,
        submitter_handle: row.submitter_handle.clone(),
        reviewer_id: row.reviewer_id,
        reviewer_handle: row.reviewer_handle.clone(),
        decision: row.decision,
        note: row.note.clone(),
        decided_at: row.decided_at,
        reference_solution_passed: row.reference_solution_passed,
        created_at: row.created_at,
        updated_at: row.updated_at,
        revision_no: row.revision_no,
        current_revision_no: row.current_revision_no,
        // Phase 19 indicator: the statement moved on since this request's
        // pinned version. Legacy (NULL-pinned) requests carry no pin → the
        // indicator stays off (documented behavior).
        has_newer_revisions: row
            .revision_no
            .is_some_and(|pinned| row.current_revision_no > pinned),
    }
}

const REQUEST_SELECT: &str = "
    SELECT cr.id, cr.statement_id, s.slug AS statement_slug, s.title AS statement_title,
           cr.submitter_id, u.handle AS submitter_handle,
           cr.reviewer_id, ru.handle AS reviewer_handle,
           cr.decision, cr.note, cr.decided_at, cr.reference_solution_passed,
           cr.created_at, cr.updated_at, cr.revision_no,
           (SELECT COALESCE(MAX(sr.revision_no), 0)
              FROM statement_revisions sr WHERE sr.statement_id = s.id) AS current_revision_no
    FROM curation_requests cr
    JOIN statements s ON s.id = cr.statement_id
    JOIN users u ON u.id = cr.submitter_id
    LEFT JOIN users ru ON ru.id = cr.reviewer_id
";

async fn load_request_row(
    state: &AppState,
    request_id: Uuid,
) -> Result<Option<RequestRow>, ApiError> {
    sqlx::query_as::<_, RequestRow>(&format!("{REQUEST_SELECT} WHERE cr.id = $1"))
        .bind(request_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)
}

async fn build_detail(
    state: &AppState,
    request: &RequestRow,
) -> Result<CurationRequestDetail, ApiError> {
    let statement = statements::author_view_by_id(state, request.statement_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;
    Ok(CurationRequestDetail {
        request: request_row_to_dto(request),
        statement,
    })
}

// ---------------------------------------------------------------- handlers

/// POST /api/author/statements/{slug}/curation-requests — submit for curation.
///
/// Creates the request row, flips the statement to `pending` and enqueues
/// the auto-check. On enqueue failure the request is rolled back (503).
pub async fn submit_curation_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<(StatusCode, Json<CurationRequest>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    let row = load_statement_by_slug(&state, &slug)
        .await?
        .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    if row.author_id != caller.id() {
        // Existence is not leaked to non-owners (same stance as the
        // authoring endpoints).
        return Err(ApiError::NotFound("statement not found".to_string()));
    }

    if row.status != StatementStatus::Published {
        return Err(ApiError::BadRequest(
            "only published statements can be submitted for curation".to_string(),
        ));
    }

    // Phase 18: a closed statement must not enter the review queue — the
    // takedown removed it from the public surface; reviewers should never
    // see it. (A closed statement keeps status = 'published', so the check
    // above does not catch it.)
    if row.closed_at.is_some() {
        return Err(ApiError::Conflict(
            "statement is closed — it cannot be submitted for curation".to_string(),
        ));
    }

    if row.category != StatementCategory::UserUploaded {
        return Err(ApiError::BadRequest(
            "this statement is already curated — it does not need review".to_string(),
        ));
    }

    if row.curation_status == CurationStatus::Approved {
        return Err(ApiError::Conflict(
            "this statement is already approved — no resubmission is needed".to_string(),
        ));
    }

    let solutions = row.reference_solutions.0;
    if solutions.is_empty() {
        return Err(ApiError::BadRequest(
            "user-uploaded statements must include at least one reference solution before being submitted for curation".to_string(),
        ));
    }
    let mismatched = solutions.iter().any(|s| s.language != row.language);
    if mismatched {
        return Err(ApiError::BadRequest(
            "every reference solution must use the statement's language (auto-check runs in that language)".to_string(),
        ));
    }

    // One pending request per statement (a rejected one may be resubmitted).
    let pending: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM curation_requests WHERE statement_id = $1 AND decision = 'pending'",
    )
    .bind(row.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if pending.is_some() {
        return Err(ApiError::Conflict(
            "a curation request is already pending for this statement".to_string(),
        ));
    }

    // Phase 20 quality-lint gate — "surfaced before curation": a bad shape
    // must not enter the review queue (duplicate titles, incoherent limits,
    // malformed files payloads, reference-language mismatches...). Error-
    // severity findings 400 with the structured findings; warnings pass.
    let findings = crate::lint::lint_stored_statement(&state, row.id).await?;
    crate::lint::reject_if_blocked(&findings)?;

    // Per-user hourly submission budget (Phase 10) — each submission triggers
    // a sandbox auto-check, so the budget is tight. Checked after the
    // business rules (a 409/400 costs the caller nothing) and before the
    // request row is created.
    rate_limit::enforce(&state, caller.id(), rate_limit::KEY_CURATION_SUBMIT).await?;

    // Capture the prior curation status so a failed enqueue can restore it.
    let previous_status = row.curation_status;

    // The request row and the statement flip are one atomic unit. Phase 19:
    // the request ALSO pins the statement's current revision — the exact
    // version the reviewer will see. (The subquery returns NULL only when
    // the statement has no revisions at all, which the migration-0008
    // backfill + create-baseline invariant rules out; the nullable column
    // absorbs it defensively.)
    let request_id = {
        let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
        let request_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO curation_requests (statement_id, submitter_id, decision, revision_no) \
             VALUES ($1, $2, 'pending', \
                     (SELECT MAX(revision_no) FROM statement_revisions WHERE statement_id = $1)) \
             RETURNING id",
        )
        .bind(row.id)
        .bind(caller.id())
        .fetch_one(&mut *tx)
        .await
        .map_err(ApiError::internal)?;

        sqlx::query("UPDATE statements SET curation_status = 'pending' WHERE id = $1")
            .bind(row.id)
            .execute(&mut *tx)
            .await
            .map_err(ApiError::internal)?;

        tx.commit().await.map_err(ApiError::internal)?;
        request_id
    };

    if let Err(e) = queue::enqueue_curation_check(
        &state.config.redis_url,
        &state.config.redis_queue,
        request_id,
    )
    .await
    {
        // Roll back the optimistic insert so the author can retry cleanly.
        let _ = sqlx::query("DELETE FROM curation_requests WHERE id = $1")
            .bind(request_id)
            .execute(&state.pool)
            .await;
        let _ = sqlx::query("UPDATE statements SET curation_status = $2 WHERE id = $1")
            .bind(row.id)
            .bind(previous_status)
            .execute(&state.pool)
            .await;
        return Err(e);
    }

    let request_row = load_request_row(&state, request_id)
        .await?
        .ok_or_else(|| ApiError::Internal("curation request vanished after enqueue".to_string()))?;

    Ok((StatusCode::CREATED, Json(request_row_to_dto(&request_row))))
}

/// GET /api/author/statements/{slug}/curation-requests — the owner's
/// requests for their own statement, newest first.
pub async fn list_my_curation_requests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<Vec<CurationRequest>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    let row = load_statement_by_slug(&state, &slug)
        .await?
        .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    if row.author_id != caller.id() {
        // Existence is not leaked to non-owners.
        return Err(ApiError::NotFound("statement not found".to_string()));
    }

    let rows = sqlx::query_as::<_, RequestRow>(&format!(
        "{REQUEST_SELECT} WHERE cr.statement_id = $1 ORDER BY cr.created_at DESC, cr.id DESC"
    ))
    .bind(row.id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(rows.iter().map(request_row_to_dto).collect()))
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    /// `pending` (default), `approved`, `rejected`, or `all`.
    #[serde(default)]
    pub decision: Option<String>,
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
}

/// Parse the ?decision= filter — `pending` (default), `approved`,
/// `rejected`, or `all` (no filter).
fn parse_decision_filter(raw: Option<&str>) -> Result<Option<CurationDecision>, ApiError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Some(CurationDecision::Pending));
    };
    if raw.eq_ignore_ascii_case("all") {
        return Ok(None);
    }
    match raw.to_ascii_lowercase().as_str() {
        "pending" => Ok(Some(CurationDecision::Pending)),
        "approved" => Ok(Some(CurationDecision::Approved)),
        "rejected" => Ok(Some(CurationDecision::Rejected)),
        _ => Err(ApiError::BadRequest(format!(
            "invalid decision filter: {raw} (expected pending|approved|rejected|all)"
        ))),
    }
}

/// GET /api/curation/requests — curators/admins: the review inbox.
/// ?decision=defaults to "pending"; ?decision=all returns everything.
pub async fn list_curation_requests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Json<Page<CurationRequest>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    require_reviewer(&caller)?;

    let pagination = Pagination::new(query.page, query.per_page)?;
    let filter = parse_decision_filter(query.decision.as_deref())?;

    let (rows, total) = match filter {
        Some(decision) => {
            let rows = sqlx::query_as::<_, RequestRow>(&format!(
                "{REQUEST_SELECT} WHERE cr.decision = $1 ORDER BY cr.created_at DESC, cr.id DESC LIMIT $2 OFFSET $3"
            ))
            .bind(decision)
            .bind(pagination.limit())
            .bind(pagination.offset())
            .fetch_all(&state.pool)
            .await
            .map_err(ApiError::internal)?;

            let total = sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM curation_requests cr WHERE cr.decision = $1",
            )
            .bind(decision)
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;

            (rows, total)
        }
        None => {
            let rows = sqlx::query_as::<_, RequestRow>(&format!(
                "{REQUEST_SELECT} ORDER BY cr.created_at DESC, cr.id DESC LIMIT $1 OFFSET $2"
            ))
            .bind(pagination.limit())
            .bind(pagination.offset())
            .fetch_all(&state.pool)
            .await
            .map_err(ApiError::internal)?;

            let total = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM curation_requests")
                .fetch_one(&state.pool)
                .await
                .map_err(ApiError::internal)?;

            (rows, total)
        }
    };

    Ok(Json(Page {
        items: rows.iter().map(request_row_to_dto).collect(),
        page: pagination.page,
        per_page: pagination.per_page,
        total,
    }))
}

/// GET /api/curation/requests/{id} — reviewer detail, or the statement owner.
pub async fn get_curation_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<CurationRequestDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    let row = load_request_row(&state, id)
        .await?
        .ok_or_else(|| ApiError::NotFound("curation request not found".to_string()))?;

    let is_reviewer = matches!(caller.0.role, Role::Curator | Role::Admin);
    let is_owner = row.submitter_id == caller.id();
    if !is_reviewer && !is_owner {
        // Existence is not leaked to unrelated users.
        return Err(ApiError::NotFound("curation request not found".to_string()));
    }

    build_detail(&state, &row).await.map(Json)
}

/// Load the request for an approve/reject call.
async fn load_pending_request_for_review(
    state: &AppState,
    caller: &AuthUser,
    id: Uuid,
) -> Result<RequestRow, ApiError> {
    require_reviewer(caller)?;

    let row = load_request_row(state, id)
        .await?
        .ok_or_else(|| ApiError::NotFound("curation request not found".to_string()))?;

    if row.decision != CurationDecision::Pending {
        return Err(ApiError::Conflict(
            "this curation request has already been reviewed".to_string(),
        ));
    }

    Ok(row)
}

/// POST /api/curation/requests/{id}/approve — curator/admin.
///
/// Phase 18: approving requires the statement to be PUBLISHED and OPEN. The
/// reachable case: the author unpublished the statement (or a moderator
/// closed it) while the request was pending — unpublish deliberately leaves
/// curation untouched, so the request is still pending but the statement is
/// no longer approvable. The curator gets a clear 409 naming the blocker
/// ("statement is unpublished — the author must republish it"); the guarded
/// UPDATE below stays as the race backstop. Rejection is NOT blocked in
/// these states — a rejection is feedback to the author, never a public act
/// (see reject_curation_request).
pub async fn approve_curation_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(payload): Json<CurationDecisionRequest>,
) -> Result<Json<CurationRequestDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_pending_request_for_review(&state, &caller, id).await?;

    // Statement lifecycle pre-check (Phase 18) — clear 409s for the
    // unpublished/closed cases instead of the generic guarded-UPDATE conflict.
    if let Some(lifecycle) = load_statement_lifecycle(&state, row.statement_id).await? {
        if lifecycle.status != StatementStatus::Published {
            return Err(ApiError::Conflict(
                "statement is unpublished — the author must republish it before this request can be approved"
                    .to_string(),
            ));
        }
        if lifecycle.closed_at.is_some() {
            return Err(ApiError::Conflict(
                "statement is closed — it cannot be approved".to_string(),
            ));
        }
    }

    // The auto-check must have passed before a curator can approve.
    if row.reference_solution_passed != Some(true) {
        return Err(ApiError::Conflict(
            "the auto-check has not passed yet — this request cannot be approved".to_string(),
        ));
    }

    let note = payload
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Flip the statement to Curated and close the request in one transaction
    // — only if the statement is still a user-uploaded published, OPEN
    // statement awaiting review. The status/closed guards are the race
    // backstop for the lifecycle pre-check above (the author could
    // unpublish, or a moderator close, between the check and the commit).
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;

    let updated = sqlx::query(
        "UPDATE statements SET category = 'curated', curation_status = 'approved' \
         WHERE id = $1 AND status = 'published' AND closed_at IS NULL AND category = 'user_uploaded' AND curation_status = 'pending'",
    )
    .bind(row.statement_id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    if updated.rows_affected() == 0 {
        tx.rollback().await.map_err(ApiError::internal)?;
        return Err(ApiError::Conflict(
            "this statement is no longer awaiting curation".to_string(),
        ));
    }

    sqlx::query(
        "UPDATE curation_requests SET decision = 'approved', reviewer_id = $2, note = $3, decided_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(caller.id())
    .bind(note)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    tx.commit().await.map_err(ApiError::internal)?;

    let row = load_request_row(&state, id).await?.ok_or_else(|| {
        ApiError::Internal("curation request vanished after approval".to_string())
    })?;
    build_detail(&state, &row).await.map(Json)
}

/// POST /api/curation/requests/{id}/reject — curator/admin. The note is
/// required; it is the feedback the author will see.
///
/// Phase 18: rejection deliberately does NOT require the statement to be
/// published (or open). The reachable case: the author unpublished the
/// statement while the request was pending — the rejection is the feedback
/// loop closing, not a public act, so it must not be blocked. (Approval is
/// the state-changing act and IS guarded — see approve_curation_request.)
pub async fn reject_curation_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(payload): Json<CurationDecisionRequest>,
) -> Result<Json<CurationRequestDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_pending_request_for_review(&state, &caller, id).await?;

    let note = payload
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError::BadRequest(
                "a rejection note is required — it is the feedback the author sees".to_string(),
            )
        })?
        .to_string();

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;

    // No `status = 'published'` guard here (Phase 18): a rejection works
    // even if the author unpublished the statement mid-review — the guard
    // keeps only the curation-state conditions.
    let updated = sqlx::query(
        "UPDATE statements SET curation_status = 'rejected' \
         WHERE id = $1 AND category = 'user_uploaded' AND curation_status = 'pending'",
    )
    .bind(row.statement_id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    if updated.rows_affected() == 0 {
        tx.rollback().await.map_err(ApiError::internal)?;
        return Err(ApiError::Conflict(
            "this statement is no longer awaiting curation".to_string(),
        ));
    }

    sqlx::query(
        "UPDATE curation_requests SET decision = 'rejected', reviewer_id = $2, note = $3, decided_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(caller.id())
    .bind(&note)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    tx.commit().await.map_err(ApiError::internal)?;

    let row = load_request_row(&state, id).await?.ok_or_else(|| {
        ApiError::Internal("curation request vanished after rejection".to_string())
    })?;
    build_detail(&state, &row).await.map(Json)
}

fn require_reviewer(caller: &AuthUser) -> Result<(), ApiError> {
    caller.require_role(&[Role::Curator, Role::Admin])
}
