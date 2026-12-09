//! Test-generator + stress-test endpoints (Phase 23).
//!
//!   * `POST /api/author/statements/{slug}/generate-tests` — owner; body
//!     `{"count": <1..=50, default 5>}`. Requires `generator_source` + >= 1
//!     reference solution + a stdin I/O mode (the generator prints stdin
//!     inputs — files-mode generation is out of scope, documented in
//!     docs/TEST-TOOLING.md). Enqueues a `generate_statement_tests` job on
//!     the SAME Redis queue (the Phase 20 discriminator + both-ids /
//!     finalize-own-row contract) and records a `statement_generations` row
//!     in `running` BEFORE the enqueue (rolled back on enqueue failure →
//!     503, the curation-submit rollback pattern). One running generation
//!     per statement (409; the migration's partial unique index is the race
//!     backstop). Rate-limited — every generation is sandbox work (per seed:
//!     one generator run + one run per reference solution).
//!   * `POST /api/author/statements/{slug}/stress-test` — owner; body
//!     `{"count": <1..=50, default 5>, "solution_index": <0-based, default 0>}`.
//!     Same requirements + the selected reference solution must exist.
//!     Semantics (documented): "does my reference solution reliably solve
//!     the generated cases" — the generation pipeline runs, then the
//!     SELECTED solution is judged (fresh run, exact comparison) against
//!     every generated case's agreed expected output.
//!   * `GET /api/author/statements/{slug}/generations/latest` — owner; the
//!     LATEST generation row of either kind (the polling endpoint the edit
//!     page uses; the POST responses already carry the created row). 404
//!     when no generation has ever run.
//!
//! Authorization: owner-only for all three (existence-hiding — non-owners
//! get the same 404 as a missing statement). Hidden-data rule: the rows
//! carry GENERATED inputs/expected outputs + reference timings — author-
//! gated data (the author wrote the generator and the reference solutions;
//! candidates become subtask rows like any author content once saved via
//! the existing PUT). No public endpoint reads `statement_generations`, so
//! no new hidden-data surface exists for non-authors.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::ApiError;
use crate::models::{
    GenerationDetail, GenerationKind, GenerationResult, GenerationStatus, ReferenceSolution,
    StatementGeneration,
};
use crate::queue;
use crate::rate_limit;
use crate::state::AppState;

/// The seed cap (documented decision): one request fans out over up to
/// `MAX_GENERATION_SEEDS` seeds, each seed one sandbox generator run + one
/// run per reference solution — the cap bounds the worst case (50 seeds x
/// (1 + 5 solutions) = 300 sandbox runs). Mirrored by the migration's DB
/// CHECK on `statement_generations.seed_count`.
pub const MAX_GENERATION_SEEDS: i32 = 50;
/// The default seed count when the request omits `count`.
pub const DEFAULT_GENERATION_SEEDS: i32 = 5;

// ---------------------------------------------------------------- row types

#[derive(sqlx::FromRow)]
struct GenerationRow {
    id: Uuid,
    statement_id: Uuid,
    kind: GenerationKind,
    status: GenerationStatus,
    seed_count: i32,
    stress_solution_index: Option<i32>,
    detail: Option<serde_json::Value>,
    result: Option<serde_json::Value>,
    requested_by: Uuid,
    created_at: DateTime<Utc>,
    completed_at: Option<DateTime<Utc>>,
}

/// The columns the owner gate + preconditions need (slug → id, owner, I/O
/// mode, generator fields, reference solutions).
#[derive(sqlx::FromRow)]
struct StatementAccess {
    id: Uuid,
    author_id: Uuid,
    io_mode: crate::models::IoMode,
    reference_solutions: serde_json::Value,
    generator_source: Option<String>,
}

const GENERATION_SELECT: &str = "
    SELECT id, statement_id, kind, status, seed_count, stress_solution_index,
           detail, result, requested_by, created_at, completed_at
    FROM statement_generations
";

fn generation_dto(row: &GenerationRow) -> Result<StatementGeneration, ApiError> {
    // Typed reads — a malformed jsonb fails loudly (500) instead of
    // silently degrading, the same stance as the validation/revision
    // payloads. The worker writes exactly the snake_case shapes these DTOs
    // decode (pinned by the schema contract test).
    let detail: Option<GenerationDetail> = row
        .detail
        .as_ref()
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()
        .map_err(|e| ApiError::internal(format!("generation detail jsonb: {e}")))?;
    let result: Option<GenerationResult> = row
        .result
        .as_ref()
        .map(|v| {
            serde_json::from_value::<GenerationResult>(v.clone())
                .map_err(|e| ApiError::internal(format!("generation result jsonb: {e}")))
        })
        .transpose()?;

    Ok(StatementGeneration {
        id: row.id,
        statement_id: row.statement_id,
        kind: row.kind,
        status: row.status,
        seed_count: row.seed_count,
        stress_solution_index: row.stress_solution_index,
        detail,
        result,
        requested_by: row.requested_by,
        created_at: row.created_at,
        completed_at: row.completed_at,
    })
}

// ---------------------------------------------------------------- request bodies

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerateTestsRequest {
    /// Number of generator seeds (1..=MAX_GENERATION_SEEDS; default 5).
    #[serde(default)]
    pub count: Option<i32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StressTestRequest {
    /// Number of generated cases (1..=MAX_GENERATION_SEEDS; default 5).
    #[serde(default)]
    pub count: Option<i32>,
    /// 0-based index into the statement's reference_solutions list — the
    /// solution judged against every generated case (default 0).
    #[serde(default)]
    pub solution_index: Option<i32>,
}

fn resolve_count(count: Option<i32>) -> Result<i32, ApiError> {
    let count = count.unwrap_or(DEFAULT_GENERATION_SEEDS);
    if !(1..=MAX_GENERATION_SEEDS).contains(&count) {
        return Err(ApiError::BadRequest(format!(
            "count must be between 1 and {MAX_GENERATION_SEEDS}"
        )));
    }
    Ok(count)
}

// ---------------------------------------------------------------- shared start

/// The shared "start a generator run" flow for both actions: owner gate →
/// preconditions → one-running check → rate limit → row-before-enqueue
/// (rollback on failure) → the created row. `solution_index` is None for
/// 'generate' and Some(k) for 'stress'.
async fn start_generation(
    state: &AppState,
    caller: &AuthUser,
    slug: &str,
    kind: GenerationKind,
    count: i32,
    solution_index: Option<i32>,
) -> Result<StatementGeneration, ApiError> {
    let access = sqlx::query_as::<_, StatementAccess>(
        "SELECT id, author_id, io_mode, reference_solutions, generator_source \
         FROM statements WHERE slug = $1",
    )
    .bind(slug)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    if access.author_id != caller.id() {
        // Existence is not leaked to non-owners.
        return Err(ApiError::NotFound("statement not found".to_string()));
    }

    // Preconditions (400s — the caller can act on each):
    //  * the generator program (the job's input — without it there is
    //    nothing to run);
    //  * >= 1 reference solution (expected outputs are computed through
    //    them; the stress action judges one of them);
    //  * a stdin I/O mode — the generator prints stdin inputs (the
    //    documented files-mode stance: out of scope, docs/TEST-TOOLING.md).
    let has_generator = access
        .generator_source
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if !has_generator {
        return Err(ApiError::BadRequest(
            "add a generator source first — the generator is a Python program that \
             reads a seed from argv and prints one subtask's stdin input"
                .to_string(),
        ));
    }

    let solutions: Vec<ReferenceSolution> =
        serde_json::from_value(access.reference_solutions.clone()).map_err(ApiError::internal)?;
    if solutions.is_empty() {
        return Err(ApiError::BadRequest(
            "add at least one reference solution first — generation computes expected \
             outputs through them"
                .to_string(),
        ));
    }
    if let Some(idx) = solution_index {
        if idx < 0 || idx as usize >= solutions.len() {
            return Err(ApiError::BadRequest(format!(
                "solution_index must be between 0 and {} (the statement has {} reference solution(s))",
                solutions.len() - 1,
                solutions.len()
            )));
        }
    }
    if access.io_mode == crate::models::IoMode::Files {
        return Err(ApiError::BadRequest(
            "test generation produces stdin inputs — files-mode statements are not \
             supported (see docs/TEST-TOOLING.md)"
                .to_string(),
        ));
    }

    // One running generation per statement, either kind (the partial unique
    // index is the race backstop — a 23505 below becomes the same 409).
    let running: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM statement_generations WHERE statement_id = $1 AND status = 'running'",
    )
    .bind(access.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    if running.is_some() {
        return Err(ApiError::Conflict(
            "a generation is already running for this statement — wait for it to finish"
                .to_string(),
        ));
    }

    // Per-user hourly budget (Phase 10 limiter): every generation/stress run
    // is sandbox work — the standing "never bypass the rate limiter" rule.
    // Checked after the business rules (a 400/409 costs the caller nothing)
    // and before the row is created.
    rate_limit::enforce(state, caller.id(), rate_limit::KEY_STATEMENT_GENERATE).await?;

    // The row is created BEFORE the enqueue (the polling endpoint must see
    // `running` immediately); a failed enqueue rolls it back (the
    // curation-submit rollback pattern).
    let row_id = {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO statement_generations (statement_id, kind, status, seed_count, \
             stress_solution_index, requested_by) \
             VALUES ($1, $2::statement_generation_kind, 'running', $3, $4, $5) RETURNING id",
        )
        .bind(access.id)
        .bind(kind.as_str())
        .bind(count)
        .bind(solution_index)
        .bind(caller.id())
        .fetch_one(&state.pool)
        .await
        .map_err(|e| {
            // Race with a concurrent generation: the partial unique index
            // rejects the second running row — same 409 as the pre-check.
            if let sqlx::Error::Database(db) = &e {
                if db.code().as_deref() == Some("23505") {
                    return ApiError::Conflict(
                        "a generation is already running for this statement — wait for it to finish"
                            .to_string(),
                    );
                }
            }
            ApiError::internal(e)
        })?;
        id
    };

    // The job carries BOTH ids — the statement to generate for and the row
    // the worker finalizes (finalize-own-row, the Phase 20 contract).
    if let Err(e) = queue::enqueue_statement_generation(
        &state.config.redis_url,
        &state.config.redis_queue,
        access.id,
        row_id,
    )
    .await
    {
        let _ = sqlx::query("DELETE FROM statement_generations WHERE id = $1")
            .bind(row_id)
            .execute(&state.pool)
            .await;
        return Err(e);
    }

    let row = sqlx::query_as::<_, GenerationRow>(&format!("{GENERATION_SELECT} WHERE id = $1"))
        .bind(row_id)
        .fetch_one(&state.pool)
        .await
        .map_err(ApiError::internal)?;

    generation_dto(&row)
}

// ---------------------------------------------------------------- handlers

/// POST /api/author/statements/{slug}/generate-tests — enqueue a generator
/// run (owner only). The worker runs the generator per seed in the sandbox
/// and computes expected outputs through the reference solutions; the
/// candidates return into the authoring form via the polling endpoint.
pub async fn generate_tests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Json(payload): Json<GenerateTestsRequest>,
) -> Result<(StatusCode, Json<StatementGeneration>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let count = resolve_count(payload.count)?;
    let row = start_generation(
        &state,
        &caller,
        &slug,
        GenerationKind::Generate,
        count,
        None,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

/// POST /api/author/statements/{slug}/stress-test — enqueue a stress run
/// (owner only). Semantics (documented): "does my reference solution
/// reliably solve the generated cases" — the generation pipeline runs, then
/// the SELECTED reference solution is judged (fresh run, exact comparison)
/// against every generated case's agreed expected output; the per-case
/// report is the outcome.
pub async fn stress_test(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
    Json(payload): Json<StressTestRequest>,
) -> Result<(StatusCode, Json<StatementGeneration>), ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;
    let count = resolve_count(payload.count)?;
    let solution_index = payload.solution_index.unwrap_or(0);
    let row = start_generation(
        &state,
        &caller,
        &slug,
        GenerationKind::Stress,
        count,
        Some(solution_index),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

/// GET /api/author/statements/{slug}/generations/latest — the LATEST
/// generation row of either kind (the polling endpoint; the POST responses
/// carry the created row). 404 when no generation has run yet (and for
/// non-owners — existence is not leaked).
pub async fn get_latest_generation(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Result<Json<StatementGeneration>, ApiError> {
    let caller = AuthUser::from_headers(&state, &headers).await?;

    #[derive(sqlx::FromRow)]
    struct StatementOwner {
        id: Uuid,
        author_id: Uuid,
    }
    let access =
        sqlx::query_as::<_, StatementOwner>("SELECT id, author_id FROM statements WHERE slug = $1")
            .bind(&slug)
            .fetch_optional(&state.pool)
            .await
            .map_err(ApiError::internal)?
            .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    if access.author_id != caller.id() {
        return Err(ApiError::NotFound("statement not found".to_string()));
    }

    let row = sqlx::query_as::<_, GenerationRow>(&format!(
        "{GENERATION_SELECT} WHERE statement_id = $1 \
         ORDER BY created_at DESC, id DESC LIMIT 1"
    ))
    .bind(access.id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| {
        ApiError::NotFound("no generation has run for this statement yet".to_string())
    })?;

    Ok(Json(generation_dto(&row)?))
}
