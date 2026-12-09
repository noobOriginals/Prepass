//! Statement validation + quality-lint endpoints (Phase 20).
//!
//!   * `POST /api/author/statements/{slug}/validate` — owner; enqueues an
//!     on-demand validation job (the SAME Redis queue, `job_type`
//!     discriminator + BOTH ids — the statement to check and the row the
//!     worker finalizes, finalize-own-row) and records a
//!     `statement_validations` row in `running`. Requires ≥1 reference
//!     solution (validation runs them against every subtask) and allows
//!     only ONE running validation per statement (409; the migration's
//!     partial unique index is the race backstop). Rate-limited — every
//!     validation runs sandbox work (the Phase 6 curation-submit
//!     rationale).
//!   * `GET /api/author/statements/{slug}/validation` — owner; the LATEST
//!     validation row (the polling endpoint the edit page's Validate panel
//!     uses). 404 when the statement was never validated.
//!   * `GET /api/author/statements/{slug}/lint` — owner; the quality-lint
//!     report (both severities) for the stored statement. The BLOCKING
//!     publish/curation-submit gates live in the respective handlers
//!     (error-severity findings 400 with structured findings; warnings
//!     pass).
//!
//! Authorization: owner-only for the POST (the trigger is the author's
//! action — rate-limited sandbox work). The two READ endpoints (latest
//! validation + lint) are owner-OR-reviewer since Phase 24: the curation
//! review page's quality panel shows the curator the latest validation +
//! lint findings alongside the auto-check. Reviewer scope = curator/admin
//! AND the statement carries ≥ 1 curation request — the SAME exposure class
//! as the curation review payload and the revision endpoints (handlers/
//! revisions.rs): a statement nobody ever submitted for review is not in
//! any reviewer's scope, and moderators are deliberately excluded.
//! Everyone else gets the same 404 as a missing statement (existence is
//! never leaked). Hidden-data rule: the per-subtask reference timings/
//! verdicts are data the author already owns (they authored the subtasks
//! AND the reference solutions); no public endpoint reads
//! `statement_validations`, so no new hidden-data surface exists for
//! non-authors.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::lint;
use crate::models::{
    LintReport, ReferenceSolution, Role, StatementValidation, ValidationDetail, ValidationStatus,
    ValidationSubtaskResult,
};
use crate::queue;
use crate::rate_limit;
use crate::state::AppState;

// ---------------------------------------------------------------- row types

#[derive(sqlx::FromRow)]
struct ValidationRow {
    id: Uuid,
    statement_id: Uuid,
    status: ValidationStatus,
    passed: Option<bool>,
    detail: Option<serde_json::Value>,
    per_subtask: Option<serde_json::Value>,
    requested_by: Uuid,
    created_at: DateTime<Utc>,
    completed_at: Option<DateTime<Utc>>,
}

/// The columns the statement-owner gate needs (slug → id + owner).
#[derive(sqlx::FromRow)]
struct StatementAccess {
    id: Uuid,
    author_id: Uuid,
    reference_solutions: serde_json::Value,
}

/// Owner-or-reviewer access for the READ endpoints (Phase 24 quality panel):
/// the statement's owner, or a curator/admin when the statement carries at
/// least one curation request (the reviewer's scope — the same exposure
/// class as the curation review payload and the revision endpoints; the
/// moderator is deliberately excluded). Returns the statement id or a 404
/// (existence is not leaked — the same 404 shape everywhere else).
async fn load_read_access(
    state: &AppState,
    caller: &AuthUser,
    slug: &str,
) -> Result<Uuid, ApiError> {
    let row = sqlx::query_as::<_, StatementAccess>(
        "SELECT id, author_id, reference_solutions FROM statements WHERE slug = $1",
    )
    .bind(slug)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    if row.author_id == caller.id() {
        return Ok(row.id);
    }

    let is_reviewer = matches!(caller.0.role, Role::Curator | Role::Admin);
    if is_reviewer {
        let has_request: Option<(Uuid,)> = sqlx::query_as(
            "SELECT cr.id FROM curation_requests cr WHERE cr.statement_id = $1 LIMIT 1",
        )
        .bind(row.id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;
        if has_request.is_some() {
            return Ok(row.id);
        }
    }

    Err(ApiError::NotFound("statement not found".to_string()))
}

const VALIDATION_SELECT: &str = "
    SELECT id, statement_id, status, passed, detail, per_subtask, requested_by,
           created_at, completed_at
    FROM statement_validations
";

fn validation_dto(row: &ValidationRow) -> Result<StatementValidation, ApiError> {
    // Typed reads — a malformed jsonb fails loudly (500) instead of
    // silently degrading, the same stance as the revision snapshots. The
    // worker writes exactly the snake_case shapes these DTOs decode
    // (pinned by the schema contract test).
    let detail: Option<ValidationDetail> = row
        .detail
        .as_ref()
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|e| ApiError::internal(format!("validation detail jsonb: {e}")))?;
    let per_subtask: Option<Vec<ValidationSubtaskResult>> = row
        .per_subtask
        .as_ref()
        .map(|v| {
            serde_json::from_value::<Vec<ValidationSubtaskResult>>(v.clone())
                .map_err(|e| ApiError::internal(format!("validation per_subtask jsonb: {e}")))
        })
        .transpose()?;

    Ok(StatementValidation {
        id: row.id,
        statement_id: row.statement_id,
        status: row.status,
        passed: row.passed,
        detail,
        per_subtask,
        requested_by: row.requested_by,
        created_at: row.created_at,
        completed_at: row.completed_at,
    })
}

// ---------------------------------------------------------------- handlers

/// POST /api/author/statements/{slug}/validate — enqueue an on-demand
/// validation (owner only).
pub async fn validate_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<(StatusCode, Json<StatementValidation>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    let row = sqlx::query_as::<_, StatementAccess>(
        "SELECT id, author_id, reference_solutions FROM statements WHERE slug = $1",
    )
    .bind(&slug)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    if row.author_id != caller.id() {
        // Existence is not leaked to non-owners.
        return Err(ApiError::NotFound("statement not found".to_string()));
    }

    // Validation runs the reference solutions — without one there is
    // nothing to check (the curation submit has the same rule).
    let solutions: Vec<ReferenceSolution> =
        serde_json::from_value(row.reference_solutions.clone()).map_err(ApiError::internal)?;
    if solutions.is_empty() {
        return Err(ApiError::BadRequest(
            "add at least one reference solution before validating — validation runs them against every subtask"
                .to_string(),
        ));
    }

    // One running validation per statement (the partial unique index is the
    // race backstop — a 23505 below becomes the same 409).
    let running: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM statement_validations WHERE statement_id = $1 AND status = 'running'",
    )
    .bind(row.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if running.is_some() {
        return Err(ApiError::Conflict(
            "a validation is already running for this statement — wait for it to finish"
                .to_string(),
        ));
    }

    // Per-user hourly budget (Phase 10 limiter): every validation is sandbox
    // work — the standing "never bypass the rate limiter" rule. Checked
    // after the business rules (a 400/409 costs the caller nothing) and
    // before the row is created.
    rate_limit::enforce(&state, caller.id(), rate_limit::KEY_STATEMENT_VALIDATE).await?;

    // The row is created BEFORE the enqueue (the polling endpoint must see
    // `running` immediately); a failed enqueue rolls it back (the
    // curation-submit rollback pattern).
    let validation_id = {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO statement_validations (statement_id, status, requested_by) \
             VALUES ($1, 'running', $2) RETURNING id",
        )
        .bind(row.id)
        .bind(caller.id())
        .fetch_one(&state.pool)
        .await
        .map_err(|e| {
            // Race with a concurrent validate: the partial unique index
            // rejects the second running row — same 409 as the pre-check.
            if let sqlx::Error::Database(db) = &e {
                if db.code().as_deref() == Some("23505") {
                    return ApiError::Conflict(
                        "a validation is already running for this statement — wait for it to finish"
                            .to_string(),
                    );
                }
            }
            ApiError::internal(e)
        })?;
        id
    };

    // The job carries BOTH ids — the statement to check and the row the
    // worker finalizes (finalize-own-row, Phase 20 review).
    if let Err(e) = queue::enqueue_statement_validation(
        &state.config.redis_url,
        &state.config.redis_queue,
        row.id,
        validation_id,
    )
    .await
    {
        let _ = sqlx::query("DELETE FROM statement_validations WHERE id = $1")
            .bind(validation_id)
            .execute(&state.pool)
            .await;
        return Err(e);
    }

    let row = sqlx::query_as::<_, ValidationRow>(&format!("{VALIDATION_SELECT} WHERE id = $1"))
        .bind(validation_id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    Ok((StatusCode::CREATED, Json(validation_dto(&row)?)))
}

/// GET /api/author/statements/{slug}/validation — the LATEST validation
/// row (the polling endpoint; Phase 24: also served to the statement's
/// reviewers — the quality panel). 404 when the statement was never
/// validated (and for callers outside the owner/reviewer scope — existence
/// is not leaked).
pub async fn get_latest_validation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<StatementValidation>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let statement_id = load_read_access(&state, &caller, &slug).await?;

    let row = sqlx::query_as::<_, ValidationRow>(&format!(
        "{VALIDATION_SELECT} WHERE statement_id = $1 \
         ORDER BY created_at DESC, id DESC LIMIT 1"
    ))
    .bind(statement_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| {
        ApiError::NotFound("no validation has run for this statement yet".to_string())
    })?;

    Ok(Json(validation_dto(&row)?))
}

/// GET /api/author/statements/{slug}/lint — the quality-lint report for
/// the stored statement (both severities; Phase 24: also served to the
/// statement's reviewers — the quality panel). The blocking
/// publish/curation-submit gates run the same engine (crate::lint) and 400
/// with the error-severity findings.
pub async fn lint_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<LintReport>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let statement_id = load_read_access(&state, &caller, &slug).await?;

    let findings = lint::lint_stored_statement(&state, statement_id).await?;
    Ok(Json(LintReport { findings }))
}
