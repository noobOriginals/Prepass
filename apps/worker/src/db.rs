//! Postgres access for the worker. Loads submissions/statements/subtasks,
//! persists judge runs, subtask results and the cached aggregate score.

use chrono::{DateTime, Utc};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::models::{
    ComparisonType, FileEntry, IoMode, Language, StatementRecord, SubmissionRecord,
    SubmissionStatus, SubtaskRecord, SubtaskVerdict,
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

    let subtask_rows = sqlx::query_as::<_, SubtaskRow>(
        "SELECT id, statement_id, position, weight, is_example, hidden, io_mode, \
                input_text, input_files, expected_output, expected_files, \
                time_target_ms, time_limit_ms, memory_limit_mb, comparison, tolerance, \
                evaluator_source, evaluator_args \
         FROM subtasks WHERE statement_id = $1 ORDER BY position ASC",
    )
    .bind(submission.statement_id)
    .fetch_all(pool)
    .await?;

    let subtasks = subtask_rows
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
        .collect();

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

pub async fn upsert_score(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    statement_id: Uuid,
    aggregate_pct: f64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO scores (user_id, statement_id, aggregate_pct, computed_at) \
         VALUES ($1, $2, $3, now()) \
         ON CONFLICT (user_id, statement_id) DO UPDATE SET \
             aggregate_pct = EXCLUDED.aggregate_pct, computed_at = now()",
    )
    .bind(user_id)
    .bind(statement_id)
    .bind(aggregate_pct)
    .execute(pool)
    .await?;
    Ok(())
}

/// Resolve a relative source_file storage key into the local path, refusing
/// absolute paths and traversal.
pub fn resolve_source_path(
    storage_dir: &str,
    source_file: &str,
) -> Result<std::path::PathBuf, String> {
    if source_file.is_empty() {
        return Err("empty source_file".into());
    }
    let p = std::path::Path::new(source_file);
    if p.is_absolute() {
        return Err(format!(
            "source_file must be a relative path: {source_file}"
        ));
    }
    for component in p.components() {
        if !matches!(
            component,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        ) {
            return Err(format!(
                "source_file must not contain traversal: {source_file}"
            ));
        }
    }
    Ok(std::path::Path::new(storage_dir).join(p))
}
