//! Timed practice sessions (Phase 30 — roadmap 5: competitive programming
//! features).
//!
//! A practice session is a self-paced timed run over a FIXED set of picked
//! problems: pick problems (browse/collection) → start → solve (submissions
//! tagged `practice_session_id`) → end (the summary is computed + stored) or
//! abandon. Endpoints:
//!
//!   * `POST /api/practice/sessions` — auth; body: `time_budget_minutes`
//!     (MINUTES — the documented unit — bounded 5..=480, 400 outside) +
//!     `statement_slugs` (1..=20 — the documented cap; 400 empty/over-cap/
//!     duplicate). ONE ACTIVE SESSION PER USER (the documented rule — the
//!     partial unique index in migration 0017 is the race backstop): a new
//!     start while one is active answers **409** ("end or abandon your
//!     current session first" — the auto-abandon alternative was considered
//!     and rejected: silently killing a running session destroys its
//!     in-flight state). The statements must be published + open — a
//!     missing/invisible slug answers **404** (the repo-wide convention for
//!     invisible statements — the same rule the collection items use). The
//!     pick order IS the problem order (positions 0..n-1, FIXED at start —
//!     there are no add/remove item endpoints; the session's problem set is
//!     the record of what was picked).
//!   * `GET /api/practice/sessions/current` — auth; the caller's active
//!     session (at most one — the partial unique index) with its items +
//!     the statements' public DTOs + the live elapsed time + the budget.
//!     **200 + `null`** when the caller has none (the documented shape —
//!     not a 404: "no active session" is a normal state the UI polls).
//!   * `GET /api/practice/sessions/{id}` — auth; OWNER-ONLY (a stranger or
//!     a missing session gets the same **404** — existence hidden, the
//!     repo-wide convention for owner-only resources like submissions).
//!     The session + items + the stored summary (when summarized).
//!   * `POST /api/practice/sessions/{id}/end` — owner; active → summary.
//!     Computes the summary (see below), stores it on the row, sets
//!     `ended_at` + `status = 'summary'`. A non-active session answers
//!     **409** (the terminal states are immutable).
//!   * `POST /api/practice/sessions/{id}/abandon` — owner; active →
//!     abandoned. Sets `ended_at` + `status = 'abandoned'`; NO summary
//!     (the documented decision: an abandoned session's record IS the
//!     abandonment — no snapshot is computed). Non-active → **409**.
//!   * `GET /api/practice/sessions` — auth; the caller's session history
//!     (paginated, `?page=`/`?per_page=` — the standard envelope), NEWEST
//!     FIRST (created_at DESC — the repo's list convention). Active
//!     sessions ride the history too (flagged by status).
//!
//! The SESSION SUMMARY (computed on `end`, stored as a snapshot — the
//! documented store-on-end decision: the summary is the session's record;
//! a stable snapshot cannot drift. Submissions are immutable after
//! judging, so the only thing the snapshot can miss is a submission still
//! IN FLIGHT at end time — accepted + documented: it stays tagged and
//! visible on the submission surfaces, it just does not retro-appear in
//! the stored summary):
//!
//!   * AGGREGATION SOURCE (the Phase 29 handoff): a SEPARATE aggregation
//!     over `judge_runs` — NOT a read of `scores` (the all-time best/
//!     latest cache is never session-scoped; sessions TAG SUBMISSIONS, not
//!     scores). Per problem: the session-tagged submissions for that
//!     statement; each submission's score is its LATEST judge run's
//!     aggregate (the results page's rule — `ORDER BY created_at DESC
//!     LIMIT 1`); the problem's BEST is the highest such aggregate (ties
//!     keep the EARLIEST submission — the leaderboard's "earliest wins"
//!     philosophy, deterministic). Submissions without a scored run
//!     (queued/failed) count as ATTEMPTS but never raise a best.
//!   * TOTALS (documented): `total_score` = the sum of the per-problem
//!     bests (a problem without a best contributes 0 — an honest record);
//!     `average_score` = total over ALL session problems (the fixed
//!     problem set is the denominator); `problems_scored` = the problems
//!     with a best; `attempts` = the total tagged submissions;
//!     `elapsed_seconds` = started_at → ended_at.
//!
//! Session items are NOT visibility-filtered after start (the documented
//! divergence from the collections rule): a session is the owner's PRIVATE
//! surface — no public resurrection risk — and the problems are FIXED at
//! start, so a statement that leaves the public surface mid-session stays
//! in the session's record (the UI's "solve in this session" affordance
//! simply stops offering it once the statement is closed — the submit
//! endpoint's own closed-statement 409 stands).
//!
//! Hidden-subtask rule: items surface the PUBLIC [`StatementSummary`]
//! shape only; the summary snapshot carries scores/titles/attempts only —
//! all owner-visible private data. No hidden inputs/expected outputs ride
//! any practice DTO (the phase-30 tests pin the key sets).
//!
//! Not rate-limited this phase (documented): session creation is
//! owner-gated, capped at 20 problems, and ONE active per user — the
//! Phase 10 limiter is available if abuse shows.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use sqlx::types::Json as SqlxJson;
use std::collections::HashSet;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::handlers::statements::{summary_dto, SummaryRow, SUMMARY_COLUMNS};
use crate::models::{
    CreatePracticeSessionRequest, PracticeSessionDetail, PracticeSessionHistoryItem,
    PracticeSessionItem, PracticeSessionStatus, PracticeSessionSummary,
    PracticeSessionSummaryProblem,
};
use crate::pagination::{Page, Pagination};
use crate::state::AppState;

// ---------------------------------------------------------------- bounds

/// The time budget's bounds (MINUTES — the documented unit): a 5-minute
/// flash round up to an 8-hour marathon. Mirrored by the migration's CHECK
/// (the API's 400 is the normal path; the CHECK is the backstop).
pub const MIN_TIME_BUDGET_MINUTES: i32 = 5;
pub const MAX_TIME_BUDGET_MINUTES: i32 = 480;

/// The per-session problem cap (documented): 20 problems is already a
/// long practice run; the cap keeps the start payload + the summary sane.
pub const MAX_SESSION_ITEMS: usize = 20;

// ---------------------------------------------------------------- row types

#[derive(sqlx::FromRow)]
struct SessionRow {
    id: Uuid,
    status: PracticeSessionStatus,
    time_budget_minutes: i32,
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    summary: Option<SqlxJson<PracticeSessionSummary>>,
}

#[derive(sqlx::FromRow)]
struct SessionItemRow {
    statement_id: Uuid,
    position: i32,
    #[sqlx(flatten)]
    summary: SummaryRow,
}

/// The per-problem summary aggregation row (the `end` computation — see
/// the module docs for the aggregation source + the tie rules).
#[derive(sqlx::FromRow)]
struct SummaryProblemRow {
    statement_id: Uuid,
    statement_slug: String,
    statement_title: String,
    position: i32,
    attempts: i64,
    best_score: Option<f64>,
    best_submission_id: Option<Uuid>,
}

#[derive(sqlx::FromRow)]
struct HistoryRow {
    id: Uuid,
    status: PracticeSessionStatus,
    time_budget_minutes: i32,
    started_at: DateTime<Utc>,
    ended_at: Option<DateTime<Utc>>,
    item_count: i64,
    summary: Option<SqlxJson<PracticeSessionSummary>>,
}

// ---------------------------------------------------------------- queries

const SESSION_COLUMNS: &str = "
    SELECT s.id, s.status, s.time_budget_minutes, s.started_at, s.ended_at, s.summary
    FROM practice_sessions s
";

/// The items SELECT — the PUBLIC summary columns (shared with browse via
/// `SUMMARY_COLUMNS`) + the item position/statement_id. NO visibility
/// filter (the documented divergence: a session's problems are FIXED at
/// start; the session is the owner's private surface). Deterministic
/// order (position, id).
fn session_items_select() -> String {
    format!(
        "{SUMMARY_COLUMNS}, psi.statement_id AS statement_id, psi.position AS position
    FROM practice_session_items psi
    JOIN statements s ON s.id = psi.statement_id
    JOIN users u ON u.id = s.author_id
    WHERE psi.session_id = $1
    ORDER BY psi.position ASC, psi.id ASC"
    )
}

/// The summary aggregation (the `end` computation). Per session problem:
/// the attempts (every session-tagged submission) + the BEST scored
/// aggregate. A submission's score is its LATEST judge run's aggregate
/// (the results page's rule; `jr.id DESC` breaks a created_at tie — the
/// higher id is the later insert); the best is the highest across the
/// session's submissions, ties keeping the EARLIEST submission
/// (`submitted_at ASC`, then `submission_id ASC` — fully deterministic
/// even on equal timestamps; `best_score` is tie-independent either way).
/// The CTE scores every tagged submission of the session ONCE; the
/// LATERALs pick per problem.
const SUMMARY_PROBLEMS_SELECT: &str = "
    WITH session_submissions AS (
        SELECT sub.id AS submission_id,
               sub.statement_id,
               sub.created_at AS submitted_at,
               (SELECT jr.aggregate_score FROM judge_runs jr
                 WHERE jr.submission_id = sub.id
                 ORDER BY jr.created_at DESC, jr.id DESC LIMIT 1) AS score
        FROM submissions sub
        WHERE sub.practice_session_id = $1
    )
    SELECT psi.statement_id,
           s.slug AS statement_slug,
           s.title AS statement_title,
           psi.position,
           COALESCE(cnt.attempts, 0)::bigint AS attempts,
           best.best_score,
           best.best_submission_id
    FROM practice_session_items psi
    JOIN statements s ON s.id = psi.statement_id
    LEFT JOIN LATERAL (
        SELECT COUNT(*)::bigint AS attempts
        FROM session_submissions ss
        WHERE ss.statement_id = psi.statement_id
    ) cnt ON TRUE
    LEFT JOIN LATERAL (
        SELECT ranked.submission_id AS best_submission_id,
               ranked.score AS best_score
        FROM (
            SELECT ss.submission_id, ss.score,
                   ROW_NUMBER() OVER (
                       ORDER BY ss.score DESC NULLS LAST,
                                ss.submitted_at ASC,
                                ss.submission_id ASC
                   ) AS rn
            FROM session_submissions ss
            WHERE ss.statement_id = psi.statement_id
        ) ranked
        WHERE ranked.rn = 1 AND ranked.score IS NOT NULL
    ) best ON TRUE
    WHERE psi.session_id = $1
    ORDER BY psi.position ASC, psi.id ASC
";

// ---------------------------------------------------------------- helpers

/// Load a session by id (no owner filter — the callers check ownership
/// with the loaded row; 404 when missing — the uniform load shape).
async fn load_session(state: &AppState, id: Uuid) -> Result<SessionRow, ApiError> {
    sqlx::query_as::<_, SessionRow>(&format!("{SESSION_COLUMNS} WHERE s.id = $1"))
        .bind(id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::NotFound("practice session not found".to_string()))
}

/// Load a session the CALLER owns (404 when missing OR not theirs — the
/// owner gate: existence hidden, the repo-wide convention for owner-only
/// resources like submissions; a 403 would leak that the session exists).
async fn load_own_session(
    state: &AppState,
    caller: &AuthUser,
    id: Uuid,
) -> Result<SessionRow, ApiError> {
    sqlx::query_as::<_, SessionRow>(&format!(
        "{SESSION_COLUMNS} WHERE s.id = $1 AND s.user_id = $2"
    ))
    .bind(id)
    .bind(caller.id())
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("practice session not found".to_string()))
}

async fn load_session_items(
    state: &AppState,
    session_id: Uuid,
) -> Result<Vec<PracticeSessionItem>, ApiError> {
    let rows = sqlx::query_as::<_, SessionItemRow>(&session_items_select())
        .bind(session_id)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;
    Ok(rows
        .into_iter()
        .map(|row| PracticeSessionItem {
            statement_id: row.statement_id,
            position: row.position,
            statement: summary_dto(&row.summary),
        })
        .collect())
}

fn detail_dto(row: &SessionRow, items: Vec<PracticeSessionItem>) -> PracticeSessionDetail {
    let now = Utc::now();
    // Elapsed: active → live (now − started_at); terminal → frozen
    // (ended_at − started_at). Clamped at 0 (clock skew backstop).
    let elapsed_seconds = match row.ended_at {
        Some(ended) => (ended - row.started_at).num_seconds().max(0),
        None => (now - row.started_at).num_seconds().max(0),
    };
    PracticeSessionDetail {
        id: row.id,
        status: row.status,
        time_budget_minutes: row.time_budget_minutes,
        started_at: row.started_at,
        ended_at: row.ended_at,
        elapsed_seconds,
        items,
        summary: row.summary.as_ref().map(|s| s.0.clone()),
    }
}

/// Compute + assemble the stored summary for a session being ended.
/// `ended_at` is the frozen elapsed anchor.
async fn build_summary(
    state: &AppState,
    session_id: Uuid,
    started_at: DateTime<Utc>,
    ended_at: DateTime<Utc>,
) -> Result<PracticeSessionSummary, ApiError> {
    let rows = sqlx::query_as::<_, SummaryProblemRow>(SUMMARY_PROBLEMS_SELECT)
        .bind(session_id)
        .fetch_all(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    let problems: Vec<PracticeSessionSummaryProblem> = rows
        .into_iter()
        .map(|row| PracticeSessionSummaryProblem {
            statement_id: row.statement_id,
            statement_slug: row.statement_slug,
            statement_title: row.statement_title,
            position: row.position,
            attempts: row.attempts,
            best_score: row.best_score,
            best_submission_id: row.best_submission_id,
        })
        .collect();

    // Totals (documented): a problem without a best contributes 0 to the
    // total; the average divides by ALL session problems (the fixed set).
    let total_score: f64 = problems.iter().map(|p| p.best_score.unwrap_or(0.0)).sum();
    let problem_count = problems.len() as f64;
    let average_score = if problem_count > 0.0 {
        total_score / problem_count
    } else {
        0.0
    };
    let problems_scored = problems.iter().filter(|p| p.best_score.is_some()).count() as i64;
    let attempts: i64 = problems.iter().map(|p| p.attempts).sum();

    Ok(PracticeSessionSummary {
        elapsed_seconds: (ended_at - started_at).num_seconds().max(0),
        problems,
        total_score,
        average_score,
        problems_scored,
        attempts,
    })
}

/// The 409 for a lifecycle transition on a non-active session (the shared
/// message for end/abandon — the terminal states are immutable).
fn not_active_error() -> ApiError {
    ApiError::Conflict(
        "this practice session is not active — it has already ended or been abandoned".to_string(),
    )
}

// ---------------------------------------------------------------- handlers

/// POST /api/practice/sessions — start a session (auth). The body carries
/// the time budget (minutes, 5..=480) + the picked statement slugs
/// (1..=20, published + open, no duplicates). ONE active session per user
/// (409 while one exists — the documented rule). The items are written
/// ONCE here (positions = the pick order) and never change.
pub async fn create_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<CreatePracticeSessionRequest>,
) -> Result<(StatusCode, Json<PracticeSessionDetail>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    // ---- budget bounds (documented: minutes, 5..=480) ----
    if !(MIN_TIME_BUDGET_MINUTES..=MAX_TIME_BUDGET_MINUTES).contains(&payload.time_budget_minutes) {
        return Err(ApiError::BadRequest(format!(
            "time_budget_minutes must be between {MIN_TIME_BUDGET_MINUTES} and {MAX_TIME_BUDGET_MINUTES}"
        )));
    }

    // ---- the picked problems: 1..=20, no duplicates ----
    let slugs = &payload.statement_slugs;
    if slugs.is_empty() {
        return Err(ApiError::BadRequest(
            "pick at least one problem for the session".to_string(),
        ));
    }
    if slugs.len() > MAX_SESSION_ITEMS {
        return Err(ApiError::BadRequest(format!(
            "a session can hold at most {MAX_SESSION_ITEMS} problems"
        )));
    }
    let mut seen: HashSet<&str> = HashSet::new();
    for slug in slugs.iter().map(|s| s.as_str()) {
        if !seen.insert(slug) {
            return Err(ApiError::BadRequest(format!(
                "duplicate problem in the pick: {slug}"
            )));
        }
    }

    // ---- ONE active session per user (the documented 409 rule; the
    // partial unique index is the race backstop below) ----
    let existing: Option<(Uuid,)> =
        sqlx::query_as("SELECT id FROM practice_sessions WHERE user_id = $1 AND status = 'active'")
            .bind(caller.id())
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    if existing.is_some() {
        return Err(ApiError::Conflict(
            "you already have an active practice session — end or abandon it first".to_string(),
        ));
    }

    // ---- resolve the slugs: every statement must be published + open
    // (404 — the repo-wide convention for invisible statements; the same
    // rule the collection items use). The pick order is preserved (the
    // session's problem order = the pick order). ----
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, slug FROM statements \
         WHERE slug = ANY($1) AND status = 'published' AND closed_at IS NULL",
    )
    .bind(slugs)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    let resolved: std::collections::HashMap<String, Uuid> =
        rows.into_iter().map(|(id, slug)| (slug, id)).collect();
    for slug in slugs {
        if !resolved.contains_key(slug) {
            return Err(ApiError::NotFound(format!(
                "statement not found: {slug} — a session only holds published, open statements"
            )));
        }
    }
    let ordered: Vec<(String, Uuid)> = slugs
        .iter()
        .map(|slug| (slug.clone(), resolved[slug]))
        .collect();

    // ---- write the session + its FIXED items in one transaction ----
    let session_id = Uuid::new_v4();
    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let insert = sqlx::query(
        "INSERT INTO practice_sessions (id, user_id, time_budget_minutes) \
         VALUES ($1, $2, $3)",
    )
    .bind(session_id)
    .bind(caller.id())
    .bind(payload.time_budget_minutes);
    let insert_result = insert.execute(&mut *tx).await;
    // The partial unique index's race backstop → the same 409.
    if let Err(e) = insert_result {
        if let sqlx::Error::Database(db) = &e {
            if db.code().as_deref() == Some("23505") {
                return Err(ApiError::Conflict(
                    "you already have an active practice session — end or abandon it first"
                        .to_string(),
                ));
            }
        }
        return Err(ApiError::internal(e));
    }
    for (position, (slug, statement_id)) in ordered.iter().enumerate() {
        sqlx::query(
            "INSERT INTO practice_session_items (session_id, statement_id, position) \
             VALUES ($1, $2, $3)",
        )
        .bind(session_id)
        .bind(statement_id)
        .bind(position as i32)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            // The (session_id, statement_id) unique violation is unreachable
            // (the duplicate check above), but map it anyway rather than 500.
            if let sqlx::Error::Database(db) = &e {
                if db.code().as_deref() == Some("23505") {
                    return ApiError::BadRequest(format!("duplicate problem in the pick: {slug}"));
                }
            }
            ApiError::internal(e)
        })?;
    }
    tx.commit().await.map_err(ApiError::internal)?;

    let row = load_session(&state, session_id).await?;
    let items = load_session_items(&state, session_id).await?;
    Ok((StatusCode::CREATED, Json(detail_dto(&row, items))))
}

/// GET /api/practice/sessions/current — the caller's ACTIVE session (at
/// most one — the partial unique index), with its items + the live elapsed
/// time + the budget. `200 + null` when the caller has none (the
/// documented shape — the UI polls this; a 404 would make "no session" an
/// error state).
pub async fn get_current_session(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Option<PracticeSessionDetail>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    let row = sqlx::query_as::<_, SessionRow>(&format!(
        "{SESSION_COLUMNS} WHERE s.user_id = $1 AND s.status = 'active'"
    ))
    .bind(caller.id())
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let Some(row) = row else {
        return Ok(Json(None));
    };
    let items = load_session_items(&state, row.id).await?;
    Ok(Json(Some(detail_dto(&row, items))))
}

/// GET /api/practice/sessions/{id} — the session detail (OWNER-ONLY; a
/// stranger or a missing session gets the same 404 — existence hidden).
/// Carries the items + the stored summary (when summarized).
pub async fn get_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<PracticeSessionDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_own_session(&state, &caller, id).await?;
    let items = load_session_items(&state, row.id).await?;
    Ok(Json(detail_dto(&row, items)))
}

/// POST /api/practice/sessions/{id}/end — end the session (owner; active →
/// summary). Computes the summary (the documented aggregation over
/// `judge_runs` — session-tagged submissions, each submission's LATEST run,
/// the highest aggregate per problem), STORES it on the row (the
/// store-on-end snapshot), sets `ended_at` + `status = 'summary'`. The
/// status guard on the UPDATE makes the transition race-safe (a concurrent
/// end/abandon → the loser re-reads and answers 409).
pub async fn end_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<PracticeSessionDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_own_session(&state, &caller, id).await?;

    if row.status != PracticeSessionStatus::Active {
        return Err(not_active_error());
    }

    let ended_at = Utc::now();
    let summary = build_summary(&state, row.id, row.started_at, ended_at).await?;

    let updated = sqlx::query(
        "UPDATE practice_sessions \
         SET status = 'summary', ended_at = $2, summary = $3 \
         WHERE id = $1 AND status = 'active'",
    )
    .bind(row.id)
    .bind(ended_at)
    .bind(SqlxJson(&summary))
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if updated.rows_affected() == 0 {
        // A concurrent end/abandon won the race — the terminal state stands.
        return Err(not_active_error());
    }

    let row = load_session(&state, row.id).await?;
    let items = load_session_items(&state, row.id).await?;
    Ok(Json(detail_dto(&row, items)))
}

/// POST /api/practice/sessions/{id}/abandon — abandon the session (owner;
/// active → abandoned). Sets `ended_at` + `status = 'abandoned'`; NO
/// summary is computed (the documented decision: the abandonment IS the
/// record). The status guard makes the transition race-safe (a concurrent
/// end/abandon → the loser answers 409).
pub async fn abandon_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<PracticeSessionDetail>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_own_session(&state, &caller, id).await?;

    if row.status != PracticeSessionStatus::Active {
        return Err(not_active_error());
    }

    let updated = sqlx::query(
        "UPDATE practice_sessions \
         SET status = 'abandoned', ended_at = now() \
         WHERE id = $1 AND status = 'active'",
    )
    .bind(row.id)
    .execute(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    if updated.rows_affected() == 0 {
        return Err(not_active_error());
    }

    let row = load_session(&state, row.id).await?;
    let items = load_session_items(&state, row.id).await?;
    Ok(Json(detail_dto(&row, items)))
}

/// GET /api/practice/sessions — the caller's session history (paginated,
/// NEWEST FIRST — created_at DESC; active sessions ride too, flagged by
/// status). Each row carries the stored summary (when summarized) so the
/// history renders totals without N detail fetches.
pub async fn list_sessions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Json<Page<PracticeSessionHistoryItem>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let pagination = Pagination::new(query.page, query.per_page)?;

    // NOTE: a standalone SELECT (not [`SESSION_COLUMNS`] — that one carries
    // the FROM clause; the item_count expression must ride the column list).
    let rows = sqlx::query_as::<_, HistoryRow>(
        "SELECT s.id, s.status, s.time_budget_minutes, s.started_at, s.ended_at, s.summary,
                (SELECT COUNT(*)::bigint FROM practice_session_items psi
                   WHERE psi.session_id = s.id) AS item_count
         FROM practice_sessions s
         WHERE s.user_id = $1
         ORDER BY s.created_at DESC, s.id DESC
         LIMIT $2 OFFSET $3",
    )
    .bind(caller.id())
    .bind(pagination.limit())
    .bind(pagination.offset())
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let total =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM practice_sessions WHERE user_id = $1")
            .bind(caller.id())
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;

    Ok(Json(Page {
        items: rows
            .into_iter()
            .map(|row| PracticeSessionHistoryItem {
                id: row.id,
                status: row.status,
                time_budget_minutes: row.time_budget_minutes,
                started_at: row.started_at,
                ended_at: row.ended_at,
                item_count: row.item_count,
                summary: row.summary.map(|s| s.0),
            })
            .collect(),
        page: pagination.page,
        per_page: pagination.per_page,
        total,
    }))
}

// ---------------------------------------------------------------- query types

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListQuery {
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
}
