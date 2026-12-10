//! Submission handlers: upload (rate-limited) + status tracking + results.
//!
//! Flow: multipart upload → validate → rate limit → insert submission row →
//! write source file → enqueue to Redis. The API never judges anything —
//! it only persists and enqueues; the worker (Phase 4) does the rest.
//!
//! Hidden subtask data never leaves the server: results responses carry only
//! the per-subtask verdicts/times/memory/scores and non-sensitive diff
//! summaries, never hidden inputs or expected outputs.

use axum::{
    extract::{Multipart, Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::models::{
    ComparisonType, ContestStatus, ContestVisibility, CurationStatus, FileEntry, IoMode, Language,
    PracticeSessionStatus, PublicExampleSubtask, ReferenceSolution, ReferenceSolutionResponse,
    Role, StatementCategory, StatementStatus, SubmissionCreated, SubmissionDetail,
    SubmissionSource, SubmissionStatementRef, SubmissionStatus, SubmissionSummary,
    SubtaskResultDto, SubtaskVerdict,
};
use crate::pagination::{Page, Pagination};
use crate::queue;
use crate::state::AppState;
use crate::storage;
// Phase 16: the upload writes through the storage abstraction (trait method
// on the LocalDriver held by AppState).
use prepass_storage::Storage;

// ---------------------------------------------------------------- queries

const STATEMENT_REF_SELECT: &str = "
    SELECT s.id, s.slug, s.title, s.category, s.curation_status, s.status, s.language, s.io_mode,
           u.handle AS author_handle, s.closed_at, s.closed_reason
    FROM statements s
    JOIN users u ON u.id = s.author_id
";

#[derive(sqlx::FromRow)]
struct StatementMetaRow {
    id: Uuid,
    slug: String,
    title: String,
    category: StatementCategory,
    curation_status: CurationStatus,
    status: StatementStatus,
    language: Language,
    io_mode: IoMode,
    author_handle: String,
    /// Phase 18 close lifecycle: non-null means the statement is closed.
    closed_at: Option<DateTime<Utc>>,
    closed_reason: Option<String>,
}

#[derive(sqlx::FromRow)]
struct ExampleSubtaskRow {
    io_mode: Option<IoMode>,
    input_text: Option<String>,
    input_files: Option<SqlxJson<Vec<FileEntry>>>,
    expected_output: Option<String>,
    expected_files: Option<SqlxJson<Vec<FileEntry>>>,
    time_target_ms: i32,
    time_limit_ms: i32,
    memory_limit_mb: i32,
    comparison: ComparisonType,
    tolerance: Option<f64>,
}

#[derive(sqlx::FromRow)]
struct SubmissionRow {
    id: Uuid,
    statement_id: Uuid,
    language: Language,
    status: SubmissionStatus,
    failure_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct SubtaskResultRow {
    position: i32,
    verdict: SubtaskVerdict,
    time_ms: Option<i32>,
    memory_kb: Option<i64>,
    output_score: f64,
    time_factor: f64,
    memory_ok: bool,
    score: f64,
    diff_summary: Option<String>,
    /// Phase 23: the grading METHOD flag (comparison = custom_evaluator) —
    /// drives the results page's partial-credit display. No hidden subtask
    /// data rides on it.
    custom_evaluator: bool,
}

const RESULT_SELECT: &str = "
    SELECT st.position, r.verdict, r.time_ms, r.memory_kb, r.output_score, r.time_factor,
           r.memory_ok, r.score, r.diff_summary,
           (st.comparison = 'custom_evaluator') AS custom_evaluator
    FROM subtask_results r
    JOIN subtasks st ON st.id = r.subtask_id
";
// NOTE (Phase 17): the join above deliberately does NOT filter
// `st.is_current` — a result row's position comes from the subtask it was
// judged against, which may be a superseded (is_current = FALSE) row. Old
// submissions must keep showing their original positions.

// ---------------------------------------------------------------- helpers

/// Load a statement by slug for the submission paths. Phase 18: the
/// published check stays a 404 (drafts/unpublished statements keep their
/// existence hidden), but a CLOSED statement — which keeps
/// `status = 'published'` — must be told apart so the submit path can answer
/// a clear 409 ("statement is closed") instead of accepting the upload.
async fn load_published_statement(
    state: &AppState,
    slug: &str,
) -> Result<StatementMetaRow, ApiError> {
    let row =
        sqlx::query_as::<_, StatementMetaRow>(&format!("{STATEMENT_REF_SELECT} WHERE s.slug = $1"))
            .bind(slug)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?
            .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    if row.status != StatementStatus::Published {
        return Err(ApiError::NotFound("statement not found".to_string()));
    }

    Ok(row)
}

fn statement_ref(row: &StatementMetaRow) -> SubmissionStatementRef {
    SubmissionStatementRef {
        slug: row.slug.clone(),
        title: row.title.clone(),
        category: row.category,
        curation_status: row.curation_status,
        status: row.status,
        language: row.language,
        io_mode: row.io_mode,
        author_handle: row.author_handle.clone(),
        closed_at: row.closed_at,
        closed_reason: row.closed_reason.clone(),
    }
}

async fn load_example_preview(
    state: &AppState,
    statement_id: Uuid,
    statement_io_mode: IoMode,
) -> Result<PublicExampleSubtask, ApiError> {
    let row = sqlx::query_as::<_, ExampleSubtaskRow>(
        "SELECT io_mode, input_text, input_files, expected_output, expected_files,
                time_target_ms, time_limit_ms, memory_limit_mb, comparison, tolerance
         FROM subtasks WHERE statement_id = $1 AND is_example = true AND is_current = TRUE",
    )
    .bind(statement_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::Internal("statement is missing its example subtask".to_string()))?;

    // The example's own io_mode override wins over the statement's (same rule
    // as the public statement detail).
    Ok(PublicExampleSubtask {
        io_mode: row.io_mode.unwrap_or(statement_io_mode),
        input_text: row.input_text,
        input_files: row.input_files.map(|j| j.0),
        expected_output: row.expected_output,
        expected_files: row.expected_files.map(|j| j.0),
        time_target_ms: row.time_target_ms,
        time_limit_ms: row.time_limit_ms,
        memory_limit_mb: row.memory_limit_mb,
        comparison: row.comparison,
        tolerance: row.tolerance,
    })
}

/// Default rate limit when the config row is missing (mirrors the seeded
/// value in migrations/0003). Logged, never silent.
const DEFAULT_SUBMISSION_RATE_LIMIT: i64 = 15;

/// Read the configured per-user-hour submission limit (docs/PLAN.md §1
/// decision 11). The row is seeded at migration time; a missing row falls
/// back to the documented default.
async fn rate_limit_value(state: &AppState) -> Result<i64, ApiError> {
    let row = sqlx::query_as::<_, (i32,)>(
        "SELECT value FROM rate_limit_configs WHERE key = 'submission_per_user_hour'",
    )
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    match row {
        Some((value,)) => Ok(value as i64),
        None => {
            tracing::warn!(
                "missing rate_limit_configs row; falling back to default {DEFAULT_SUBMISSION_RATE_LIMIT}"
            );
            Ok(DEFAULT_SUBMISSION_RATE_LIMIT)
        }
    }
}

/// Reject the caller with 429 when the hourly budget is exhausted. Checked
/// before any expensive work — and before the submission row is created.
async fn enforce_rate_limit(state: &AppState, user_id: Uuid) -> Result<i64, ApiError> {
    let limit = rate_limit_value(state).await?;
    let used = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM submissions WHERE user_id = $1 AND created_at >= now() - interval '1 hour'",
    )
    .bind(user_id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if used >= limit {
        return Err(ApiError::TooManyRequests(format!(
            "rate limit exceeded — {used} of {limit} submissions per hour used; try again later"
        )));
    }
    Ok(limit)
}

/// Phase 30: validate the OPTIONAL practice-session tag (the multipart's
/// `practice_session_id` form field — the "solve in this session" flow) and
/// return the session id to tag the submission with (`None` = untagged).
///
/// The validation rules (documented in handlers/practice.rs):
///   * a malformed id → 400;
///   * a session that does not exist OR does not belong to the caller →
///     404 (existence hidden — the repo-wide convention for owner-only
///     resources; a 400 would confirm the id space);
///   * a session that is not ACTIVE (already ended/abandoned) → 409 (the
///     lifecycle state rejects the tag — the same shape as the
///     closed-statement 409 above);
///   * a session that does not include the submitted statement → 400 (the
///     request references an invalid combination).
///
/// RACE NOTE (documented + accepted): the check is point-in-time — a
/// session ended between validation and the INSERT stays tagged on the
/// submission, but the stored summary snapshot (computed at `end`) misses
/// it. The submission remains tagged and visible on the submission
/// surfaces; the window is milliseconds and the outcome is harmless.
async fn validate_session_tag(
    state: &AppState,
    caller_id: Uuid,
    statement_id: Uuid,
    raw: &str,
) -> Result<Option<Uuid>, ApiError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let session_id = Uuid::parse_str(raw).map_err(|_| {
        ApiError::BadRequest("`practice_session_id` is not a valid UUID".to_string())
    })?;

    // The session must exist AND belong to the caller — a stranger's (or a
    // missing) session id is the same 404 (existence hidden).
    let row: Option<(PracticeSessionStatus,)> =
        sqlx::query_as("SELECT status FROM practice_sessions WHERE id = $1 AND user_id = $2")
            .bind(session_id)
            .bind(caller_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    let Some((status,)) = row else {
        return Err(ApiError::NotFound("practice session not found".to_string()));
    };

    // Only an ACTIVE session accepts tags (the summary is computed at
    // `end` — a terminal session's record is frozen).
    if status != PracticeSessionStatus::Active {
        return Err(ApiError::Conflict(
            "the practice session is not active — it can no longer be tagged".to_string(),
        ));
    }

    // The session must include the statement being submitted (its FIXED
    // problem set — written once at start, migration 0017).
    let included: Option<(Uuid,)> = sqlx::query_as(
        "SELECT statement_id FROM practice_session_items \
         WHERE session_id = $1 AND statement_id = $2",
    )
    .bind(session_id)
    .bind(statement_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if included.is_none() {
        return Err(ApiError::BadRequest(
            "the practice session does not include this statement".to_string(),
        ));
    }

    Ok(Some(session_id))
}

/// Phase 31: validate the OPTIONAL contest tag (the multipart's
/// `contest_id` form field — the "submit to this contest" flow) and return
/// the contest id to tag the submission with (`None` = untagged). The
/// Phase 30 [`validate_session_tag`] template, adapted to the contest
/// lifecycle (migration 0018; the rules are documented in
/// handlers/contests.rs):
///   * a malformed id → 400;
///   * a contest that does not exist → 404; a PRIVATE contest the caller
///     cannot see (not the creator, not an admin) → the SAME 404 (the
///     documented split: missing and invisible-to-caller are
///     indistinguishable — a 400/403 would confirm the id space);
///   * a contest that is not PUBLISHED (draft / finished / cancelled) →
///     409 (the lifecycle state rejects the tag — the same shape as the
///     not-active session 409 above);
///   * a contest whose window does not contain now (starts_at > now or
///     ends_at < now) → 409 (the window IS the contest's participation
///     state — same 409 shape);
///   * a contest that does not include the submitted statement → 400 (the
///     request references an invalid combination).
///
/// RACE NOTE (documented + accepted — the Phase 30 stance): the check is
/// point-in-time — a contest finished/cancelled between validation and the
/// INSERT stays tagged on the submission. Harmless: Phase 32's standings
/// aggregate only in-window SCORED submissions, so a late tag never
/// pollutes a board; the submission remains tagged and visible.
///
/// A submission may carry BOTH tags (session AND contest) — the columns
/// are independent and the consumers are independent (the session summary
/// reads the session tag; Phase 32's standings read the contest tag).
async fn validate_contest_tag(
    state: &AppState,
    caller: &AuthUser,
    statement_id: Uuid,
    raw: &str,
) -> Result<Option<Uuid>, ApiError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let contest_id = Uuid::parse_str(raw)
        .map_err(|_| ApiError::BadRequest("`contest_id` is not a valid UUID".to_string()))?;

    // The contest must exist AND be visible to the caller — a missing (or
    // private-to-the-caller) contest id is the same 404 (existence hidden;
    // the documented split — the Phase 30 owner-404 shape, adapted: a
    // contest is not owner-only, it is visibility-gated).
    #[derive(sqlx::FromRow)]
    struct ContestTagRow {
        status: ContestStatus,
        visibility: ContestVisibility,
        creator_id: Uuid,
        starts_at: DateTime<Utc>,
        ends_at: DateTime<Utc>,
    }
    let row: Option<ContestTagRow> = sqlx::query_as(
        "SELECT status, visibility, creator_id, starts_at, ends_at \
         FROM contests WHERE id = $1",
    )
    .bind(contest_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let Some(tag_row) = row else {
        return Err(ApiError::NotFound("contest not found".to_string()));
    };
    let ContestTagRow {
        status,
        visibility,
        creator_id,
        starts_at,
        ends_at,
    } = tag_row;
    let is_admin = matches!(caller.0.role, Role::Admin);
    if visibility == ContestVisibility::Private && creator_id != caller.id() && !is_admin {
        return Err(ApiError::NotFound("contest not found".to_string()));
    }

    // Only a PUBLISHED contest accepts tags (draft: not live yet;
    // finished/cancelled: terminal — the record is frozen).
    if status != ContestStatus::Published {
        return Err(ApiError::Conflict(
            "the contest is not published — it can no longer be tagged".to_string(),
        ));
    }

    // The window must contain now (starts_at <= now <= ends_at) — the
    // contest's participation state (the lifecycle analog of the session's
    // active check).
    let now = Utc::now();
    if now < starts_at || now > ends_at {
        return Err(ApiError::Conflict(
            "the contest window is not open — submissions are only tagged inside the window"
                .to_string(),
        ));
    }

    // The contest must include the statement being submitted (its problem
    // set — locked at publish; migration 0018).
    let included: Option<(Uuid,)> = sqlx::query_as(
        "SELECT statement_id FROM contest_problems \
         WHERE contest_id = $1 AND statement_id = $2",
    )
    .bind(contest_id)
    .bind(statement_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if included.is_none() {
        return Err(ApiError::BadRequest(
            "the contest does not include this statement".to_string(),
        ));
    }

    Ok(Some(contest_id))
}

// ---------------------------------------------------------------- handlers

/// POST /api/statements/{slug}/submissions — multipart upload.
///
/// The body carries a single form field `file` (the source file) plus the
/// OPTIONAL text fields `practice_session_id` (Phase 30 — the "solve in
/// this session" flow; see [`validate_session_tag`]) and `contest_id`
/// (Phase 31 — the "submit to this contest" flow; see
/// [`validate_contest_tag`]). The source is stored locally and the
/// submission is queued for judging; the API never compiles or runs it.
/// Untagged submissions are unaffected (the tags ride the nullable
/// `submissions.practice_session_id` / `submissions.contest_id` columns —
/// migrations 0017/0018; sessions AND contests tag SUBMISSIONS, never
/// `scores` — the all-time best/latest cache is untouched; a submission
/// may carry BOTH tags: the columns and their consumers are independent).
pub async fn submit_submission(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<SubmissionCreated>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let statement = load_published_statement(&state, &slug).await?;

    // Phase 18: a closed statement accepts no new submissions — a clear 409
    // (not the 404 used for drafts: a closed statement was published, so
    // its existence is not hidden, and the author deserves to know WHY the
    // upload was refused). Checked before any upload parsing.
    if statement.closed_at.is_some() {
        return Err(ApiError::Conflict(
            "statement is closed — it no longer accepts new submissions".to_string(),
        ));
    }

    // ---- parse + validate the multipart body ----
    let mut filename: Option<String> = None;
    let mut bytes: Option<Vec<u8>> = None;
    // Phase 30: the OPTIONAL practice-session tag (the "solve in this
    // session" flow passes the session id as a text form field).
    let mut practice_session_field: Option<String> = None;
    // Phase 31: the OPTIONAL contest tag (the "submit to this contest"
    // flow passes the contest id as a text form field).
    let mut contest_field: Option<String> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::BadRequest(format!("could not parse multipart body: {e}")))?
    {
        match field.name() {
            Some("file") => {
                filename = field.file_name().map(|n| n.to_string());
                bytes = Some(
                    field
                        .bytes()
                        .await
                        .map_err(|e| ApiError::BadRequest(format!("could not read upload: {e}")))?
                        .to_vec(),
                );
            }
            Some("practice_session_id") => {
                practice_session_field =
                    Some(field.text().await.map_err(|e| {
                        ApiError::BadRequest(format!("could not read upload: {e}"))
                    })?);
            }
            Some("contest_id") => {
                contest_field =
                    Some(field.text().await.map_err(|e| {
                        ApiError::BadRequest(format!("could not read upload: {e}"))
                    })?);
            }
            _ => continue,
        }
    }

    let Some(filename) = filename else {
        return Err(ApiError::BadRequest(
            "missing required form field `file`".to_string(),
        ));
    };
    let Some(bytes) = bytes else {
        return Err(ApiError::BadRequest(
            "missing required form field `file`".to_string(),
        ));
    };
    if bytes.is_empty() {
        return Err(ApiError::BadRequest("uploaded file is empty".to_string()));
    }
    if bytes.len() as i64 > state.config.max_upload_bytes {
        return Err(ApiError::PayloadTooLarge(format!(
            "uploaded file is too large — limit is {} bytes",
            state.config.max_upload_bytes
        )));
    }

    // The source must match the statement language so judging stages it under
    // the right filename.
    let ext = extension_of(&filename);
    let expected = storage::extension_for(statement.language);
    if ext != expected {
        return Err(ApiError::BadRequest(format!(
            "file extension .{ext} does not match the statement language (.{expected})"
        )));
    }

    // ---- Phase 30/31: validate the OPTIONAL tags (before the rate limit —
    // an invalid tag never consumes budget, the Phase 10 anti-lockout
    // ordering). Both tags are independent: a submission may carry BOTH a
    // practice session and a contest (documented decision). ----
    let practice_session_id = match &practice_session_field {
        Some(raw) => validate_session_tag(&state, caller.id(), statement.id, raw).await?,
        None => None,
    };
    let contest_id = match &contest_field {
        Some(raw) => validate_contest_tag(&state, &caller, statement.id, raw).await?,
        None => None,
    };

    // ---- rate limit (before any expensive work or row creation) ----
    enforce_rate_limit(&state, caller.id()).await?;

    // ---- persist the submission ----
    let id = Uuid::new_v4();
    let key = storage::storage_key(id, statement.language);
    let created_at: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO submissions (id, statement_id, user_id, language, source_file, status, \
                                  practice_session_id, contest_id)
         VALUES ($1, $2, $3, $4, $5, 'queued', $6, $7)
         RETURNING created_at",
    )
    .bind(id)
    .bind(statement.id)
    .bind(caller.id())
    .bind(statement.language)
    .bind(&key)
    .bind(practice_session_id)
    .bind(contest_id)
    .fetch_one(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if let Err(e) = state.storage.write_key(&key, &bytes).await {
        // Never leave a submission row pointing at a file that does not exist.
        let _ = sqlx::query("DELETE FROM submissions WHERE id = $1")
            .bind(id)
            .execute(&state.pool)
            .await;
        return Err(ApiError::Internal(format!(
            "could not store source file: {e}"
        )));
    }

    // ---- enqueue ----
    if let Err(e) =
        queue::enqueue_submission(&state.config.redis_url, &state.config.redis_queue, id).await
    {
        // The submission cannot be judged; make that visible instead of
        // leaving it stuck in 'queued' forever.
        let reason = "judging queue unavailable — please retry".to_string();
        let _ = sqlx::query(
            "UPDATE submissions SET status = 'failed', failure_reason = $1 WHERE id = $2",
        )
        .bind(&reason)
        .bind(id)
        .execute(&state.pool)
        .await;
        return Err(e);
    }

    Ok((
        StatusCode::CREATED,
        Json(SubmissionCreated {
            id,
            statement_slug: statement.slug.clone(),
            status: SubmissionStatus::Queued,
            created_at,
        }),
    ))
}

/// GET /api/submissions — the caller's own submissions (newest first).
/// Optional `statement_slug` filter for the "your submissions" view on the
/// statement page.
pub async fn list_submissions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Json<Page<SubmissionSummary>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let pagination = Pagination::new(query.page, query.per_page)?;

    // Optional statement filter: the `$5` placeholder exists only when the
    // filter is present, and exactly one extra bind is added to match.
    let has_filter = query.statement_slug.is_some();
    let items_sql = format!(
        "SELECT s.id, st.slug AS statement_slug, st.title AS statement_title, st.category,
                s.language, s.status, s.created_at, s.updated_at,
                (SELECT j.aggregate_score FROM judge_runs j
                 WHERE j.submission_id = s.id
                 ORDER BY j.created_at DESC LIMIT 1) AS aggregate_pct
         FROM submissions s
         JOIN statements st ON st.id = s.statement_id
         WHERE s.user_id = $1{filter}
         ORDER BY s.created_at DESC, s.id DESC
         LIMIT $2 OFFSET $3",
        filter = if has_filter { " AND st.slug = $4" } else { "" },
    );
    let mut items_query = sqlx::query_as::<_, SubmissionSummaryRow>(&items_sql);
    items_query = items_query
        .bind(caller.id())
        .bind(pagination.limit())
        .bind(pagination.offset());
    if let Some(slug) = &query.statement_slug {
        items_query = items_query.bind(slug);
    }
    let items = items_query
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    let total_sql = format!(
        "SELECT COUNT(*) FROM submissions s
         JOIN statements st ON st.id = s.statement_id
         WHERE s.user_id = $1{filter}",
        filter = if has_filter { " AND st.slug = $2" } else { "" },
    );
    let mut total_query = sqlx::query_scalar::<_, i64>(&total_sql);
    total_query = total_query.bind(caller.id());
    if let Some(slug) = &query.statement_slug {
        total_query = total_query.bind(slug);
    }
    let total = total_query
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    Ok(Json(Page {
        items: items.iter().map(summary_dto).collect(),
        page: pagination.page,
        per_page: pagination.per_page,
        total,
    }))
}

/// GET /api/submissions/{id} — the owner's submission detail (results page).
/// Non-owners get 404 (existence is not leaked).
pub async fn get_submission_detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<SubmissionDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    let row = sqlx::query_as::<_, SubmissionRow>(
        "SELECT id, statement_id, language, status, failure_reason,
                created_at, updated_at
         FROM submissions WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(caller.id())
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("submission not found".to_string()))?;

    let statement =
        sqlx::query_as::<_, StatementMetaRow>(&format!("{STATEMENT_REF_SELECT} WHERE s.id = $1"))
            .bind(row.statement_id)
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;

    // Example preview — public statement content, shown in the results chrome.
    let example = load_example_preview(&state, row.statement_id, statement.io_mode).await?;

    // Per-subtask results (graded hidden subtasks only — the worker never
    // writes results for the example).
    let results = sqlx::query_as::<_, SubtaskResultRow>(&format!(
        "{RESULT_SELECT} WHERE r.judge_run_id IN (
            SELECT id FROM judge_runs WHERE submission_id = $1 ORDER BY created_at DESC LIMIT 1
        ) ORDER BY st.position ASC"
    ))
    .bind(id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let (aggregate, duration) = sqlx::query_as::<_, (Option<f64>, Option<i64>)>(
        "SELECT aggregate_score, duration_ms FROM judge_runs
         WHERE submission_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .unwrap_or((None, None));

    Ok(Json(SubmissionDetail {
        id: row.id,
        status: row.status,
        failure_reason: row.failure_reason,
        language: row.language,
        created_at: row.created_at,
        updated_at: row.updated_at,
        duration_ms: duration,
        aggregate_pct: aggregate,
        example,
        statement: statement_ref(&statement),
        results: results.into_iter().map(SubtaskResultDto::from).collect(),
    }))
}

/// GET /api/submissions/{id}/source — the owner's submitted source code
/// (Phase 22, the results page's "Your submitted code" card).
///
/// Owner-only: a stranger or a non-existent submission gets the same 404
/// (the existence-hiding convention every submission endpoint follows).
/// The source is read through the storage abstraction (`read_key`, the
/// submission's stored key); a MISSING file — storage loss — answers a
/// clear 404 ("no longer available"), never a 500. Any other storage
/// failure (invalid key, IO permission problem) is a server-side fault.
pub async fn get_submission_source(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<SubmissionSource>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    let row = sqlx::query_as::<_, (Language, String)>(
        "SELECT language, source_file FROM submissions WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(caller.id())
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("submission not found".to_string()))?;

    let (language, key) = row;
    let bytes = state.storage.read_key(&key).await.map_err(|e| {
        match &e {
            // The file is gone (storage loss) — the submission exists but
            // its source cannot be served: a clear 404, not a 500.
            prepass_storage::StorageError::Io { source, .. }
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                ApiError::NotFound("the stored source file is no longer available".to_string())
            }
            // Anything else (invalid key, permissions, …) is a server-side
            // fault — logged, never leaked.
            other => ApiError::internal(other),
        }
    })?;

    // Sources are text uploads (the extension map enforces the language);
    // lossy conversion keeps a mangled file readable instead of 500ing.
    Ok(Json(SubmissionSource {
        language,
        content: String::from_utf8_lossy(&bytes).into_owned(),
    }))
}

/// GET /api/statements/{slug}/reference-solution — the reference solutions for
/// a published statement. PUBLIC, but only ever returned when the user asks
/// explicitly — the frontend shows it behind a spoiler-warning prompt and
/// never renders it by default.
///
/// Phase 18: closed statements are excluded — the takedown removes the
/// statement from the public surface (the owner still has the solutions in
/// their author view).
pub async fn get_reference_solution(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<ReferenceSolutionResponse>, ApiError> {
    let row = sqlx::query_as::<_, (Value,)>(
        "SELECT reference_solutions FROM statements WHERE slug = $1 AND status = 'published' AND closed_at IS NULL",
    )
    .bind(&slug)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    let solutions: Vec<ReferenceSolution> =
        serde_json::from_value(row.0).map_err(ApiError::internal)?;
    Ok(Json(ReferenceSolutionResponse {
        reference_solutions: solutions,
    }))
}

// ---------------------------------------------------------------- internal

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub statement_slug: Option<String>,
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct SubmissionSummaryRow {
    id: Uuid,
    statement_slug: String,
    statement_title: String,
    category: StatementCategory,
    language: Language,
    status: SubmissionStatus,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    aggregate_pct: Option<f64>,
}

fn summary_dto(row: &SubmissionSummaryRow) -> SubmissionSummary {
    SubmissionSummary {
        id: row.id,
        statement_slug: row.statement_slug.clone(),
        statement_title: row.statement_title.clone(),
        category: row.category,
        language: row.language,
        status: row.status,
        aggregate_pct: row.aggregate_pct,
        created_at: row.created_at,
        updated_at: row.updated_at,
    }
}

fn extension_of(filename: &str) -> String {
    let name = filename.trim();
    let Some(dot) = name.rfind('.') else {
        return String::new();
    };
    name[dot + 1..].to_ascii_lowercase()
}

impl From<SubtaskResultRow> for SubtaskResultDto {
    fn from(row: SubtaskResultRow) -> Self {
        SubtaskResultDto {
            position: row.position,
            verdict: row.verdict,
            time_ms: row.time_ms,
            memory_kb: row.memory_kb,
            output_score: row.output_score,
            time_factor: row.time_factor,
            memory_ok: row.memory_ok,
            score: row.score,
            diff_summary: row.diff_summary,
            custom_evaluator: row.custom_evaluator,
        }
    }
}
