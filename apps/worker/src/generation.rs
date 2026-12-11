//! Test-generator pipeline (Phase 23) — the worker side of
//! `generate_statement_tests` jobs.
//!
//! Two actions share this pipeline (the `statement_generations.kind`
//! discriminator):
//!
//!   * **generate** — the author's generator program (PYTHON, staged + run
//!     in the sandbox per seed — NEVER on the worker host, AGENTS §1) reads
//!     a seed from argv[1] and prints one subtask's stdin input to stdout.
//!     For every generated input, EVERY reference solution runs (the
//!     statement's language pipeline, through the same `execute_subtask`
//!     staging the judge uses) to compute the expected output: the
//!     solutions' stdouts must be BYTE-IDENTICAL (a disagreement fails the
//!     seed — a candidate's expected output must be unambiguous; stricter
//!     than the judge's whitespace-normalizing exact comparison on purpose:
//!     this is authoring ground truth, not grading). A seed yields a
//!     candidate (input, expected_output) + per-seed metadata (generator
//!     exit status, per-solution ok/timings). The author reviews the
//!     candidates in the form and saves them via the EXISTING PUT — no new
//!     subtask schema.
//!   * **stress** — the same generation, then the SELECTED reference
//!     solution (the row's `stress_solution_index`) is judged against every
//!     generated case with a FRESH run compared to the agreed expected
//!     output using the judge's exact-match semantics (whitespace-
//!     normalized — the candidate's natural comparison). Per-case
//!     pass/fail + reason + timing; seeds whose generation failed are
//!     reported as failed cases carrying the generation reason. Semantics
//!     (documented): "does my reference solution reliably solve the
//!     generated cases" — the fresh re-judge catches nondeterminism,
//!     crashes and timeouts that the first (expected-computing) run did
//!     not, and the report is the author's consistency signal at scale.
//!
//! Failure model (Phase 11/20 discipline):
//!   * Per-seed failures (generator crash/timeout/oversized/empty output,
//!     a reference solution failing a seed, disagreements) are RECORDED —
//!     the job completes with partial results (one bad seed never sinks the
//!     run).
//!   * All seeds failed AND at least one failure was transient → the job
//!     returns a transient error → the queue requeues (the row stays
//!     `running`; a re-run starts fresh — staging is attempt-suffixed).
//!     All seeds failed permanently → the row finalizes `failed` with the
//!     per-seed reasons.
//!   * Job-level failures (row/statement gone, compile failures, DB blips)
//!     follow the Phase 11 classification: transient → requeue until
//!     exhausted; permanent → the row fails with a reason. The startup
//!     recovery + the Phase 8 reaper cover stuck rows (queue.rs).
//!
//! Caps (documented decisions):
//!   * seeds: 1..=50 (the API's cap — the migration's DB CHECK mirrors it);
//!   * generator stdout: 256 KiB ([`MAX_GENERATOR_OUTPUT_BYTES`] — the
//!     generated input becomes a subtask row, so it stays within the
//!     per-subtask file budget); an oversized seed fails with a reason;
//!   * time budget: [`WorkerConfig::generator_time_limit_ms`]
//!     (`JUDGE_GENERATOR_TIME_LIMIT_MS`) for the generator run, the
//!     expected-output runs and the stress re-judge — generous by design
//!     (an expected output that times out is not an expected output);
//!   * memory: the harness-wide cap for every pipeline run (a resource hog
//!     is OOM-killed → the seed fails);
//!   * solution stdouts: the judge's 8 MiB per-file bound (an oversized
//!     reference output fails the seed — `read_text_file_checked`).
//!
//! Files-mode stance (documented): the generator produces STDIN inputs —
//! files-mode statements are rejected at the API (400); this module fails
//! closed if one ever reaches it.
//!
//! Hidden-data rule: the row's result carries GENERATED inputs/expected
//! outputs + reference timings — author-gated data (the author wrote the
//! generator and the reference solutions; the candidates become subtask
//! rows like any author content once saved). The API endpoints are
//! owner-only; no public surface reads the table.

use std::sync::Arc;

use uuid::Uuid;

use crate::config::WorkerConfig;
use crate::db;
use crate::docker::{run_sandbox, SandboxParams};
use crate::models::{
    GenerationKind, GenerationStatus, IoMode, Language, SubtaskRecord, SubtaskVerdict,
};
use crate::runner::{
    self, create_run_staging, execute_subtask, prepare_and_compile, JudgeError, RunCtx,
    StagingGuard, MAX_OUTPUT_FILE_BYTES,
};
use crate::safepath;
use crate::scoring;

/// The generator stdout cap (Phase 23, documented decision): the generated
/// input becomes a subtask row, so it stays within the per-subtask file
/// budget (256 KiB — the API's `MAX_TOTAL_FILE_BYTES`) and the worker's
/// output-reading bounds. An oversized generator run fails THAT SEED with a
/// clear reason (the `ulimit -f` 8 MiB backstop inside the wrapper bounds
/// what the program can write; this cap bounds what the worker accepts).
pub const MAX_GENERATOR_OUTPUT_BYTES: u64 = 262_144;

/// The stress re-judge's staging positions live above the seed range (the
/// expected-computing runs use positions 0..seed_count-1; the re-judge uses
/// 10_000+seed — no collision, unique per seed).
const STRESS_POSITION_BASE: i32 = 10_000;

// Errors ----------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum GenerationError {
    /// The `statement_generations` row is gone (cascade delete) — permanent
    /// (retrying cannot conjure the row back); the queue's failure path
    /// finds nothing to finalize.
    #[error("generation row not found")]
    RowNotFound,
    /// The statement is gone — permanent (same rationale).
    #[error("statement not found")]
    StatementNotFound,
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("pipeline error: {0}")]
    Judge(#[from] JudgeError),
}

impl GenerationError {
    /// Phase 11 retry classification — mirrors [`CheckError::is_transient`]:
    /// database blips and sandbox/IO failures are transient; a missing
    /// row/statement is permanent.
    pub fn is_transient(&self) -> bool {
        match self {
            GenerationError::RowNotFound | GenerationError::StatementNotFound => false,
            GenerationError::Db(e) => !matches!(e, sqlx::Error::RowNotFound),
            GenerationError::Judge(e) => e.is_transient(),
        }
    }
}

// Per-seed outcome --------------------------------------------------------------

/// One seed's generation outcome (internal).
#[derive(Debug, Clone)]
struct SeedOutcome {
    seed: i32,
    ok: bool,
    reason: Option<String>,
    generator_exit_code: Option<i32>,
    input: Option<String>,
    expected_output: Option<String>,
    /// One entry per reference solution (empty when the generator failed).
    solutions: Vec<SolutionRun>,
    /// true when this seed failed due to a TRANSIENT infrastructure error —
    /// the all-seeds-failed requeue decision reads this.
    transient: bool,
}

#[derive(Debug, Clone)]
struct SolutionRun {
    solution_index: i32,
    language: Language,
    ok: bool,
    time_ms: Option<i32>,
    memory_kb: Option<i64>,
    reason: Option<String>,
}

/// One stress case (internal).
#[derive(Debug, Clone)]
struct CaseOutcome {
    seed: i32,
    passed: bool,
    reason: Option<String>,
    time_ms: Option<i32>,
    memory_kb: Option<i64>,
}

/// The generator run's classified result for one seed.
struct GeneratorRun {
    exit_code: i32,
    timed_out: bool,
    /// Some(input) when the run exited 0 and the stdout fit the cap;
    /// None when the output exceeded [`MAX_GENERATOR_OUTPUT_BYTES`].
    input: Option<String>,
    /// The stderr tail (failure reason material), capped.
    stderr_tail: String,
}

// Main ----------------------------------------------------------------------

/// Process one generator job (Phase 23): run the generator per seed in the
/// sandbox, compute expected outputs through the reference solutions, and
/// (stress kind) re-judge the selected solution against every case.
/// Finalizes the job's OWN `statement_generations` row (finalize-own-row —
/// the Phase 20 contract): completed/failed with the typed result, or a
/// transient error for the queue to requeue (the row stays `running`).
pub async fn process_generation(
    pool: &sqlx::PgPool,
    config: &Arc<WorkerConfig>,
    statement_id: Uuid,
    row_id: Uuid,
    attempt: u32,
) -> Result<GenerationRunOutcome, GenerationError> {
    let row = db::load_generation_row(pool, row_id)
        .await?
        .ok_or(GenerationError::RowNotFound)?;

    let statement = db::load_generation_statement(pool, statement_id)
        .await?
        .ok_or(GenerationError::StatementNotFound)?;

    // Fail-closed preconditions (the API rejects these at enqueue — a job
    // that reaches them anyway fails the row terminally instead of leaving
    // it running, the validation path's stance).
    let generator_source = statement
        .generator_source
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(generator_source) = generator_source else {
        return fail_row(
            pool,
            row_id,
            "no generator source provided",
            GenerationStatus::Failed,
        )
        .await;
    };
    if statement.reference_solutions.is_empty() {
        return fail_row(
            pool,
            row_id,
            "no reference solutions provided",
            GenerationStatus::Failed,
        )
        .await;
    }
    if statement.io_mode == IoMode::Files {
        return fail_row(
            pool,
            row_id,
            "test generation produces stdin inputs — files-mode statements are not supported",
            GenerationStatus::Failed,
        )
        .await;
    }
    if row.kind == GenerationKind::Stress {
        let idx = row.stress_solution_index.unwrap_or(-1);
        if idx < 0 || idx as usize >= statement.reference_solutions.len() {
            return fail_row(
                pool,
                row_id,
                &format!(
                    "stress solution_index {idx} is out of range (the statement has {} reference solution(s))",
                    statement.reference_solutions.len()
                ),
                GenerationStatus::Failed,
            )
            .await;
        }
    }

    // ---- stage + compile the reference solutions ONCE (shared across all
    // seeds — like the submission pipeline's compile phase; a compile
    // failure is terminal for the whole run: without a compiled solution
    // there is no expected output to compute).
    //
    // Staging layout (per attempt — a retried job never inherits a crashed
    // attempt's files; per solution — the compile output is reused across
    // seeds):
    //   prepass-generation-{row}-a{attempt}-gen   generator.py (+ args.json)
    //   prepass-generation-{row}-a{attempt}-sol{i}  solution {i} (staged + compiled)
    // Container names seed on the STATEMENT id (deterministic per statement
    // — the Phase 11 orphan-container cleanup survives across generations);
    // the kind+pos suffixes keep compile/run/gen/eval distinct.
    let name_seed = statement.id;
    let mut solutions: Vec<CompiledSolution> = Vec::new();
    for (i, solution) in statement.reference_solutions.iter().enumerate() {
        let staging = create_run_staging(
            config,
            &format!("prepass-generation-{row_id}-a{attempt}-sol{i}"),
        )?;
        let (prepared, compile_failure) = prepare_and_compile(
            config,
            &staging,
            statement.language,
            &solution.source,
            name_seed,
        )
        .await?;
        if let Some(tail) = compile_failure {
            drop(staging);
            return fail_row(
                pool,
                row_id,
                &format!(
                    "reference solution #{i} failed to compile: {}",
                    trim_tail(&tail)
                ),
                GenerationStatus::Failed,
            )
            .await;
        }
        solutions.push(CompiledSolution {
            index: i,
            language: statement.language,
            staging,
            java_class: prepared.java_class,
            payload: prepared.payload,
        });
    }

    // The generator's own staging: the generator machinery (generator.py +
    // args.json — the seed arrives via argv). R-phase 1 (C1): the gen root
    // is WORKER-PRIVATE (never mounted); each seed's generator run gets its
    // OWN staging subdir (`gen-<seed>/`) mounted at /work, and the machinery
    // is copied into it through the guarded write path — one generator run
    // (untrusted author code) can never touch another seed's staging or the
    // gen root. Serialized once here; the copies happen per seed.
    let gen_staging = create_run_staging(
        config,
        &format!("prepass-generation-{row_id}-a{attempt}-gen"),
    )?;
    let gen_files = GeneratorFiles {
        script: generator_source.as_bytes(),
        args: match &statement.generator_args {
            Some(args) => Some(
                serde_json::to_string_pretty(args)
                    .map_err(|e| JudgeError::Staging(format!("generator_args: {e}")))?
                    .into_bytes(),
            ),
            None => None,
        },
    };

    // ---- the seed loop ----
    let seed_count = row.seed_count.max(1);
    let mut seeds: Vec<SeedOutcome> = Vec::with_capacity(seed_count as usize);
    let mut transient_seen = false;

    for seed in 0..seed_count {
        let outcome = run_one_seed(
            config,
            &gen_staging,
            name_seed,
            seed,
            &solutions,
            &gen_files,
        )
        .await;
        transient_seen |= outcome.transient;
        seeds.push(outcome);
    }

    // Keep the solution stagings alive until every seed has run (the
    // compiled outputs live there) — dropped on scope exit.

    // All seeds failed AND at least one failure was transient → requeue the
    // job (the row stays `running`; a re-run starts fresh). Documented
    // decision: a transient failure alongside successful seeds completes
    // the run with partial results (the author can re-run).
    let candidate_count = seeds.iter().filter(|s| s.ok).count() as i32;
    if candidate_count == 0 && transient_seen {
        return Err(GenerationError::Judge(JudgeError::Resource(
            "no seed produced a candidate and at least one failure was transient \
             — the job will be retried"
                .to_string(),
        )));
    }

    // ---- stress: re-judge the selected solution against every case ----
    let (cases, summary) = if row.kind == GenerationKind::Stress {
        let selected = row.stress_solution_index.unwrap_or(0) as usize;
        let mut cases = Vec::with_capacity(seeds.len());
        for seed_outcome in &seeds {
            let case = if !seed_outcome.ok {
                // The generation failed — no case to judge; report the
                // generation reason (no timing).
                CaseOutcome {
                    seed: seed_outcome.seed,
                    passed: false,
                    reason: seed_outcome.reason.clone(),
                    time_ms: None,
                    memory_kb: None,
                }
            } else {
                run_stress_case(config, name_seed, &solutions[selected], seed_outcome).await
            };
            cases.push(case);
        }
        let passed = cases.iter().filter(|c| c.passed).count() as i32;
        let summary = (cases.len() as i32, passed, cases.len() as i32 - passed);
        (Some(cases), Some(summary))
    } else {
        (None, None)
    };

    // ---- finalize (own row, no status guard — the reaper-error overwrite
    // is the point; see db::finalize_generation_row).
    let status = if candidate_count > 0 {
        GenerationStatus::Completed
    } else {
        GenerationStatus::Failed
    };
    let detail = if status == GenerationStatus::Completed {
        serde_json::json!({ "reason": null })
    } else {
        serde_json::json!({
            "reason": format!(
                "no seed produced a usable case — all {seed_count} seed(s) failed (per-seed reasons in the result)"
            )
        })
    };
    let result = build_result(candidate_count, &seeds, cases.as_deref(), summary.as_ref());
    db::finalize_generation_row(pool, row_id, status, &detail, &result).await?;

    Ok(GenerationRunOutcome {
        status,
        candidate_count,
    })
}

/// The persisted outcome of a generator run (for the queue loop's logging).
#[derive(Debug, Clone)]
pub struct GenerationRunOutcome {
    pub status: GenerationStatus,
    pub candidate_count: i32,
}

/// A compiled reference solution (staged once, reused across seeds).
struct CompiledSolution {
    /// The index into the statement's reference_solutions list (the
    /// metadata + the stress selection key).
    index: usize,
    language: Language,
    staging: StagingGuard,
    java_class: Option<String>,
    /// The solution payload (R-phase 1 — `runner::PreparedSolution::payload`):
    /// handed to every per-seed run dir through guarded writes.
    payload: Vec<(String, Vec<u8>)>,
}

/// The generator machinery staged into EVERY generator run dir (R-phase 1 —
/// the seed arrives via argv; nothing else crosses). Bytes, not paths: the
/// gen root is worker-private and the per-seed dirs are fresh + reset, so
/// the copies are plain guarded writes.
struct GeneratorFiles<'a> {
    script: &'a [u8],
    args: Option<Vec<u8>>,
}

/// Fail the row terminally with a reason (the fail-closed precondition
/// paths) — an empty result (no seeds ran).
async fn fail_row(
    pool: &sqlx::PgPool,
    row_id: Uuid,
    reason: &str,
    status: GenerationStatus,
) -> Result<GenerationRunOutcome, GenerationError> {
    let detail = serde_json::json!({ "reason": reason });
    let result = serde_json::json!({ "candidate_count": 0, "seeds": [] });
    db::finalize_generation_row(pool, row_id, status, &detail, &result).await?;
    Ok(GenerationRunOutcome {
        status,
        candidate_count: 0,
    })
}

// Per-seed pipeline ----------------------------------------------------------------

/// One seed end to end: generator run → reference-solution runs → agreement
/// check. NEVER fails the job — every failure mode is recorded (the job
/// completes with partial results; only the all-seeds-failed + transient
/// combination requeues, and that decision lives in the caller).
async fn run_one_seed(
    config: &Arc<WorkerConfig>,
    gen_staging: &StagingGuard,
    name_seed: Uuid,
    seed: i32,
    solutions: &[CompiledSolution],
    gen_files: &GeneratorFiles<'_>,
) -> SeedOutcome {
    let fail = |reason: String, exit_code: Option<i32>, transient: bool| SeedOutcome {
        seed,
        ok: false,
        reason: Some(reason),
        generator_exit_code: exit_code,
        input: None,
        expected_output: None,
        solutions: Vec::new(),
        transient,
    };

    // 1. The generator run (sandbox — the generator is UNTRUSTED code).
    let run = match run_generator_seed(config, gen_staging, name_seed, seed, gen_files).await {
        Ok(run) => run,
        Err(e) => {
            // Sandbox/IO faults are infrastructure failures — recorded for
            // THIS seed, flagged transient for the requeue decision.
            return fail(format!("generator run failed: {e}"), None, e.is_transient());
        }
    };

    if run.timed_out {
        return fail(
            format!(
                "generator timed out after {} ms (budget {} ms)",
                config.generator_time_limit_ms, config.generator_time_limit_ms
            ),
            Some(run.exit_code),
            false,
        );
    }
    if run.exit_code != 0 {
        let detail = if run.stderr_tail.trim().is_empty() {
            format!("generator exited with code {}", run.exit_code)
        } else {
            format!(
                "generator exited with code {}: {}",
                run.exit_code,
                run.stderr_tail.trim()
            )
        };
        return fail(detail, Some(run.exit_code), false);
    }
    let Some(input) = run.input else {
        return fail(
            format!(
                "generator output exceeds the {}-byte cap",
                MAX_GENERATOR_OUTPUT_BYTES
            ),
            Some(run.exit_code),
            false,
        );
    };
    if input.trim().is_empty() {
        return fail(
            "generator produced empty input".to_string(),
            Some(run.exit_code),
            false,
        );
    }

    // 2. Every reference solution runs the generated input (the statement's
    //    language pipeline, through the judge's own staging + classification
    //    — execute_subtask). The synthesized record uses the GENERATION
    //    budget (generous by design) + the harness memory cap; the
    //    comparison against the empty placeholder is irrelevant (the raw
    //    stdout is the expected-output material).
    let mut solution_runs: Vec<SolutionRun> = Vec::with_capacity(solutions.len());
    let mut outputs: Vec<String> = Vec::with_capacity(solutions.len());
    for solution in solutions {
        let record = synthetic_subtask(seed, &input);
        let ctx = RunCtx {
            config,
            staging: &solution.staging,
            name_seed,
            payload: &solution.payload,
        };
        let outcome = match execute_subtask(
            &ctx,
            &record,
            IoMode::Stdin,
            solution.language,
            solution.java_class.as_deref(),
        )
        .await
        {
            Ok(o) => o,
            Err(e) => {
                // The seed fails (recorded); transient faults feed the
                // requeue decision.
                return SeedOutcome {
                    seed,
                    ok: false,
                    reason: Some(format!(
                        "reference solution #{} ({}) run failed: {e}",
                        solution.index, solution.language
                    )),
                    generator_exit_code: Some(run.exit_code),
                    input: Some(input.clone()),
                    expected_output: None,
                    solutions: solution_runs,
                    transient: e.is_transient(),
                };
            }
        };

        // Hard failures (crash/TLE/OOM) — the solution cannot produce a
        // trustworthy expected output for this seed.
        if !matches!(
            outcome.verdict,
            SubtaskVerdict::Correct | SubtaskVerdict::WrongAnswer
        ) {
            return SeedOutcome {
                seed,
                ok: false,
                reason: Some(format!(
                    "reference solution #{} ({}) failed on the generated input: {}{}",
                    solution.index,
                    solution.language,
                    outcome.verdict,
                    outcome
                        .diff_summary
                        .as_deref()
                        .map(|d| format!(" — {d}"))
                        .unwrap_or_default()
                )),
                generator_exit_code: Some(run.exit_code),
                input: Some(input.clone()),
                expected_output: None,
                solutions: {
                    let mut runs = solution_runs;
                    runs.push(SolutionRun {
                        solution_index: solution.index as i32,
                        language: solution.language,
                        ok: false,
                        time_ms: outcome.time_ms,
                        memory_kb: outcome.memory_kb,
                        reason: Some(outcome.verdict.to_string()),
                    });
                    runs
                },
                transient: false,
            };
        }

        // Clean run (exit 0 — the placeholder comparison may report
        // wrong_answer or correct-for-empty; the RAW stdout is the material).
        // R-phase 1: the run's captures live in the run's OWN staging dir.
        let sub_dir = solution.staging.run_dirs(seed).container;
        let stdout = match runner::read_text_file_checked(
            &sub_dir.join("stdout.txt"),
            MAX_OUTPUT_FILE_BYTES as usize,
        ) {
            Ok(s) => s,
            Err(e) => {
                return SeedOutcome {
                    seed,
                    ok: false,
                    reason: Some(format!(
                        "reference solution #{} ({}) output unreadable: {e}",
                        solution.index, solution.language
                    )),
                    generator_exit_code: Some(run.exit_code),
                    input: Some(input.clone()),
                    expected_output: None,
                    solutions: solution_runs,
                    transient: false,
                };
            }
        };
        solution_runs.push(SolutionRun {
            solution_index: solution.index as i32,
            language: solution.language,
            ok: true,
            time_ms: outcome.time_ms,
            memory_kb: outcome.memory_kb,
            reason: None,
        });
        outputs.push(stdout);
    }

    // 3. Agreement — every solution's stdout must be BYTE-IDENTICAL (the
    //    documented rule: a candidate's expected output must be
    //    unambiguous; stricter than the judge's normalized exact
    //    comparison on purpose).
    let first = &outputs[0];
    if outputs.iter().any(|o| o != first) {
        return SeedOutcome {
            seed,
            ok: false,
            reason: Some(
                "reference solutions disagree on this seed (their outputs differ) — \
                 the expected output is ambiguous"
                    .to_string(),
            ),
            generator_exit_code: Some(run.exit_code),
            input: Some(input.clone()),
            expected_output: None,
            solutions: solution_runs,
            transient: false,
        };
    }
    if first.trim().is_empty() {
        return SeedOutcome {
            seed,
            ok: false,
            reason: Some("reference solutions produced empty output".to_string()),
            generator_exit_code: Some(run.exit_code),
            input: Some(input.clone()),
            expected_output: None,
            solutions: solution_runs,
            transient: false,
        };
    }

    SeedOutcome {
        seed,
        ok: true,
        reason: None,
        generator_exit_code: Some(run.exit_code),
        input: Some(input),
        expected_output: Some(first.clone()),
        solutions: solution_runs,
        transient: false,
    }
}

/// The stress re-judge: a FRESH run of the selected solution against one
/// generated case, compared to the agreed expected output with the judge's
/// exact-match semantics (whitespace-normalized — documented).
async fn run_stress_case(
    config: &Arc<WorkerConfig>,
    name_seed: Uuid,
    solution: &CompiledSolution,
    seed_outcome: &SeedOutcome,
) -> CaseOutcome {
    let seed = seed_outcome.seed;
    let Some(input) = seed_outcome.input.as_deref() else {
        return CaseOutcome {
            seed,
            passed: false,
            reason: Some("no generated input".to_string()),
            time_ms: None,
            memory_kb: None,
        };
    };
    let Some(expected) = seed_outcome.expected_output.as_deref() else {
        return CaseOutcome {
            seed,
            passed: false,
            reason: seed_outcome.reason.clone(),
            time_ms: None,
            memory_kb: None,
        };
    };

    let record = synthetic_subtask(STRESS_POSITION_BASE + seed, input);
    let ctx = RunCtx {
        config,
        staging: &solution.staging,
        name_seed,
        payload: &solution.payload,
    };
    let outcome = match execute_subtask(
        &ctx,
        &record,
        IoMode::Stdin,
        solution.language,
        solution.java_class.as_deref(),
    )
    .await
    {
        Ok(o) => o,
        Err(e) => {
            return CaseOutcome {
                seed,
                passed: false,
                reason: Some(format!("run failed: {e}")),
                time_ms: None,
                memory_kb: None,
            };
        }
    };

    if !matches!(
        outcome.verdict,
        SubtaskVerdict::Correct | SubtaskVerdict::WrongAnswer
    ) {
        return CaseOutcome {
            seed,
            passed: false,
            reason: Some(format!(
                "{}{}",
                outcome.verdict,
                outcome
                    .diff_summary
                    .as_deref()
                    .map(|d| format!(" — {d}"))
                    .unwrap_or_default()
            )),
            time_ms: outcome.time_ms,
            memory_kb: outcome.memory_kb,
        };
    }

    let sub_dir = solution
        .staging
        .run_dirs(STRESS_POSITION_BASE + seed)
        .container;
    let actual =
        runner::read_text_file(&sub_dir.join("stdout.txt"), MAX_OUTPUT_FILE_BYTES as usize);
    if scoring::exact_match(expected, &actual) {
        CaseOutcome {
            seed,
            passed: true,
            reason: None,
            time_ms: outcome.time_ms,
            memory_kb: outcome.memory_kb,
        }
    } else {
        CaseOutcome {
            seed,
            passed: false,
            reason: Some(format!(
                "output mismatch (expected {} bytes, got {})",
                expected.len(),
                actual.len()
            )),
            time_ms: outcome.time_ms,
            memory_kb: outcome.memory_kb,
        }
    }
}

/// The synthesized subtask record for a generated run (Phase 23): stdin
/// mode, the generated input, the GENERATION budget + the harness memory
/// cap (generous by design — an expected output that times out is not an
/// expected output), an empty expected-output placeholder (the comparison
/// is irrelevant — the raw stdout is the material; the verdict still
/// carries the run's hard-failure classification).
fn synthetic_subtask(position: i32, input: &str) -> SubtaskRecord {
    SubtaskRecord {
        id: Uuid::nil(),
        statement_id: Uuid::nil(),
        position,
        weight: 1.0,
        is_example: false,
        hidden: true,
        io_mode: None,
        input_text: Some(input.to_string()),
        input_files: None,
        expected_output: Some(String::new()),
        expected_files: None,
        time_target_ms: 1,
        time_limit_ms: 10_000,
        memory_limit_mb: 2048,
        comparison: crate::models::ComparisonType::Exact,
        tolerance: None,
        evaluator_source: None,
        evaluator_args: None,
    }
}

// The generator sandbox run -------------------------------------------------------

/// Run the generator for one seed in the sandbox (the Phase 9 hardening —
/// seccomp profile + staging disk watchdog + the Phase 11 kill deadline —
/// applies exactly like every other run). The wrapper contract: argv[1] =
/// the seed, argv[2] = the staged args.json path (only when the statement
/// carries generator_args — a staged FILE, so the args never need
/// shell-quoting).
///
/// R-phase 1 (C1): the generator (UNTRUSTED author code) runs in its OWN
/// staging dir (`gen-<seed>/`, mounted at `/work` for this run alone) —
/// reset first, the machinery copied in through the guarded write path, and
/// the shared gen root (worker-private) never mounted. One seed's generator
/// can neither tamper with another seed's staging nor with the worker's own
/// files.
async fn run_generator_seed(
    config: &Arc<WorkerConfig>,
    staging: &StagingGuard,
    name_seed: Uuid,
    seed: i32,
    files: &GeneratorFiles<'_>,
) -> Result<GeneratorRun, JudgeError> {
    let dirs = staging.gen_dirs(seed);
    safepath::prepare_run_dir(&dirs.container)?;
    // The machinery copies (guarded writes — C1).
    safepath::safe_write_file(&dirs.container.join("generator.py"), files.script)?;
    if let Some(args) = &files.args {
        safepath::safe_write_file(&dirs.container.join("args.json"), args)?;
    }

    let args_arg = if files.args.is_some() {
        " /work/args.json"
    } else {
        ""
    };
    // R-phase 1: /work IS this seed's OWN staging dir — generator.py and
    // args.json sit at its root (there is no shared /work/gen tree anymore).
    let wrapper = format!(
        "set +e\nulimit -f 16384\ncd /work\npython3 /work/generator.py {seed}{args_arg} > ./stdout.txt 2> ./stderr.txt\nrc=$?\necho $rc > ./.exit\nexit $rc"
    );

    let run_name = runner::container_name(name_seed, "gen", seed);
    let hardening = runner::build_hardening(config, staging)?;
    let mut params = SandboxParams {
        capture_dir: &dirs.container,
        ..SandboxParams::new(
            config.image_python.as_str(),
            &run_name,
            &wrapper,
            &dirs.host,
            config.harness_memory_max_mb,
            config.generator_time_limit_ms,
        )
    };
    // Phase 11: the hard kill deadline is budget + grace (the same backstop
    // semantics as every other run).
    params.kill_deadline_ms = config
        .generator_time_limit_ms
        .saturating_add(config.kill_grace_ms);
    runner::apply_hardening(&mut params, &hardening, &dirs.container);

    let outcome = run_sandbox(&config.docker_bin, &params).await?;

    // The staging disk watchdog: a run that filled its staging dir fails
    // (never scored) — for generation this fails the SEED (the caller
    // records it), not the job.
    if let Some(used) = outcome.disk_exceeded {
        return Ok(GeneratorRun {
            exit_code: outcome.exit_code,
            timed_out: outcome.timed_out,
            input: None,
            stderr_tail: format!(
                "staging disk usage exceeded the {} MB cap (observed {used} bytes)",
                config.disk_max_mb
            ),
        });
    }

    let stderr_tail = runner::read_text_file(&dirs.container.join("stderr.txt"), 2000);

    if outcome.timed_out {
        return Ok(GeneratorRun {
            exit_code: outcome.exit_code,
            timed_out: true,
            input: None,
            stderr_tail,
        });
    }

    // Bounded read — never loads more than cap+1 bytes; oversized output
    // yields None (the seed fails with the cap reason) instead of an error.
    let input = read_bounded_text(
        &dirs.container.join("stdout.txt"),
        MAX_GENERATOR_OUTPUT_BYTES,
    )?;

    Ok(GeneratorRun {
        exit_code: outcome.exit_code,
        timed_out: false,
        input,
        stderr_tail,
    })
}

/// Read a text file, returning None when it exceeds `cap` bytes (a bounded
/// read — cap+1 bytes max). Missing file ⇒ Some("") (the wrapper always
/// creates stdout.txt on a completed run).
///
/// Phase 34 (review finding 2): never follow symlinks. The run dir is a HOST
/// path, and a malicious generator (author-provided, runs sandboxed on
/// "Generate tests") can symlink its own stdout.txt capture the same way a
/// submission can — the raw `File::open` this guards FOLLOWED the symlink, and
/// by read-back the container is gone, so the target resolved against the
/// WORKER's filesystem view; the content would flow into the candidate subtask
/// inputs (which surface in the authoring form). A symlinked capture is
/// tampering: fail the seed with a clear reason. (The generator's *stderr*
/// read was already guarded — `read_text_file` → `read_capped`.) Pinned by
/// `read_bounded_text_refuses_symlinks`.
fn read_bounded_text(path: &std::path::Path, cap: u64) -> Result<Option<String>, JudgeError> {
    use std::io::Read;
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(JudgeError::Staging(format!(
                "refusing to read generator output {}: it is a symlink (tampering?)",
                path.display()
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Some(String::new())),
        Err(e) => return Err(JudgeError::Io(e)),
        Ok(_) => {}
    }
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Some(String::new())),
        Err(e) => return Err(JudgeError::Io(e)),
    };
    let mut buf = Vec::new();
    file.by_ref()
        .take(cap + 1)
        .read_to_end(&mut buf)
        .map_err(JudgeError::Io)?;
    if buf.len() as u64 > cap {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn trim_tail(tail: &str) -> String {
    tail.trim().chars().take(1000).collect()
}

// Persistence shapes (worker writes; the API reads) ------------------------------
//
// The snake_case shapes MUST stay in sync with the API's typed DTOs
// (apps/api/src/models.rs — GenerationResult / GenerationSeed /
// GenerationSolutionRun / GenerationCase / GenerationSummary); the schema
// contract test pins them.

#[derive(serde::Serialize)]
struct SolutionRunJson {
    solution_index: i32,
    language: Language,
    ok: bool,
    time_ms: Option<i32>,
    memory_kb: Option<i64>,
    reason: Option<String>,
}

#[derive(serde::Serialize)]
struct SeedJson {
    seed: i32,
    /// 'ok' | 'failed'.
    status: &'static str,
    reason: Option<String>,
    generator_exit_code: Option<i32>,
    input: Option<String>,
    expected_output: Option<String>,
    solutions: Vec<SolutionRunJson>,
}

#[derive(serde::Serialize)]
struct CaseJson {
    seed: i32,
    /// 'pass' | 'fail'.
    status: &'static str,
    reason: Option<String>,
    time_ms: Option<i32>,
    memory_kb: Option<i64>,
}

#[derive(serde::Serialize)]
struct SummaryJson {
    total: i32,
    passed: i32,
    failed: i32,
}

#[derive(serde::Serialize)]
struct ResultJson {
    candidate_count: i32,
    seeds: Vec<SeedJson>,
    cases: Option<Vec<CaseJson>>,
    summary: Option<SummaryJson>,
}

/// Build the typed result jsonb (the API's `GenerationResult` decodes
/// exactly these keys — pinned by the schema contract test). `summary` is
/// (total, passed, failed) — stress runs only.
fn build_result(
    candidate_count: i32,
    seeds: &[SeedOutcome],
    cases: Option<&[CaseOutcome]>,
    summary: Option<&(i32, i32, i32)>,
) -> serde_json::Value {
    let seeds_json: Vec<SeedJson> = seeds
        .iter()
        .map(|s| SeedJson {
            seed: s.seed,
            status: if s.ok { "ok" } else { "failed" },
            reason: s.reason.clone(),
            generator_exit_code: s.generator_exit_code,
            input: s.input.clone(),
            expected_output: s.expected_output.clone(),
            solutions: s
                .solutions
                .iter()
                .map(|r| SolutionRunJson {
                    solution_index: r.solution_index,
                    language: r.language,
                    ok: r.ok,
                    time_ms: r.time_ms,
                    memory_kb: r.memory_kb,
                    reason: r.reason.clone(),
                })
                .collect(),
        })
        .collect();
    let cases_json = cases.map(|cs| {
        cs.iter()
            .map(|c| CaseJson {
                seed: c.seed,
                status: if c.passed { "pass" } else { "fail" },
                reason: c.reason.clone(),
                time_ms: c.time_ms,
                memory_kb: c.memory_kb,
            })
            .collect::<Vec<_>>()
    });
    let summary_json = summary.map(|(total, passed, failed)| SummaryJson {
        total: *total,
        passed: *passed,
        failed: *failed,
    });
    serde_json::to_value(ResultJson {
        candidate_count,
        seeds: seeds_json,
        cases: cases_json,
        summary: summary_json,
    })
    .expect("result serializes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_json_matches_the_api_contract_keys() {
        let seeds = vec![
            SeedOutcome {
                seed: 0,
                ok: true,
                reason: None,
                generator_exit_code: Some(0),
                input: Some("1 2".into()),
                expected_output: Some("3".into()),
                solutions: vec![SolutionRun {
                    solution_index: 0,
                    language: Language::Python,
                    ok: true,
                    time_ms: Some(12),
                    memory_kb: Some(1024),
                    reason: None,
                }],
                transient: false,
            },
            SeedOutcome {
                seed: 1,
                ok: false,
                reason: Some("generator timed out after 10000 ms (budget 10000 ms)".into()),
                generator_exit_code: Some(-1),
                input: None,
                expected_output: None,
                solutions: vec![],
                transient: false,
            },
        ];
        let result = build_result(1, &seeds, None, None);
        assert_eq!(result["candidate_count"], 1);
        let seeds_json = result["seeds"].as_array().unwrap();
        assert_eq!(seeds_json.len(), 2);
        assert_eq!(seeds_json[0]["status"], "ok");
        assert_eq!(seeds_json[0]["input"], "1 2");
        assert_eq!(seeds_json[0]["expected_output"], "3");
        assert_eq!(seeds_json[0]["generator_exit_code"], 0);
        assert_eq!(seeds_json[0]["solutions"][0]["language"], "python");
        assert_eq!(seeds_json[0]["solutions"][0]["time_ms"], 12);
        assert_eq!(seeds_json[1]["status"], "failed");
        assert!(seeds_json[1]["reason"]
            .as_str()
            .unwrap()
            .contains("timed out"));
        assert!(seeds_json[1]["input"].is_null());
        // The generate shape carries no cases/summary.
        assert!(result["cases"].is_null());
        assert!(result["summary"].is_null());

        // The stress shape adds cases + summary.
        let cases = vec![CaseOutcome {
            seed: 0,
            passed: true,
            reason: None,
            time_ms: Some(9),
            memory_kb: Some(900),
        }];
        let summary = (1, 1, 0);
        let result = build_result(1, &seeds, Some(&cases), Some(&summary));
        assert_eq!(result["cases"][0]["status"], "pass");
        assert_eq!(result["summary"]["total"], 1);
        assert_eq!(result["summary"]["passed"], 1);
        assert_eq!(result["summary"]["failed"], 0);
    }

    #[test]
    fn synthetic_subtask_uses_the_generation_budget_and_stdin_io() {
        let record = synthetic_subtask(7, "hello");
        assert_eq!(record.position, 7);
        assert_eq!(record.input_text.as_deref(), Some("hello"));
        assert_eq!(record.expected_output.as_deref(), Some(""));
        assert_eq!(record.io_mode, None); // effective = the statement's (stdin)
        assert!(record.time_limit_ms >= 10_000);
        assert!(record.memory_limit_mb >= 2048);
        assert_eq!(record.comparison, crate::models::ComparisonType::Exact);
    }

    /// Phase 34 (review finding 2): `read_bounded_text` must REFUSE symlinks —
    /// a symlinked generator capture (stdout.txt) fails the seed cleanly
    /// instead of following the link to the worker's filesystem view (the
    /// content would flow into the candidate subtask inputs). A regular file
    /// reads; a missing file is Some("") (the wrapper always creates it).
    #[test]
    fn read_bounded_text_refuses_symlinks() {
        let dir = std::env::temp_dir().join(format!("prepass-gen-read-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        // A regular file reads.
        let real = dir.join("stdout.txt");
        std::fs::write(&real, b"42\n").unwrap();
        assert_eq!(
            read_bounded_text(&real, 1000).unwrap(),
            Some("42\n".to_string()),
            "a regular capture must read"
        );
        // A missing file ⇒ Some("") (the documented absent-file shape).
        let missing = dir.join("missing.txt");
        assert_eq!(
            read_bounded_text(&missing, 1000).unwrap(),
            Some(String::new()),
            "a missing capture is Some(\"\")"
        );

        #[cfg(unix)]
        {
            let host_root =
                std::env::temp_dir().join(format!("prepass-host-gen-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&host_root).unwrap();
            let decoy = host_root.join("secret.txt");
            std::fs::write(&decoy, b"SECRET\n").unwrap();
            let link = dir.join("linked.txt");
            std::os::unix::fs::symlink(&decoy, &link).unwrap();
            let err = read_bounded_text(&link, 1000).unwrap_err();
            assert!(
                matches!(err, JudgeError::Staging(_)),
                "a symlinked capture must fail the seed as Staging: {err:?}"
            );
            std::fs::remove_dir_all(&host_root).ok();
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
