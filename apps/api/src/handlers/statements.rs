//! Statement handlers: browse (public) + authoring (owner-only).
//!
//! Public responses are built explicitly from the public DTOs — hidden
//! subtasks, evaluator sources and reference solutions are never included.
//! Author views include everything and are owner-only; the slug that
//! identifies a statement is never guessable enough to be safe anyway, and
//! a non-owner receives the same 404 as a missing statement.

use axum::{
    extract::{Path, Query, State},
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
    AuthorStatement, ComparisonType, CreateStatementRequest, CurationStatus, FileEntry, IoMode,
    Language, PublicExampleSubtask, ReferenceSolution, StatementCategory, StatementDetail,
    StatementStatus, StatementSummary, SubtaskAuthor,
};
use crate::pagination::{Page, Pagination};
use crate::rate_limit;
use crate::state::AppState;
use crate::validation;

// ---------------------------------------------------------------- row types

#[derive(sqlx::FromRow)]
struct StatementRow {
    id: Uuid,
    slug: String,
    title: String,
    statement_md: String,
    language: Language,
    io_mode: IoMode,
    category: StatementCategory,
    curation_status: CurationStatus,
    status: StatementStatus,
    author_id: Uuid,
    /// Decoded as a plain Value; converted to Vec<ReferenceSolution> once.
    reference_solutions: Value,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    author_handle: String,
}

#[derive(sqlx::FromRow)]
struct SummaryRow {
    slug: String,
    title: String,
    language: Language,
    io_mode: IoMode,
    category: StatementCategory,
    curation_status: CurationStatus,
    status: StatementStatus,
    author_handle: String,
    created_at: DateTime<Utc>,
    hidden_subtask_count: i64,
}

#[derive(sqlx::FromRow)]
struct SubtaskRow {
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
    evaluator_args: Option<Value>,
}

// ---------------------------------------------------------------- queries

const SUMMARY_SELECT: &str = "
    SELECT s.slug, s.title, s.language, s.io_mode, s.category, s.curation_status, s.status,
           u.handle AS author_handle, s.created_at,
           (SELECT COUNT(*)::bigint FROM subtasks st WHERE st.statement_id = s.id AND st.hidden AND st.is_current) AS hidden_subtask_count
    FROM statements s
    JOIN users u ON u.id = s.author_id
";

const DETAIL_SELECT: &str = "
    SELECT s.id, s.slug, s.title, s.statement_md, s.language, s.io_mode, s.category,
           s.curation_status, s.status, s.author_id, s.reference_solutions,
           s.created_at, s.updated_at, u.handle AS author_handle
    FROM statements s
    JOIN users u ON u.id = s.author_id
";

// Phase 17: every subtask read filters `is_current = TRUE` — superseded rows
// (from earlier edits) survive in the table for judge history, but are never
// exposed. The exception is the results path (`submissions.rs`), which joins
// subtasks to read the POSITION recorded with an old result; that join must
// NOT filter, or superseded results would lose their positions.
const SUBTASK_SELECT: &str = "
    SELECT position, weight, is_example, hidden, io_mode, input_text, input_files,
           expected_output, expected_files, time_target_ms, time_limit_ms, memory_limit_mb,
           comparison, tolerance, evaluator_source, evaluator_args
    FROM subtasks
    WHERE is_current = TRUE
";

// ---------------------------------------------------------------- helpers

/// Reject the caller unless they are the owner of the statement.
async fn load_own_statement(
    state: &AppState,
    caller: &AuthUser,
    slug: &str,
) -> Result<StatementRow, ApiError> {
    sqlx::query_as::<_, StatementRow>(&format!(
        "{DETAIL_SELECT} WHERE s.slug = $1 AND s.author_id = $2"
    ))
    .bind(slug)
    .bind(caller.id())
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))
}

async fn load_subtasks(state: &AppState, statement_id: Uuid) -> Result<Vec<SubtaskRow>, ApiError> {
    sqlx::query_as::<_, SubtaskRow>(&format!(
        "{SUBTASK_SELECT} AND statement_id = $1 ORDER BY position ASC"
    ))
    .bind(statement_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)
}

fn reference_solutions_of(row: &StatementRow) -> Result<Vec<ReferenceSolution>, ApiError> {
    serde_json::from_value::<Vec<ReferenceSolution>>(row.reference_solutions.clone())
        .map_err(ApiError::internal)
}

fn summary_dto(row: &SummaryRow) -> StatementSummary {
    StatementSummary {
        slug: row.slug.clone(),
        title: row.title.clone(),
        language: row.language,
        io_mode: row.io_mode,
        category: row.category,
        curation_status: row.curation_status,
        status: row.status,
        author_handle: row.author_handle.clone(),
        created_at: row.created_at,
        hidden_subtask_count: row.hidden_subtask_count,
    }
}

fn author_dto(row: &StatementRow, subtasks: Vec<SubtaskRow>) -> Result<AuthorStatement, ApiError> {
    let subtasks: Vec<SubtaskAuthor> = subtasks
        .into_iter()
        .map(|s| SubtaskAuthor {
            position: s.position,
            weight: s.weight,
            is_example: s.is_example,
            hidden: s.hidden,
            io_mode: s.io_mode,
            input_text: s.input_text,
            input_files: s.input_files.map(|j| j.0),
            expected_output: s.expected_output,
            expected_files: s.expected_files.map(|j| j.0),
            time_target_ms: s.time_target_ms,
            time_limit_ms: s.time_limit_ms,
            memory_limit_mb: s.memory_limit_mb,
            comparison: s.comparison,
            tolerance: s.tolerance,
            evaluator_source: s.evaluator_source,
            evaluator_args: s.evaluator_args,
        })
        .collect();
    Ok(AuthorStatement {
        id: row.id,
        slug: row.slug.clone(),
        title: row.title.clone(),
        statement_md: row.statement_md.clone(),
        language: row.language,
        io_mode: row.io_mode,
        category: row.category,
        curation_status: row.curation_status,
        status: row.status,
        author_id: row.author_id,
        author_handle: row.author_handle.clone(),
        reference_solutions: reference_solutions_of(row)?,
        created_at: row.created_at,
        updated_at: row.updated_at,
        subtasks,
    })
}

async fn author_view(state: &AppState, row: &StatementRow) -> Result<AuthorStatement, ApiError> {
    let subtasks = load_subtasks(state, row.id).await?;
    author_dto(row, subtasks)
}

/// Resolve the (explicit or auto-generated) slug for a new statement.
async fn resolve_slug(
    state: &AppState,
    validated: &validation::ValidatedStatement,
) -> Result<String, ApiError> {
    match &validated.slug {
        Some(slug) => {
            let taken: Option<(String,)> =
                sqlx::query_as("SELECT slug FROM statements WHERE slug = $1")
                    .bind(slug)
                    .fetch_optional(&state.pool)
                    .await
                    .map_err(ApiError::internal)?;
            if taken.is_some() {
                return Err(ApiError::Conflict("slug already in use".to_string()));
            }
            Ok(slug.clone())
        }
        None => {
            let base = validation::generate_slug(&validated.title);
            let mut candidate = base.clone();
            let mut n = 2;
            loop {
                let taken: Option<(String,)> =
                    sqlx::query_as("SELECT slug FROM statements WHERE slug = $1")
                        .bind(&candidate)
                        .fetch_optional(&state.pool)
                        .await
                        .map_err(ApiError::internal)?;
                if taken.is_none() {
                    return Ok(candidate);
                }
                candidate = format!("{base}-{n}");
                n += 1;
                if n > 500 {
                    // Pathological case; the explicit-slug path makes this
                    // rare in practice.
                    return Err(ApiError::Internal("slug generation exhausted".to_string()));
                }
            }
        }
    }
}

fn hidden_of(is_example: bool) -> bool {
    !is_example
}

// ---------------------------------------------------------------- handlers

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub category: Option<StatementCategory>,
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
}

/// GET /api/statements — public browse list of published statements.
pub async fn list_statements(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> Result<Json<Page<StatementSummary>>, ApiError> {
    let pagination = Pagination::new(query.page, query.per_page)?;

    let items = sqlx::query_as::<_, SummaryRow>(&format!(
        "{SUMMARY_SELECT} WHERE s.status = 'published' AND ($1::statement_category IS NULL OR s.category = $1) ORDER BY s.created_at DESC, s.id DESC LIMIT $2 OFFSET $3"
    ))
    .bind(query.category)
    .bind(pagination.limit())
    .bind(pagination.offset())
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let total = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM statements s WHERE s.status = 'published' AND ($1::statement_category IS NULL OR s.category = $1)",
    )
    .bind(query.category)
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

/// GET /api/statements/{slug} — public detail, published only.
///
/// Built explicitly from the public DTO: hidden subtasks, evaluator sources
/// and reference solutions never leave the server on this path.
pub async fn get_statement(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<StatementDetail>, ApiError> {
    let row = sqlx::query_as::<_, StatementRow>(&format!(
        "{DETAIL_SELECT} WHERE s.slug = $1 AND s.status = 'published'"
    ))
    .bind(&slug)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    let example_row = sqlx::query_as::<_, SubtaskRow>(&format!(
        "{SUBTASK_SELECT} AND statement_id = $1 AND is_example = true"
    ))
    .bind(row.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::Internal("statement is missing its example subtask".to_string()))?;

    let eff_io_mode = example_row.io_mode.unwrap_or(row.io_mode);

    let example = PublicExampleSubtask {
        io_mode: eff_io_mode,
        input_text: example_row.input_text,
        input_files: example_row.input_files.map(|j| j.0),
        expected_output: example_row.expected_output,
        expected_files: example_row.expected_files.map(|j| j.0),
        time_target_ms: example_row.time_target_ms,
        time_limit_ms: example_row.time_limit_ms,
        memory_limit_mb: example_row.memory_limit_mb,
        comparison: example_row.comparison,
        tolerance: example_row.tolerance,
    };

    Ok(Json(StatementDetail {
        slug: row.slug,
        title: row.title,
        statement_md: row.statement_md,
        language: row.language,
        io_mode: row.io_mode,
        category: row.category,
        curation_status: row.curation_status,
        status: row.status,
        author_handle: row.author_handle,
        created_at: row.created_at,
        updated_at: row.updated_at,
        example,
    }))
}

/// POST /api/statements — author a statement (any authenticated user).
/// Creates a draft; the author publishes it explicitly.
pub async fn create_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<CreateStatementRequest>,
) -> Result<(StatusCode, Json<AuthorStatement>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    let validated = validation::validate_statement(&payload, state.config.harness_memory_max_mb)?;
    let slug = resolve_slug(&state, &validated).await?;

    // Per-user hourly creation budget (Phase 10), read from
    // `rate_limit_configs` — checked after validation (invalid payloads cost
    // the caller nothing) and before any row is created.
    rate_limit::enforce(&state, caller.id(), rate_limit::KEY_STATEMENT_CREATE).await?;

    let reference_solutions =
        serde_json::to_value(&validated.reference_solutions).map_err(ApiError::internal)?;

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;
    let id = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, category, curation_status, status, author_id, reference_solutions)
         VALUES ($1, $2, $3, $4, $5, 'user_uploaded', 'none', 'draft', $6, $7)
         RETURNING id",
    )
    .bind(&slug)
    .bind(&validated.title)
    .bind(&validated.statement_md)
    .bind(validated.language)
    .bind(validated.io_mode)
    .bind(caller.id())
    .bind(reference_solutions)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        // Race with a concurrent create on the same slug: fail as a conflict,
        // not a 500.
        if let sqlx::Error::Database(db) = &e {
            if db.code().as_deref() == Some("23505") {
                return ApiError::Conflict("slug already in use".to_string());
            }
        }
        ApiError::internal(e)
    })?;

    for sub in &validated.subtasks {
        insert_subtask(&mut tx, id, sub).await?;
    }

    tx.commit().await.map_err(ApiError::internal)?;

    let row = load_own_statement(&state, &caller, &slug).await?;
    let view = author_view(&state, &row).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn insert_subtask(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    statement_id: Uuid,
    sub: &validation::NormalizedSubtask,
) -> Result<(), ApiError> {
    // `is_current = TRUE` explicit (the column default is also TRUE): every
    // row this path writes is part of the statement's current set — create or
    // post-edit insert. Superseded rows are only ever produced by the
    // `is_current = FALSE` mark in update_my_statement.
    sqlx::query(
        "INSERT INTO subtasks (statement_id, position, weight, is_example, hidden, io_mode, input_text, input_files, expected_output, expected_files, time_target_ms, time_limit_ms, memory_limit_mb, comparison, tolerance, evaluator_source, evaluator_args, is_current)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, TRUE)",
    )
    .bind(statement_id)
    .bind(sub.position)
    .bind(sub.weight)
    .bind(sub.is_example)
    .bind(hidden_of(sub.is_example))
    .bind(sub.io_mode)
    .bind(&sub.input_text)
    .bind(sub.input_files.as_ref().map(|f| serde_json::to_value(f).expect("file entries serialize")))
    .bind(&sub.expected_output)
    .bind(sub.expected_files.as_ref().map(|f| serde_json::to_value(f).expect("file entries serialize")))
    .bind(sub.time_target_ms)
    .bind(sub.time_limit_ms)
    .bind(sub.memory_limit_mb)
    .bind(sub.comparison)
    .bind(sub.tolerance)
    .bind(&sub.evaluator_source)
    .bind(sub.evaluator_args.clone())
    .execute(&mut **tx)
    .await
    .map_err(ApiError::internal)?;
    Ok(())
}

/// Load a full author view of any statement by id — used by the curation
/// endpoints to serve the reviewer (curator/admin) and the owner. Returns
/// None when the statement does not exist.
pub(crate) async fn author_view_by_id(
    state: &AppState,
    statement_id: Uuid,
) -> Result<Option<AuthorStatement>, ApiError> {
    let row = sqlx::query_as::<_, StatementRow>(&format!("{DETAIL_SELECT} WHERE s.id = $1"))
        .bind(statement_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    match row {
        Some(row) => author_view(state, &row).await.map(Some),
        None => Ok(None),
    }
}

/// GET /api/author/statements — the caller's own statements (any status).
pub async fn list_my_statements(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Json<Page<StatementSummary>>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let pagination = Pagination::new(query.page, query.per_page)?;

    let items = sqlx::query_as::<_, SummaryRow>(&format!(
        "{SUMMARY_SELECT} WHERE s.author_id = $1 ORDER BY s.created_at DESC, s.id DESC LIMIT $2 OFFSET $3"
    ))
    .bind(caller.id())
    .bind(pagination.limit())
    .bind(pagination.offset())
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let total =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM statements s WHERE s.author_id = $1")
            .bind(caller.id())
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

/// GET /api/author/statements/{slug} — the author's full view of a statement.
/// Hidden subtasks, evaluator sources and reference solutions included.
/// Non-owners get 404 (existence is not leaked).
pub async fn get_my_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<AuthorStatement>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_own_statement(&state, &caller, &slug).await?;
    author_view(&state, &row).await.map(Json)
}

/// PUT /api/author/statements/{slug} — full update (owner only).
///
/// The slug is immutable: passing a different slug is a 400.
///
/// Phase 17 edit policy:
///   * **Supersede, never delete.** The current subtask rows are marked
///     `is_current = FALSE` and a fresh set is inserted (`is_current = TRUE`,
///     positions restarting at 0). Superseded rows survive, so
///     `subtask_results`/`judge_runs` rows referencing them keep their FKs —
///     old submissions' results stay intact WITH their positions (the old
///     `DELETE FROM subtasks` cascaded the judge history away).
///   * **Pending curation locks the statement**: editing while
///     `curation_status = 'pending'` is a 409 (the curator is reviewing the
///     version that was submitted; an edit underneath would void the review).
///   * **Demote on edit**: a `curated` + `approved` statement that gets edited
///     loses its curation attestation — it is demoted to `user_uploaded` +
///     `none` in the same transaction (badge/tab/disclaimer derive from these
///     fields and follow automatically). Any other state is kept as-is; a
///     draft (never curated+approved — curation happens on published
///     statements) is untouched curation-wise.
pub async fn update_my_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Json(payload): Json<CreateStatementRequest>,
) -> Result<Json<AuthorStatement>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_own_statement(&state, &caller, &slug).await?;

    if let Some(new_slug) = payload.slug.as_deref() {
        let new_slug = new_slug.trim().to_ascii_lowercase();
        if new_slug != row.slug {
            return Err(ApiError::BadRequest(
                "slug is immutable after creation".to_string(),
            ));
        }
    }

    // Pending curation → the statement is locked until the decision lands.
    if row.curation_status == CurationStatus::Pending {
        return Err(ApiError::Conflict(
            "curation in progress — wait for the decision or reject to edit".to_string(),
        ));
    }

    let validated = validation::validate_statement(&payload, state.config.harness_memory_max_mb)?;

    let reference_solutions =
        serde_json::to_value(&validated.reference_solutions).map_err(ApiError::internal)?;

    // Editing a curated + approved statement invalidates the curator's
    // attestation → demote to user_uploaded/none in the same transaction.
    let demote = row.category == StatementCategory::Curated
        && row.curation_status == CurationStatus::Approved;

    let mut tx = state.pool.begin().await.map_err(ApiError::internal)?;

    if demote {
        sqlx::query(
            "UPDATE statements SET title = $2, statement_md = $3, language = $4, io_mode = $5, reference_solutions = $6, category = 'user_uploaded', curation_status = 'none' WHERE id = $1",
        )
        .bind(row.id)
        .bind(&validated.title)
        .bind(&validated.statement_md)
        .bind(validated.language)
        .bind(validated.io_mode)
        .bind(reference_solutions)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    } else {
        sqlx::query(
            "UPDATE statements SET title = $2, statement_md = $3, language = $4, io_mode = $5, reference_solutions = $6 WHERE id = $1",
        )
        .bind(row.id)
        .bind(&validated.title)
        .bind(&validated.statement_md)
        .bind(validated.language)
        .bind(validated.io_mode)
        .bind(reference_solutions)
        .execute(&mut *tx)
        .await
        .map_err(ApiError::internal)?;
    }

    // Supersede the current set — the rows stay (history), they just stop
    // being current. Must happen BEFORE the inserts: the partial unique
    // index only covers `is_current` rows, so the new set may reuse the
    // positions of the superseded one.
    //
    // LOCKSTEP: this supersede/insert sequence is mirrored verbatim by
    // apps/worker/tests/edit_preservation.rs (the real-judging
    // edit-preservation test simulates it in SQL). Any change to the shape
    // here MUST be mirrored there.
    sqlx::query(
        "UPDATE subtasks SET is_current = FALSE WHERE statement_id = $1 AND is_current = TRUE",
    )
    .bind(row.id)
    .execute(&mut *tx)
    .await
    .map_err(ApiError::internal)?;

    // The new current set — positions restart at 0 in the validated order
    // (`is_current` defaults to TRUE).
    for sub in &validated.subtasks {
        insert_subtask(&mut tx, row.id, sub).await?;
    }

    tx.commit().await.map_err(ApiError::internal)?;

    let row = load_own_statement(&state, &caller, &slug).await?;
    author_view(&state, &row).await.map(Json)
}

/// POST /api/author/statements/{slug}/publish — draft → published (owner only).
pub async fn publish_my_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<AuthorStatement>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_own_statement(&state, &caller, &slug).await?;

    match row.status {
        StatementStatus::Published => {
            return Err(ApiError::Conflict(
                "statement is already published".to_string(),
            ));
        }
        StatementStatus::Closed => {
            return Err(ApiError::Conflict(
                "closed statements cannot be published".to_string(),
            ));
        }
        StatementStatus::Draft => {
            sqlx::query("UPDATE statements SET status = 'published' WHERE id = $1")
                .bind(row.id)
                .execute(&state.pool)
                .await
                .map_err(ApiError::internal)?;
        }
    }

    let row = load_own_statement(&state, &caller, &slug).await?;
    author_view(&state, &row).await.map(Json)
}

/// DELETE /api/author/statements/{slug} — owner only.
///
/// Phase 17 delete rule: the statement must be a **draft** AND have **zero
/// submissions** — anything else is a 409 with the reason. Deleting a
/// statement cascades its submissions/judge history away, so a statement that
/// was ever submitted to keeps its record. Pending curation locks the delete
/// too (same reasoning as the edit lock — the reviewer is looking at this
/// statement right now).
pub async fn delete_my_statement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let row = load_own_statement(&state, &caller, &slug).await?;

    if row.status != StatementStatus::Draft {
        return Err(ApiError::Conflict(
            "only draft statements can be deleted".to_string(),
        ));
    }

    if row.curation_status == CurationStatus::Pending {
        return Err(ApiError::Conflict(
            "curation in progress — wait for the decision or reject to delete".to_string(),
        ));
    }

    let submission_count =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM submissions WHERE statement_id = $1")
            .bind(row.id)
            .fetch_one(&state.pool)
            .await
            .map_err(ApiError::internal)?;
    if submission_count > 0 {
        return Err(ApiError::Conflict(
            "statements with submissions cannot be deleted".to_string(),
        ));
    }

    sqlx::query("DELETE FROM statements WHERE id = $1")
        .bind(row.id)
        .execute(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    Ok(StatusCode::NO_CONTENT)
}
