//! Curation workflow (Phase 6) + curation v2 (Phase 24): submit-for-curation,
//! auto-check recording, curator review (approve / reject), the comment
//! thread, and the editorial checklist.
//!
//! Flow (docs/PLAN.md §6):
//!   author submits (published, user_uploaded statement with reference
//!   solutions) → auto-check enqueued → worker runs the reference solution(s)
//!   against ALL subtasks → pending (awaiting curator) or rejected (with the
//!   failure detail; author may fix and resubmit) → curator approves (the
//!   statement moves to the Curated category) or rejects (Phase 24: the
//!   rejection REQUIRES at least one failed checklist item — the failed
//!   items + notes are the structured author feedback; the free-text note
//!   is optional).
//!
//! Phase 24 — the conversation + the checklist (migration 0011):
//!   - Comments: a FLAT per-request thread (migration-0011 decision) between
//!     the two parties of the request — the submitter and curators/admins
//!     (the review payload's audience; strangers 404). Markdown bodies
//!     (sanitized by the frontend renderer — the API stores text), capped,
//!     soft-deleted, rate-limited via the Phase 10 limiter. The in-app badge
//!     is the comment count + a per-user "new" state (comment_seen_by map).
//!   - Checklist: the five editorial items stored on the request
//!     (curation_requests.checklist) — live-savable (PUT) AND saved with the
//!     decision; rejection requires failed items → structured feedback.
//!
//! Visibility:
//!   - Submit + author request list: statement owner only.
//!   - Curator list/detail/approve/reject/checklist: curators + admins only.
//!   - Curator detail additionally served to the statement owner (reviewer
//!     sees hidden subtasks + reference solutions; owner already owns them).
//!   - Comments + checklist + seen-marking: the request scope — curators/
//!     admins + the request's submitter (same audience as the review
//!     payload; the hidden-subtask rule keeps all of it out of every public
//!     surface).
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
    CurationComment, CurationCommentList, CurationCommentRequest, CurationDecision,
    CurationDecisionRequest, CurationRequest, CurationRequestDetail, CurationStatus,
    EditorialChecklist, Language, ReferenceSolution, Role, StatementCategory, StatementStatus,
    MAX_CHECKLIST_NOTE_LEN, MAX_CURATION_COMMENT_LEN,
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
    /// Phase 24: the editorial checklist (jsonb — decoded to the typed DTO
    /// in `request_row_to_dto`; NULL until a curator records one).
    checklist: Option<serde_json::Value>,
    /// Phase 24: non-deleted comment count (correlated subquery — the
    /// in-app badge's count).
    comment_count: i64,
    /// Phase 24: the per-user last-view map for the comment badge's "new"
    /// state (never served in a DTO — internal scope state).
    comment_seen_by: Option<serde_json::Value>,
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

fn request_row_to_dto(row: &RequestRow) -> Result<CurationRequest, ApiError> {
    // Typed read — a malformed checklist jsonb fails loudly (500) instead
    // of silently degrading, the same stance as the validation/generation
    // DTOs. The column is written only by these handlers (typed DTO →
    // jsonb), so a decode failure means external tampering.
    let checklist: Option<EditorialChecklist> = row
        .checklist
        .as_ref()
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|e| ApiError::internal(format!("curation checklist jsonb: {e}")))?;

    Ok(CurationRequest {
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
        checklist,
        comment_count: row.comment_count,
    })
}

const REQUEST_SELECT: &str = "
    SELECT cr.id, cr.statement_id, s.slug AS statement_slug, s.title AS statement_title,
           cr.submitter_id, u.handle AS submitter_handle,
           cr.reviewer_id, ru.handle AS reviewer_handle,
           cr.decision, cr.note, cr.decided_at, cr.reference_solution_passed,
           cr.created_at, cr.updated_at, cr.revision_no, cr.checklist, cr.comment_seen_by,
           (SELECT COALESCE(MAX(sr.revision_no), 0)
              FROM statement_revisions sr WHERE sr.statement_id = s.id) AS current_revision_no,
           (SELECT COUNT(*) FROM curation_comments cc
             WHERE cc.request_id = cr.id AND cc.deleted_at IS NULL) AS comment_count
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
        request: request_row_to_dto(request)?,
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
    // The friendly 409 path — the partial unique index (migration 0019) is
    // the race backstop for submissions that slip past this check
    // concurrently (23505 → the same 409; the statement_validations stance).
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
    //
    // R-phase 3 (review M1): the pre-check above is check-then-insert — two
    // concurrent submissions (a double-click) can BOTH pass it. The partial
    // unique index (migration 0019) is the backstop: the loser's INSERT gets
    // SQLSTATE 23505, mapped to the SAME 409 the pre-check returns. The
    // flip is guarded (`AND curation_status <> 'pending'` + the
    // affected-row check) so it fails safe on data drift — a statement
    // marked pending while no pending request exists — instead of silently
    // re-flipping (the INSERT rolls back with the tx).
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
        .map_err(|e| {
            // Race with a concurrent submit: the partial unique index
            // (migration 0019) rejects the second pending row — the same
            // 409 as the pre-check (the validation.rs pattern).
            if let sqlx::Error::Database(db) = &e {
                if db.code().as_deref() == Some("23505") {
                    return ApiError::Conflict(
                        "a curation request is already pending for this statement".to_string(),
                    );
                }
            }
            ApiError::internal(e)
        })?;

        let flipped = sqlx::query(
            "UPDATE statements SET curation_status = 'pending' \
             WHERE id = $1 AND curation_status <> 'pending'",
        )
        .bind(row.id)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;

        // No row back == the guard matched nothing (the race backstop for
        // the flip — the same stance as approve/reject): drift, fail safe.
        if flipped.rows_affected() == 0 {
            tx.rollback().await.map_err(ApiError::internal)?;
            return Err(ApiError::Conflict(
                "this statement is already awaiting curation".to_string(),
            ));
        }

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

    Ok((StatusCode::CREATED, Json(request_row_to_dto(&request_row)?)))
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

    rows.iter()
        .map(request_row_to_dto)
        .collect::<Result<Vec<_>, _>>()
        .map(Json)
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

    let items = rows
        .iter()
        .map(request_row_to_dto)
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Json(Page {
        items,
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
///
/// Phase 25: the approval transaction ALSO awards the statement's author the
/// curator-accepted reputation (+10) — atomic with the flip (the events log
/// row + the `users.reputation` bump commit with the decision or roll back
/// with it). A request can only be approved once (pending-only + the guarded
/// flip), so the award fires exactly once per curation approval.
///
/// Phase 28: an optional `tags` override (the spec's "curators may adjust
/// tags on approval") — `Some(names)` replaces the author's tag set
/// atomically with the approval (an empty list clears it); `None`/omitted
/// keeps the author's tags. The reject path ignores the field.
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

    // Phase 24: approval does NOT require a checklist (documented stance —
    // the checklist is the structured core of a REJECTION's feedback; the
    // approve path stays unblocked). When the payload carries one, it is
    // validated (note cap) and saved with the decision.
    let checklist = match &payload.checklist {
        Some(checklist) => {
            validate_checklist_notes(checklist)?;
            Some(
                serde_json::to_value(checklist)
                    .map_err(|e| ApiError::internal(format!("checklist serialize: {e}")))?,
            )
        }
        None => None,
    };

    // Phase 28: the curator's tag override (the spec's "curators may
    // adjust tags on approval"). Normalized UP FRONT (a 400 costs nothing
    // — the Phase 24 ordering); the resolution + link swap ride the
    // approval transaction below, ATOMIC with the decision (a 409'd
    // approval changes nothing). `Some(names)` REPLACES the author's tag
    // set (an empty list clears it); `None` keeps the author's tags.
    let curator_tags = match payload.tags.as_deref() {
        Some(raw) => Some(crate::handlers::tags::normalize_tag_names(raw)?),
        None => None,
    };

    // Flip the statement to Curated and close the request in one transaction
    // — only if the statement is still a user-uploaded published, OPEN
    // statement awaiting review. The status/closed guards are the race
    // backstop for the lifecycle pre-check above (the author could
    // unpublish, or a moderator close, between the check and the commit).
    // Phase 25: the guarded flip RETURNS the author — the curator-accepted
    // reputation award (+10) below goes to the author of the statement that
    // was just curated.
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;

    let curated_author: Option<Uuid> = sqlx::query_scalar(
        "UPDATE statements SET category = 'curated', curation_status = 'approved' \
         WHERE id = $1 AND status = 'published' AND closed_at IS NULL AND category = 'user_uploaded' AND curation_status = 'pending' \
         RETURNING author_id",
    )
    .bind(row.statement_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    // No row back == the guard matched nothing (the race backstop).
    let Some(author_id) = curated_author else {
        tx.rollback().await.map_err(ApiError::internal)?;
        return Err(ApiError::Conflict(
            "this statement is no longer awaiting curation".to_string(),
        ));
    };

    // COALESCE keeps a checklist-less approval from clobbering a checklist
    // the curator live-saved earlier (the payload checklist, when present,
    // is the authoritative snapshot).
    sqlx::query(
        "UPDATE curation_requests SET decision = 'approved', reviewer_id = $2, note = $3, decided_at = now(), \
         checklist = COALESCE($4::jsonb, checklist) WHERE id = $1",
    )
    .bind(id)
    .bind(caller.id())
    .bind(note)
    .bind(checklist)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    // Phase 25: the curator-accepted reputation award (+10) — ATOMIC with
    // the approval: the reputation_events row + the users.reputation bump
    // commit WITH the decision or roll back with it (the reputation module's
    // atomicity contract). Idempotent per request: a request can only be
    // approved once (the pending-only check in load_pending_request_for_review
    // + the guarded flip above), so the award fires exactly once per curation
    // approval — pinned by the phase-25 tests. reputation_events IS the audit
    // log for the award (no separate audit_events entry — see the module docs).
    crate::reputation::award_curator_accepted(&mut tx, author_id, row.statement_id).await?;

    // Phase 28: the curator's tag override — the adjusted tag set replaces
    // the author's links in the SAME transaction (assign-or-create: the
    // names resolve exactly like the authoring path). Skipped entirely
    // when the payload carries no `tags` (the author's set stands).
    if let Some(names) = curator_tags {
        let tag_ids = crate::handlers::tags::resolve_tag_ids(&mut tx, &names).await?;
        crate::handlers::tags::set_statement_tags(&mut tx, row.statement_id, &tag_ids).await?;
    }

    tx.commit().await.map_err(ApiError::internal)?;

    let row = load_request_row(&state, id).await?.ok_or_else(|| {
        ApiError::Internal("curation request vanished after approval".to_string())
    })?;
    build_detail(&state, &row).await.map(Json)
}

/// POST /api/curation/requests/{id}/reject — curator/admin.
///
/// Phase 24 — structured rejection: the free-text note is OPTIONAL; the
/// rejection's structured feedback is the editorial checklist's FAILED items
/// (+ their notes), and rejecting with ZERO failed items is a 400 —
/// "rejections must be actionable". The effective checklist is the payload's
/// (when present) or the one live-saved on the request; the effective
/// checklist is persisted with the decision so the author sees exactly which
/// items failed and why (via the request DTO — author list / review payload).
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

    // Phase 24: the structured gate — at least one FAILED checklist item.
    // The payload's checklist wins over the stored one (the review page
    // live-saves, but the decision carries the authoritative snapshot — a
    // note typed but not yet saved still counts).
    let effective: Option<EditorialChecklist> = match &payload.checklist {
        Some(checklist) => {
            validate_checklist_notes(checklist)?;
            Some(checklist.clone())
        }
        None => row
            .checklist
            .as_ref()
            .map(|v| serde_json::from_value::<EditorialChecklist>(v.clone()))
            .transpose()
            .map_err(|e| ApiError::internal(format!("curation checklist jsonb: {e}")))?,
    };
    let effective = effective.ok_or_else(|| {
        ApiError::BadRequest(
            "mark at least one checklist item as failed — rejections must be actionable"
                .to_string(),
        )
    })?;
    if !effective.has_failures() {
        return Err(ApiError::BadRequest(
            "mark at least one checklist item as failed — rejections must be actionable"
                .to_string(),
        ));
    }
    let checklist_json = serde_json::to_value(&effective)
        .map_err(|e| ApiError::internal(format!("checklist serialize: {e}")))?;

    // The free-text note remains as an OPTIONAL additional field (Phase 24:
    // the failed items are the structured core; the note supplements).
    let note = payload
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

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
        "UPDATE curation_requests SET decision = 'rejected', reviewer_id = $2, note = $3, decided_at = now(), \
         checklist = $4::jsonb WHERE id = $1",
    )
    .bind(id)
    .bind(caller.id())
    .bind(note)
    .bind(checklist_json)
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

// ---------------------------------------------------------------- Phase 24: comments + checklist

/// Validate every checklist item's note against the cap (Phase 24). The
/// item KEYS are the stable vocabulary the author feedback renders in order.
fn validate_checklist_notes(checklist: &EditorialChecklist) -> Result<(), ApiError> {
    let violations = checklist.note_violations();
    if violations.is_empty() {
        return Ok(());
    }
    Err(ApiError::BadRequest(format!(
        "checklist note exceeds {MAX_CHECKLIST_NOTE_LEN} characters: {}",
        violations.join(", ")
    )))
}

/// Load the request for the comment/checklist/seen scope: curators/admins,
/// or the request's SUBMITTER — the two parties of the conversation (the
/// same audience as the review payload). Strangers get the same 404 as a
/// missing request (existence is not leaked).
async fn load_request_in_scope(
    state: &AppState,
    caller: &AuthUser,
    id: Uuid,
) -> Result<RequestRow, ApiError> {
    let row = load_request_row(state, id)
        .await?
        .ok_or_else(|| ApiError::NotFound("curation request not found".to_string()))?;

    let is_reviewer = matches!(caller.0.role, Role::Curator | Role::Admin);
    let is_submitting_party = row.submitter_id == caller.id();
    if !is_reviewer && !is_submitting_party {
        // Existence is not leaked to unrelated users.
        return Err(ApiError::NotFound("curation request not found".to_string()));
    }

    Ok(row)
}

#[derive(sqlx::FromRow)]
struct CommentRow {
    id: Uuid,
    request_id: Uuid,
    author_id: Uuid,
    author_handle: String,
    /// NULL when soft-deleted — the API retracts the content with the
    /// deletion (the row stays for the audit trail; the UI shows
    /// "[deleted]").
    body: Option<String>,
    created_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
    deleted_by_handle: Option<String>,
}

const COMMENT_SELECT: &str = "
    SELECT cc.id, cc.request_id, cc.author_id, u.handle AS author_handle,
           CASE WHEN cc.deleted_at IS NULL THEN cc.body ELSE NULL END AS body,
           cc.created_at, cc.deleted_at, du.handle AS deleted_by_handle
    FROM curation_comments cc
    JOIN users u ON u.id = cc.author_id
    LEFT JOIN users du ON du.id = cc.deleted_by
";

fn comment_dto(row: &CommentRow) -> CurationComment {
    CurationComment {
        id: row.id,
        request_id: row.request_id,
        author_id: row.author_id,
        author_handle: row.author_handle.clone(),
        body: row.body.clone(),
        created_at: row.created_at,
        deleted_at: row.deleted_at,
        deleted_by_handle: row.deleted_by_handle.clone(),
    }
}

/// The caller's last thread view from `curation_requests.comment_seen_by`
/// (the `{user_id: rfc3339}` map — migration 0011). The map is written ONLY
/// by the mark-seen endpoint (always well-formed); a decode failure degrades
/// to "never seen" with a warning rather than 500ing a badge read.
fn seen_at_for(seen: &Option<serde_json::Value>, user_id: Uuid) -> Option<DateTime<Utc>> {
    let map: std::collections::HashMap<String, String> = match seen {
        Some(v) => serde_json::from_value(v.clone()).unwrap_or_else(|e| {
            tracing::warn!(err = %e, "malformed comment_seen_by map; treating as empty");
            std::collections::HashMap::new()
        }),
        None => std::collections::HashMap::new(),
    };
    map.get(&user_id.to_string())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc))
}

/// GET /api/curation/requests/{id}/comments — the flat thread
/// (chronological) and the caller's "new" state for the badge: comments
/// created after the caller's last view, excluding the caller's own and
/// soft-deleted ones. Scope: curators/admins and the request's submitter
/// (strangers 404).
pub async fn list_curation_comments(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<CurationCommentList>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_request_in_scope(&state, &caller, id).await?;

    let comments = sqlx::query_as::<_, CommentRow>(&format!(
        "{COMMENT_SELECT} WHERE cc.request_id = $1 ORDER BY cc.created_at ASC, cc.id ASC"
    ))
    .bind(id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let last_seen = seen_at_for(&row.comment_seen_by, caller.id());
    let new_comment_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM curation_comments \
         WHERE request_id = $1 AND deleted_at IS NULL AND author_id <> $2 \
           AND ($3::timestamptz IS NULL OR created_at > $3)",
    )
    .bind(id)
    .bind(caller.id())
    .bind(last_seen)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(CurationCommentList {
        comments: comments.iter().map(comment_dto).collect(),
        new_comment_count,
    }))
}

/// POST /api/curation/requests/{id}/comments — post a comment (both sides:
/// the submitter and curators/admins). Body: markdown text, non-empty after
/// trim, capped at `MAX_CURATION_COMMENT_LEN` (the Phase 13 sanitized
/// renderer is the XSS boundary — the API stores text verbatim). Rate-
/// limited via the Phase 10 limiter (every comment is a write).
pub async fn post_curation_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(payload): Json<CurationCommentRequest>,
) -> Result<(StatusCode, Json<CurationComment>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    // Scope check only — the request row itself is not needed here.
    load_request_in_scope(&state, &caller, id).await?;

    let body = payload.body.trim();
    if body.is_empty() {
        return Err(ApiError::BadRequest(
            "a comment body is required".to_string(),
        ));
    }
    if body.chars().count() > MAX_CURATION_COMMENT_LEN {
        return Err(ApiError::BadRequest(format!(
            "comment body exceeds {MAX_CURATION_COMMENT_LEN} characters"
        )));
    }

    // Per-user hourly budget (Phase 10 limiter) — checked AFTER the input
    // validation (a 400 costs the caller nothing, the Phase 10 ordering) and
    // BEFORE the row is created.
    rate_limit::enforce(&state, caller.id(), rate_limit::KEY_CURATION_COMMENT).await?;

    let body = body.to_string();
    let comment_id: Uuid = sqlx::query_scalar(
        "INSERT INTO curation_comments (request_id, author_id, body) \
         VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(id)
    .bind(caller.id())
    .bind(&body)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let comment = sqlx::query_as::<_, CommentRow>(&format!("{COMMENT_SELECT} WHERE cc.id = $1"))
        .bind(comment_id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    Ok((StatusCode::CREATED, Json(comment_dto(&comment))))
}

/// DELETE /api/curation/requests/{id}/comments/{comment_id} — SOFT delete.
///
/// Rule (documented): the comment's AUTHOR, or a curator/admin on the
/// request's scope. The row is kept (deleted_at/deleted_by set); the API
/// serves it with body = null from then on (deletion retracts the content);
/// the UI renders "[deleted]". Out-of-scope callers and already-deleted
/// comments answer the same 404 (existence not leaked); an IN-scope caller
/// without the right (the submitter on someone else's comment) gets a clear
/// 403 — the comment is visible in their thread. Not rate-limited: a delete
/// is not content creation (and is idempotent-by-404 after the first).
pub async fn delete_curation_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, comment_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<CurationComment>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    // Scope check only — the request row itself is not needed here (the
    // comment's own request_id is validated below).
    load_request_in_scope(&state, &caller, id).await?;

    // The comment must belong to the request in the path (a mismatch is a
    // 404, never a cross-request leak).
    let existing: Option<(Uuid, Uuid, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT request_id, author_id, deleted_at FROM curation_comments WHERE id = $1",
    )
    .bind(comment_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let (request_id, author_id, deleted_at) =
        existing.ok_or_else(|| ApiError::NotFound("comment not found".to_string()))?;
    if request_id != id {
        return Err(ApiError::NotFound("comment not found".to_string()));
    }
    if deleted_at.is_some() {
        // Already soft-deleted — invisible from here on.
        return Err(ApiError::NotFound("comment not found".to_string()));
    }

    let is_reviewer = matches!(caller.0.role, Role::Curator | Role::Admin);
    let is_own_comment = author_id == caller.id();
    if !is_reviewer && !is_own_comment {
        // The caller reached here WITHIN the request scope (the scope gate
        // above) — i.e. the submitter — but is neither the comment's author
        // nor a reviewer. The comment is visible in their thread, so a clear
        // 403 (not an existence-hiding 404).
        return Err(ApiError::Forbidden(
            "only the comment's author or a curator/admin can delete it".to_string(),
        ));
    }

    sqlx::query("UPDATE curation_comments SET deleted_at = now(), deleted_by = $2 WHERE id = $1")
        .bind(comment_id)
        .bind(caller.id())
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    let comment = sqlx::query_as::<_, CommentRow>(&format!("{COMMENT_SELECT} WHERE cc.id = $1"))
        .bind(comment_id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    Ok(Json(comment_dto(&comment)))
}

/// POST /api/curation/requests/{id}/comments/seen — mark the caller's thread
/// view as "now" (the badge's "new" state: comments created after this
/// timestamp, excluding the caller's own, stop counting). Scope: the request
/// scope (curators/admins + submitter). NOT rate-limited — an idempotent
/// UI-state update, not content creation (documented). The response is the
/// refreshed list (new_comment_count is 0 right after marking).
pub async fn mark_curation_comments_seen(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<CurationCommentList>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    // Scope check only — the request row itself is not needed here.
    load_request_in_scope(&state, &caller, id).await?;

    let now = Utc::now().to_rfc3339();
    // Atomic jsonb merge — concurrent markers for different users never
    // clobber each other's entries.
    sqlx::query(
        "UPDATE curation_requests \
         SET comment_seen_by = COALESCE(comment_seen_by, '{}'::jsonb) || jsonb_build_object($2::text, $3::text) \
         WHERE id = $1",
    )
    .bind(id)
    .bind(caller.id().to_string())
    .bind(&now)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    // Refreshed list — same queries as the list endpoint (the seen map now
    // carries the caller's fresh timestamp, so the new count recomputes to
    // 0 for them).
    let seen_row = sqlx::query_scalar::<_, Option<serde_json::Value>>(
        "SELECT comment_seen_by FROM curation_requests WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let last_seen = seen_at_for(&seen_row, caller.id());

    let comments = sqlx::query_as::<_, CommentRow>(&format!(
        "{COMMENT_SELECT} WHERE cc.request_id = $1 ORDER BY cc.created_at ASC, cc.id ASC"
    ))
    .bind(id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let new_comment_count = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM curation_comments \
         WHERE request_id = $1 AND deleted_at IS NULL AND author_id <> $2 \
           AND ($3::timestamptz IS NULL OR created_at > $3)",
    )
    .bind(id)
    .bind(caller.id())
    .bind(last_seen)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    Ok(Json(CurationCommentList {
        comments: comments.iter().map(comment_dto).collect(),
        new_comment_count,
    }))
}

/// PUT /api/curation/requests/{id}/checklist — live-save the editorial
/// checklist (Phase 24: "updated as the curator works"; the decision ALSO
/// carries the checklist as the authoritative snapshot). Curators/admins
/// ONLY (the checklist is the curator's editorial tool — the author sees the
/// failed items on rejection, never the working state). Pending-only: a
/// decided request is read-only (409). Not rate-limited — an editor state
/// update, not content creation (documented).
///
/// Authz (existence-hiding): out-of-scope callers get the same 404 as a
/// missing request (the module's convention for request-scoped endpoints —
/// a stranger cannot tell an existing request from a missing one); the
/// request's SUBMITTER is in scope but not a reviewer → a clear 403 (the
/// approve/reject precedent for privileged actions on in-scope resources).
pub async fn update_curation_checklist(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(payload): Json<EditorialChecklist>,
) -> Result<Json<CurationRequest>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    let row = load_request_row(&state, id)
        .await?
        .ok_or_else(|| ApiError::NotFound("curation request not found".to_string()))?;

    // Scope BEFORE payload validation — an auth failure is never masked by
    // a 400 (and a 400 here reveals nothing about the request either way).
    let is_reviewer = matches!(caller.0.role, Role::Curator | Role::Admin);
    if !is_reviewer {
        if row.submitter_id != caller.id() {
            // Out of scope — existence is not leaked (same 404 shape as a
            // missing request).
            return Err(ApiError::NotFound("curation request not found".to_string()));
        }
        // In scope (the submitter) but not a reviewer.
        return Err(ApiError::Forbidden(
            "only curators and admins can save the editorial checklist".to_string(),
        ));
    }
    validate_checklist_notes(&payload)?;

    if row.decision != CurationDecision::Pending {
        return Err(ApiError::Conflict(
            "this curation request has already been reviewed".to_string(),
        ));
    }

    let checklist = serde_json::to_value(&payload)
        .map_err(|e| ApiError::internal(format!("checklist serialize: {e}")))?;
    sqlx::query("UPDATE curation_requests SET checklist = $2::jsonb WHERE id = $1")
        .bind(id)
        .bind(checklist)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    let row = load_request_row(&state, id)
        .await?
        .ok_or_else(|| ApiError::Internal("curation request vanished".to_string()))?;
    request_row_to_dto(&row).map(Json)
}
