//! Postgres access for the worker. Loads submissions/statements/subtasks,
//! persists judge runs, subtask results and the cached aggregate score.

use chrono::{DateTime, Utc};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::models::{
    ComparisonType, CurationDecision, CurationRequestRecord, FileEntry, IoMode, Language,
    ReferenceSolution, StatementRecord, SubmissionRecord, SubmissionStatus, SubtaskRecord,
    SubtaskVerdict,
};

// Row types ---------------------------------------------------------------

#[derive(sqlx::FromRow)]
struct StatementRow {
    id: Uuid,
    slug: String,
    language: Language,
    io_mode: IoMode,
}

#[derive(sqlx::FromRow)]
struct SubtaskRow {
    id: Uuid,
    statement_id: Uuid,
    position: i32,
    weight: f64,
    is_example: bool,
    hidden: bool,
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
    evaluator_source: Option<String>,
    evaluator_args: Option<serde_json::Value>,
}

#[derive(sqlx::FromRow)]
struct SubmissionRow {
    id: Uuid,
    statement_id: Uuid,
    user_id: Uuid,
    language: Language,
    source_file: String,
    status: SubmissionStatus,
    created_at: DateTime<Utc>,
}

// Queries -----------------------------------------------------------------

/// Load all CURRENT subtasks for a statement (the example included), ordered
/// by position. The example is not excluded here — callers decide whether it
/// is judged (curation auto-check) or merely a preview (submissions).
///
/// Phase 17: `is_current = TRUE` — superseded rows (an earlier edit marked
/// them `is_current = FALSE`) are invisible. **Judge-time semantics:** the
/// worker loads subtasks when the job RUNS, so a submission queued before an
/// edit is judged against the post-edit (current) subtasks; the old
/// submission's already-persisted results keep their original subtask rows
/// and positions (those rows survive the edit — see migrations/0007).
pub async fn load_subtask_records(
    pool: &sqlx::PgPool,
    statement_id: Uuid,
) -> Result<Vec<SubtaskRecord>, sqlx::Error> {
    let subtask_rows = sqlx::query_as::<_, SubtaskRow>(
        "SELECT id, statement_id, position, weight, is_example, hidden, io_mode, \
                input_text, input_files, expected_output, expected_files, \
                time_target_ms, time_limit_ms, memory_limit_mb, comparison, tolerance, \
                evaluator_source, evaluator_args \
         FROM subtasks WHERE statement_id = $1 AND is_current = TRUE ORDER BY position ASC",
    )
    .bind(statement_id)
    .fetch_all(pool)
    .await?;

    Ok(subtask_rows
        .into_iter()
        .map(|r| SubtaskRecord {
            id: r.id,
            statement_id: r.statement_id,
            position: r.position,
            weight: r.weight,
            is_example: r.is_example,
            hidden: r.hidden,
            io_mode: r.io_mode,
            input_text: r.input_text,
            input_files: r.input_files.map(|j| j.0),
            expected_output: r.expected_output,
            expected_files: r.expected_files.map(|j| j.0),
            time_target_ms: r.time_target_ms,
            time_limit_ms: r.time_limit_ms,
            memory_limit_mb: r.memory_limit_mb,
            comparison: r.comparison,
            tolerance: r.tolerance,
            evaluator_source: r.evaluator_source,
            evaluator_args: r.evaluator_args,
        })
        .collect())
}

pub async fn load_submission(
    pool: &sqlx::PgPool,
    submission_id: Uuid,
) -> Result<(SubmissionRecord, StatementRecord, Vec<SubtaskRecord>), sqlx::Error> {
    let submission = sqlx::query_as::<_, SubmissionRow>(
        "SELECT id, statement_id, user_id, language, source_file, status, created_at \
         FROM submissions WHERE id = $1",
    )
    .bind(submission_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| sqlx::Error::RowNotFound)?;

    let statement = sqlx::query_as::<_, StatementRow>(
        "SELECT id, slug, language, io_mode FROM statements WHERE id = $1",
    )
    .bind(submission.statement_id)
    .fetch_one(pool)
    .await?;

    let subtasks = load_subtask_records(pool, submission.statement_id).await?;

    let submission_record = SubmissionRecord {
        id: submission.id,
        statement_id: submission.statement_id,
        user_id: submission.user_id,
        language: submission.language,
        source_file: submission.source_file,
        status: submission.status,
        created_at: submission.created_at,
    };
    let statement_record = StatementRecord {
        id: statement.id,
        slug: statement.slug,
        language: statement.language,
        io_mode: statement.io_mode,
    };

    Ok((submission_record, statement_record, subtasks))
}

// Status -> enum label mapping used by binds (the enum itself is defined in
// models.rs without as_str; keep it here so the string labels stay next to
// the queries that use them).
/// Mark the submission and its judge run at the given status.
pub async fn mark_status(
    pool: &sqlx::PgPool,
    submission_id: Uuid,
    judge_run_id: Option<Uuid>,
    status: SubmissionStatus,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE submissions SET status = $1 WHERE id = $2")
        .bind(status)
        .bind(submission_id)
        .execute(pool)
        .await?;
    if let Some(run_id) = judge_run_id {
        sqlx::query("UPDATE judge_runs SET status = $1 WHERE id = $2")
            .bind(status)
            .bind(run_id)
            .execute(pool)
            .await?;
    }
    Ok(())
}

// Judge runs --------------------------------------------------------------

pub async fn insert_judge_run(
    pool: &sqlx::PgPool,
    submission_id: Uuid,
    status: SubmissionStatus,
) -> Result<Uuid, sqlx::Error> {
    let row: (Uuid,) = sqlx::query_as(
        "INSERT INTO judge_runs (submission_id, status) VALUES ($1, $2) RETURNING id",
    )
    .bind(submission_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

pub async fn finalize_judge_run(
    pool: &sqlx::PgPool,
    run_id: Uuid,
    aggregate_pct: f64,
    duration_ms: i64,
    status: SubmissionStatus,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE judge_runs SET status = $1, aggregate_score = $2, duration_ms = $3 WHERE id = $4",
    )
    .bind(status)
    .bind(aggregate_pct)
    .bind(duration_ms)
    .bind(run_id)
    .execute(pool)
    .await?;
    Ok(())
}

// Subtask results ----------------------------------------------------------

pub struct SubtaskResultRow {
    pub judge_run_id: Uuid,
    pub subtask_id: Uuid,
    pub verdict: SubtaskVerdict,
    pub time_ms: Option<i32>,
    pub memory_kb: Option<i64>,
    pub output_score: f64,
    pub time_factor: f64,
    pub memory_ok: bool,
    /// 0..100 — the per-subtask score (weighted by the aggregate caller).
    pub score: f64,
    pub diff_summary: Option<String>,
}

pub async fn insert_subtask_result(
    pool: &sqlx::PgPool,
    row: &SubtaskResultRow,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO subtask_results (judge_run_id, subtask_id, verdict, time_ms, memory_kb, \
             output_score, time_factor, memory_ok, score, diff_summary) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         ON CONFLICT (judge_run_id, subtask_id) DO UPDATE SET \
             verdict = EXCLUDED.verdict, time_ms = EXCLUDED.time_ms, \
             memory_kb = EXCLUDED.memory_kb, output_score = EXCLUDED.output_score, \
             time_factor = EXCLUDED.time_factor, memory_ok = EXCLUDED.memory_ok, \
             score = EXCLUDED.score, diff_summary = EXCLUDED.diff_summary",
    )
    .bind(row.judge_run_id)
    .bind(row.subtask_id)
    .bind(row.verdict)
    .bind(row.time_ms)
    .bind(row.memory_kb)
    .bind(row.output_score)
    .bind(row.time_factor)
    .bind(row.memory_ok)
    .bind(row.score)
    .bind(row.diff_summary.as_deref())
    .execute(pool)
    .await?;
    Ok(())
}

// Cached score --------------------------------------------------------------

/// Upsert the (user, statement) cached score — Phase 29 tracks BEST +
/// LATEST (migration 0016):
///
///   * the INSERT seeds BOTH (a first score is its own best — both
///     timestamps are `now()`);
///   * on conflict, `latest_score`/`latest_achieved_at` ALWAYS update (the
///     most recent aggregate wins);
///   * `best_score` only ever RAISES (`GREATEST` — a lower latest never
///     lowers the best);
///   * `best_achieved_at` moves ONLY when the best is strictly raised —
///     ties keep the EARLIEST achievement (the leaderboard's
///     earliest-achieved tie-break depends on it).
///
/// This is the SOLE writer of the `scores` table (the API never writes
/// scores — it recomputes submission aggregates live from judge_runs), so
/// this one path keeps the best/latest invariant for every board.
pub async fn upsert_score(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    statement_id: Uuid,
    aggregate_pct: f64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO scores (user_id, statement_id, latest_score, best_score, \
             best_achieved_at, latest_achieved_at) \
         VALUES ($1, $2, $3, $3, now(), now()) \
         ON CONFLICT (user_id, statement_id) DO UPDATE SET \
             latest_score = EXCLUDED.latest_score, \
             latest_achieved_at = now(), \
             best_score = GREATEST(scores.best_score, EXCLUDED.latest_score), \
             best_achieved_at = CASE \
                 WHEN EXCLUDED.latest_score > scores.best_score THEN now() \
                 ELSE scores.best_achieved_at \
             END",
    )
    .bind(user_id)
    .bind(statement_id)
    .bind(aggregate_pct)
    .execute(pool)
    .await?;
    Ok(())
}

// Curation checks ----------------------------------------------------------

#[derive(sqlx::FromRow)]
struct CurationRequestRow {
    id: Uuid,
    statement_id: Uuid,
    submitter_id: Uuid,
    decision: CurationDecision,
}

#[derive(sqlx::FromRow)]
struct CheckStatementRow {
    id: Uuid,
    slug: String,
    language: Language,
    io_mode: IoMode,
    reference_solutions: serde_json::Value,
}

pub async fn load_curation_request(
    pool: &sqlx::PgPool,
    request_id: Uuid,
) -> Result<Option<CurationRequestRecord>, sqlx::Error> {
    let row = sqlx::query_as::<_, CurationRequestRow>(
        "SELECT id, statement_id, submitter_id, decision FROM curation_requests WHERE id = $1",
    )
    .bind(request_id)
    .fetch_optional(pool)
    .await?;

    Ok(row.map(|r| CurationRequestRecord {
        id: r.id,
        statement_id: r.statement_id,
        submitter_id: r.submitter_id,
        decision: r.decision,
    }))
}

pub struct CheckStatementRecord {
    pub id: Uuid,
    pub slug: String,
    pub language: Language,
    pub io_mode: IoMode,
    pub reference_solutions: Vec<ReferenceSolution>,
}

/// Load the statement (with its reference solutions) needed for the auto-check.
pub async fn load_check_statement(
    pool: &sqlx::PgPool,
    statement_id: Uuid,
) -> Result<Option<(CheckStatementRecord, Vec<SubtaskRecord>)>, sqlx::Error> {
    let row = sqlx::query_as::<_, CheckStatementRow>(
        "SELECT id, slug, language, io_mode, reference_solutions FROM statements WHERE id = $1",
    )
    .bind(statement_id)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };

    let reference_solutions: Vec<ReferenceSolution> =
        serde_json::from_value(row.reference_solutions).unwrap_or_default();

    let subtasks = load_subtask_records(pool, statement_id).await?;

    let statement = CheckStatementRecord {
        id: row.id,
        slug: row.slug,
        language: row.language,
        io_mode: row.io_mode,
        reference_solutions,
    };

    Ok(Some((statement, subtasks)))
}

/// Record the auto-check outcome on the request (and the statement, when the
/// check fails). On success the request and statement remain pending —
/// waiting on the curator. On failure the request is rejected with the
/// failure detail so the author can fix and resubmit.
pub async fn finalize_curation_check(
    pool: &sqlx::PgPool,
    request_id: Uuid,
    passed: bool,
    detail: &str,
) -> Result<(), sqlx::Error> {
    if passed {
        sqlx::query("UPDATE curation_requests SET reference_solution_passed = true WHERE id = $1")
            .bind(request_id)
            .execute(pool)
            .await?;
        return Ok(());
    }

    sqlx::query(
        "UPDATE curation_requests SET reference_solution_passed = false, decision = 'rejected', note = $2, decided_at = now() WHERE id = $1",
    )
    .bind(request_id)
    .bind(detail)
    .execute(pool)
    .await?;

    // Flip the statement back to rejected only while it is still pending —
    // a curator may already have reviewed in the meantime (impossible in the
    // normal flow, but a stale-guard is cheap).
    sqlx::query(
        "UPDATE statements SET curation_status = 'rejected' \
         WHERE id = (SELECT statement_id FROM curation_requests WHERE id = $1) \
           AND curation_status = 'pending'",
    )
    .bind(request_id)
    .execute(pool)
    .await?;

    Ok(())
}

// Statement validations (Phase 20) -------------------------------------------

/// Finalize a validation row — the check-completed path (passed/failed).
///
/// FINALIZE-OWN-ROW semantics (Phase 20 review): the update targets the
/// job's OWN row (`row_id` from the payload), NOT "the newest running row
/// of the statement" — a requeued/recovered job finalizes the row it was
/// enqueued for, and a stale job can never clobber a newer validation's
/// row. Deliberately NO status guard: a startup recovery requeues the job
/// BEFORE the Phase 8 reaper runs, and the reaper errors the rows it cannot
/// see a job for — the requeued job then OVERWRITES the error with the real
/// results (a worker crash mid-validation no longer loses the run).
/// Last-writer-wins on the documented double-processing overlap window
/// (the Phase 11 judge-run model). `detail`/`per_subtask` are the typed
/// jsonb shapes the API decodes (check.rs `build_validation_detail` /
/// `build_validation_per_subtask`). Returns the rows affected (0 = the row
/// is gone — e.g. a cascade delete; not an error).
pub async fn finalize_statement_validation(
    pool: &sqlx::PgPool,
    row_id: Uuid,
    passed: bool,
    detail: &serde_json::Value,
    per_subtask: &serde_json::Value,
) -> Result<u64, sqlx::Error> {
    let status = if passed { "passed" } else { "failed" };
    let result = sqlx::query(
        "UPDATE statement_validations SET status = $2::statement_validation_status, \
         passed = $3, detail = $4, per_subtask = $5, completed_at = now() \
         WHERE id = $1",
    )
    .bind(row_id)
    .bind(status)
    .bind(passed)
    .bind(detail)
    .bind(per_subtask)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Fail a validation row with a reason — the queue's terminal-failure path
/// (exhausted attempts) and the startup recovery drive it (the Phase 8
/// reaper has its own bulk statement-status update for the
/// queue-unaccounted class). The row reaches a terminal state with a reason
/// (`status = 'error'`, `passed = false`, `detail.reason`) — a lost
/// validation job fails the row, never crashes the worker, never leaves the
/// row stuck in `running`.
///
/// The `status = 'running'` guard does NOT clobber a terminal result: if a
/// duplicate job's failure path races a completed finalize (the documented
/// double-processing overlap window), the completed result stands. Returns
/// the rows affected (0 = the row is already terminal or gone).
pub async fn fail_validation_row(
    pool: &sqlx::PgPool,
    row_id: Uuid,
    reason: &str,
) -> Result<u64, sqlx::Error> {
    let detail = serde_json::json!({ "failures": [], "reason": reason });
    let result = sqlx::query(
        "UPDATE statement_validations SET status = 'error', passed = false, \
         detail = $2, completed_at = now() \
         WHERE id = $1 AND status = 'running'",
    )
    .bind(row_id)
    .bind(&detail)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

// Statement generations (Phase 23) --------------------------------------------

/// The generation-row fields the worker pipeline needs (kind, seed count,
/// stress solution index). The status is read back only for the terminal
/// write — the pipeline never branches on it (finalize-own-row: a requeued
/// job finalizes its OWN row regardless of an intervening reaper 'error').
#[derive(sqlx::FromRow)]
pub struct GenerationRowRecord {
    pub id: Uuid,
    pub statement_id: Uuid,
    pub kind: crate::models::GenerationKind,
    pub seed_count: i32,
    pub stress_solution_index: Option<i32>,
}

pub async fn load_generation_row(
    pool: &sqlx::PgPool,
    row_id: Uuid,
) -> Result<Option<GenerationRowRecord>, sqlx::Error> {
    sqlx::query_as::<_, GenerationRowRecord>(
        "SELECT id, statement_id, kind, seed_count, stress_solution_index \
         FROM statement_generations WHERE id = $1",
    )
    .bind(row_id)
    .fetch_optional(pool)
    .await
}

/// Finalize a generation row — the job-completed path (completed/failed).
///
/// FINALIZE-OWN-ROW semantics (the Phase 20 contract): the update targets
/// the job's OWN row (`row_id` from the payload), no status guard — a
/// requeued/recovered job finalizes the row it was enqueued for, even if the
/// startup reaper errored it first (the real results overwrite the error).
/// `detail`/`result` are the typed jsonb shapes the API decodes
/// (generation.rs `build_result` — the schema contract test pins them).
/// Returns the rows affected (0 = the row is gone — e.g. a cascade delete;
/// not an error).
pub async fn finalize_generation_row(
    pool: &sqlx::PgPool,
    row_id: Uuid,
    status: crate::models::GenerationStatus,
    detail: &serde_json::Value,
    result: &serde_json::Value,
) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE statement_generations SET status = $2::statement_generation_status, \
         detail = $3, result = $4, completed_at = now() \
         WHERE id = $1",
    )
    .bind(row_id)
    .bind(status.as_str())
    .bind(detail)
    .bind(result)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Fail a generation row with a reason — the queue's terminal-failure path
/// (exhausted attempts) and the startup recovery drive it (the Phase 8
/// reaper has its own bulk update for the queue-unaccounted class). The row
/// reaches a terminal state with a reason (`status = 'error'`,
/// `detail.reason`) — a lost generation job fails the row, never crashes
/// the worker, never leaves the row stuck in `running`.
///
/// The `status = 'running'` guard does NOT clobber a terminal result (the
/// documented double-processing overlap window). Returns the rows affected.
pub async fn fail_generation_row(
    pool: &sqlx::PgPool,
    row_id: Uuid,
    reason: &str,
) -> Result<u64, sqlx::Error> {
    let detail = serde_json::json!({ "reason": reason });
    let result = sqlx::query(
        "UPDATE statement_generations SET status = 'error', \
         detail = $2, completed_at = now() \
         WHERE id = $1 AND status = 'running'",
    )
    .bind(row_id)
    .bind(&detail)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// The statement row needed for a generator run (Phase 23): language +
/// I/O mode + reference solutions + the generator fields.
pub struct GenerationStatementRecord {
    pub id: Uuid,
    pub language: crate::models::Language,
    pub io_mode: crate::models::IoMode,
    pub reference_solutions: Vec<ReferenceSolution>,
    pub generator_source: Option<String>,
    pub generator_args: Option<serde_json::Value>,
}

#[derive(sqlx::FromRow)]
struct GenerationStatementRow {
    id: Uuid,
    language: crate::models::Language,
    io_mode: crate::models::IoMode,
    reference_solutions: serde_json::Value,
    generator_source: Option<String>,
    generator_args: Option<serde_json::Value>,
}

pub async fn load_generation_statement(
    pool: &sqlx::PgPool,
    statement_id: Uuid,
) -> Result<Option<GenerationStatementRecord>, sqlx::Error> {
    let row = sqlx::query_as::<_, GenerationStatementRow>(
        "SELECT id, language, io_mode, reference_solutions, generator_source, generator_args \
         FROM statements WHERE id = $1",
    )
    .bind(statement_id)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };

    let reference_solutions: Vec<ReferenceSolution> =
        serde_json::from_value(row.reference_solutions).unwrap_or_default();

    Ok(Some(GenerationStatementRecord {
        id: row.id,
        language: row.language,
        io_mode: row.io_mode,
        reference_solutions,
        generator_source: row.generator_source,
        generator_args: row.generator_args,
    }))
}

/// Resolve a relative source_file storage key into the local path, refusing
/// absolute paths and traversal.
///
/// Phase 16: the key contract lives in `prepass-storage` — the same
/// validation the API applies on write, so a key that was ever stored is
/// guaranteed resolvable here. The worker keeps its historical raw
/// `STORAGE_DIR` join (no cwd normalization — the read error message quotes
/// this path) and reads the file itself with `std::fs` (UTF-8 semantics and
/// error messages unchanged); the driver's `read_key` is the trait-level
/// read for other consumers.
pub fn resolve_source_path(
    storage_dir: &str,
    source_file: &str,
) -> Result<std::path::PathBuf, String> {
    prepass_storage::resolve_key(std::path::Path::new(storage_dir), source_file)
        .map_err(|e| e.to_string())
}
