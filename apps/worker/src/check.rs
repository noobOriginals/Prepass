//! Reference-solution checks (docs/PLAN.md §6 + Phase 20 validation).
//!
//! Runs each reference solution against ALL subtasks — the example included
//! (the spec is explicit: ALL — the example is part of the statement's
//! contract and a reference solution that cannot pass it is broken) — in
//! the sandbox. A solution passes only when every subtask comes back with
//! the `correct` verdict (output matched, nothing killed, memory within
//! limit).
//!
//! Two consumers share the pipeline:
//!
//!   * **Curation auto-check** (Phase 6, [`process_curation_check`]) —
//!     keyed by curation request; the outcome is recorded on the request
//!     and the statement (failure → rejected with detail).
//!   * **On-demand statement validation** (Phase 20,
//!     [`process_statement_validation`]) — keyed by statement; the outcome
//!     (including the per-subtask REFERENCE TIMINGS) is recorded on the
//!     `statement_validations` row the API created in `running`. A
//!     reference run slower than a subtask's time_target is recorded as
//!     `exceeds_time_target` — a WARNING signal even when the check passes
//!     (the time curve is a score curve, not a fairness failure — Phase 6
//!     semantics kept).
//!
//! The check is fail-closed: a solution that cannot compile fails (with the
//! compiler tail), a subtask that cannot be judged fails (with its reason).
//!
//! Hidden-data rule (Phase 20): the validation outcome contains reference-
//! solution timings/verdicts against the statement's own subtasks — data
//! the author authored (subtasks AND reference solutions). The validation
//! endpoints are owner-gated; no public surface reads the table.
//!
//! Phase 17: the subtasks loaded here (`db::load_check_statement` →
//! `load_subtask_records`) are filtered to `is_current = TRUE` — the check
//! runs against the subtasks that are current at CHECK time. Statements are
//! locked while a curation request is pending (the API rejects edits with a
//! 409), so the reviewed version and the checked version are the same; an
//! edit after a rejection is checked against the edited set on resubmission.
//! (An on-demand validation is NOT locked — it runs against the current
//! set whenever the author triggers it.)

use std::sync::Arc;

use uuid::Uuid;

use crate::config::WorkerConfig;
use crate::db::{self, CheckStatementRecord};
use crate::models::{Language, SubtaskRecord, SubtaskVerdict};
use crate::runner::{create_run_staging, execute_subtask, prepare_and_compile, JudgeError, RunCtx};

// Provenance ---------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    #[error("curation request not found")]
    RequestNotFound,
    /// Context-neutral (Phase 20 review): both check consumers can hit it —
    /// the curation auto-check (the request's statement) and the on-demand
    /// validation (the validated statement).
    #[error("statement not found")]
    StatementNotFound,
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("judging error: {0}")]
    Judge(#[from] JudgeError),
}

impl CheckError {
    /// Phase 11 retry classification — mirrors [`JudgeError::is_transient`]:
    /// database blips and sandbox/IO failures are transient (requeue until
    /// the attempts are exhausted, then reject the request with
    /// "auto-check could not complete"); a missing request/statement is
    /// permanent (retrying cannot conjure the row back).
    pub fn is_transient(&self) -> bool {
        match self {
            CheckError::RequestNotFound | CheckError::StatementNotFound => false,
            CheckError::Db(e) => !matches!(e, sqlx::Error::RowNotFound),
            CheckError::Judge(e) => e.is_transient(),
        }
    }
}

// Outcome -------------------------------------------------------------------

/// One subtask the solution failed.
#[derive(Debug, Clone)]
pub struct SolutionFailure {
    pub position: i32,
    pub is_example: bool,
    pub verdict: SubtaskVerdict,
    pub diff_summary: Option<String>,
}

/// One (reference solution × subtask) execution — the validation record.
/// `diff_summary` feeds the structured failure detail; `exceeds_time_target`
/// is the Phase 20 WARNING signal (the reference ran slower than the
/// subtask's time target — recorded even when the verdict is `correct`).
#[derive(Debug, Clone)]
pub struct SolutionSubtaskRun {
    pub position: i32,
    pub is_example: bool,
    pub verdict: SubtaskVerdict,
    pub time_ms: Option<i32>,
    pub memory_kb: Option<i64>,
    pub exceeds_time_target: bool,
    pub diff_summary: Option<String>,
}

/// The result of checking one reference solution.
#[derive(Debug, Clone)]
pub struct SolutionCheckOutcome {
    pub solution_index: usize,
    pub language: Language,
    pub ok: bool,
    pub failures: Vec<SolutionFailure>,
    /// Every subtask's execution for this solution (Phase 20 — the curation
    /// path ignores it; the validation path persists it).
    pub runs: Vec<SolutionSubtaskRun>,
}

/// The full auto-check outcome.
#[derive(Debug, Clone)]
pub struct CurationCheckOutcome {
    /// true iff every solution passed every subtask.
    pub passed: bool,
    /// One flattened, human-readable block (empty on success). Shown to the
    /// author and curator — never to the public.
    pub detail: String,
    pub solutions: Vec<SolutionCheckOutcome>,
}

/// What the check ran against — the curation auto-check is keyed by request
/// id; the on-demand validation (Phase 20) carries BOTH ids:
///
///   * `statement_id` seeds the CONTAINER names — deterministic per
///     statement, so a recovering worker's `rm -f` still clears a dead
///     worker's orphan container from an earlier validation of the same
///     statement (the Phase 11 cleanup contract);
///   * `row_id` (the `statement_validations` row) seeds the STAGING dirs —
///     unique per validation RUN. The attempt suffix alone is NOT enough
///     here: a re-validation starts a FRESH row at attempt 1, so a crashed
///     attempt's leftover files (stale files-mode inputs/outputs) could
///     otherwise be inherited by a later validation of the same statement.
#[derive(Debug, Clone, Copy)]
enum CheckKind {
    Curation(uuid::Uuid),
    Validation {
        statement_id: uuid::Uuid,
        row_id: uuid::Uuid,
    },
}

impl CheckKind {
    fn staging_prefix(&self) -> String {
        match self {
            CheckKind::Curation(id) => format!("prepass-curation-check-{id}"),
            CheckKind::Validation { row_id, .. } => format!("prepass-validation-{row_id}"),
        }
    }

    fn name_seed(&self) -> uuid::Uuid {
        match self {
            CheckKind::Curation(id)
            | CheckKind::Validation {
                statement_id: id, ..
            } => *id,
        }
    }
}

// Main ----------------------------------------------------------------------

/// Run the curation auto-check for a pending request and persist the outcome
/// (failure → request rejected + statement back to `rejected`; success →
/// request stays `pending`, statement stays `pending`).
///
/// `attempt` is the Phase 11 processing-attempt number (1-based); it only
/// suffixes the staging dir names, so a retried check never inherits files a
/// crashed attempt left behind.
pub async fn process_curation_check(
    pool: &sqlx::PgPool,
    config: &Arc<WorkerConfig>,
    request_id: Uuid,
    attempt: u32,
) -> Result<CurationCheckOutcome, CheckError> {
    let request = db::load_curation_request(pool, request_id)
        .await?
        .ok_or(CheckError::RequestNotFound)?;

    let (statement, subtasks) = db::load_check_statement(pool, request.statement_id)
        .await?
        .ok_or(CheckError::StatementNotFound)?;

    let outcome = run_reference_solutions(
        config,
        CheckKind::Curation(request_id),
        attempt,
        &statement,
        &subtasks,
    )
    .await?;

    // Persist before returning — the request must reflect the outcome even
    // if the caller ignores it.
    db::finalize_curation_check(pool, request_id, outcome.passed, &outcome.detail).await?;

    Ok(outcome)
}

/// The persisted outcome of an on-demand validation (Phase 20) — the typed
/// jsonb payloads the API decodes (snake_case shapes pinned by the schema
/// contract test).
#[derive(Debug, Clone)]
pub struct ValidationRunOutcome {
    pub passed: bool,
    /// `{"failures": [...], "reason": null}` — structured failure detail.
    pub detail: serde_json::Value,
    /// `[{position, is_example, results: [...]}]` — per-subtask reference
    /// timings + verdicts.
    pub per_subtask: serde_json::Value,
}

/// Run an on-demand statement validation (Phase 20): every reference
/// solution against ALL subtasks (the example included — the spec is
/// explicit), recording the per-subtask reference timings on the
/// `statement_validations` row the API created in `running`.
///
/// FINALIZE-OWN-ROW (Phase 20 review): `row_id` comes from the job payload
/// — the job finalizes ITS OWN row, never "the newest running row of the
/// statement". A requeued/recovered job (recovery preserves the payload +
/// attempt) therefore finalizes its own row even if the startup reaper
/// errored it first (error → real-results overwrite — a worker crash
/// mid-validation no longer loses the run), and a stale job can never
/// clobber the author's NEWER validation row.
///
/// The row always reaches a terminal state here (passed/failed) — the
/// queue's failure paths (exhausted attempts, lost job) drive the `error`
/// state via [`db::fail_validation_row`], so a lost validation job fails
/// the row with a reason, never a crash.
pub async fn process_statement_validation(
    pool: &sqlx::PgPool,
    config: &Arc<WorkerConfig>,
    statement_id: Uuid,
    row_id: Uuid,
    attempt: u32,
) -> Result<ValidationRunOutcome, CheckError> {
    let (statement, subtasks) = db::load_check_statement(pool, statement_id)
        .await?
        .ok_or(CheckError::StatementNotFound)?;

    if statement.reference_solutions.is_empty() {
        // Defensive — the API refuses to enqueue without solutions (and a
        // 409 guards a second running validation) — but fail closed with a
        // terminal row instead of leaving it running forever.
        let detail = serde_json::json!({
            "failures": [],
            "reason": "no reference solutions provided",
        });
        db::finalize_statement_validation(pool, row_id, false, &detail, &serde_json::json!([]))
            .await?;
        return Ok(ValidationRunOutcome {
            passed: false,
            detail,
            per_subtask: serde_json::json!([]),
        });
    }

    let outcome = run_reference_solutions(
        config,
        CheckKind::Validation {
            statement_id,
            row_id,
        },
        attempt,
        &statement,
        &subtasks,
    )
    .await?;

    let detail = build_validation_detail(&outcome);
    let per_subtask = build_validation_per_subtask(&outcome, &subtasks);

    // Persist before returning — the row must reflect the outcome even if
    // the caller ignores it (the curation path's stance). Own row, no
    // status guard (see the fn docs — the reaper-error overwrite is the
    // point).
    db::finalize_statement_validation(pool, row_id, outcome.passed, &detail, &per_subtask).await?;

    Ok(ValidationRunOutcome {
        passed: outcome.passed,
        detail,
        per_subtask,
    })
}

/// Check every reference solution against every subtask.
async fn run_reference_solutions(
    config: &Arc<WorkerConfig>,
    kind: CheckKind,
    attempt: u32,
    statement: &CheckStatementRecord,
    subtasks: &[SubtaskRecord],
) -> Result<CurationCheckOutcome, CheckError> {
    let mut solutions = Vec::new();

    if statement.reference_solutions.is_empty() {
        // Cannot happen — enforced at submission time (curation) and at
        // enqueue time (validation) — but fail closed.
        solutions.push(SolutionCheckOutcome {
            solution_index: 0,
            language: statement.language,
            ok: false,
            failures: vec![SolutionFailure {
                position: 0,
                is_example: false,
                verdict: SubtaskVerdict::CompileError,
                diff_summary: Some("no reference solutions provided".to_string()),
            }],
            runs: Vec::new(),
        });
        return Ok(CurationCheckOutcome {
            passed: false,
            detail: "no reference solutions provided".to_string(),
            solutions,
        });
    }

    for (i, solution) in statement.reference_solutions.iter().enumerate() {
        let outcome = run_one_solution(
            config,
            kind,
            attempt,
            i,
            &solution.source,
            statement,
            subtasks,
        )
        .await?;
        solutions.push(outcome);
    }

    let passed = solutions.iter().all(|o| o.ok);
    let detail = format_detail(&solutions);

    Ok(CurationCheckOutcome {
        passed,
        detail,
        solutions,
    })
}

/// Run one reference solution against all subtasks. Every solution runs
/// through the STATEMENT's language pipeline (the Phase 6 auto-check
/// contract — the quality lint rejects solutions whose language differs,
/// so the two never disagree on what a solution "is").
async fn run_one_solution(
    config: &Arc<WorkerConfig>,
    kind: CheckKind,
    attempt: u32,
    index: usize,
    source: &str,
    statement: &CheckStatementRecord,
    subtasks: &[SubtaskRecord],
) -> Result<SolutionCheckOutcome, CheckError> {
    // Attempt-suffixed staging dir — a retried check must never inherit
    // files a crashed attempt left behind (Phase 11). The validation kind
    // additionally keys the dir by the validation ROW (unique per run —
    // a re-validation restarts at attempt 1 on a fresh row; see CheckKind).
    let staging = create_run_staging(
        config,
        &format!("{}-solution-{index}-a{attempt}", kind.staging_prefix()),
    )?;

    // The container-name seed — the STATEMENT id for validations (the row
    // id would defeat the orphan-container cleanup: a recovering worker's
    // `rm -f` relies on the name being deterministic per statement).
    let name_seed = kind.name_seed();

    let (prepared, compile_failure) =
        prepare_and_compile(config, &staging, statement.language, source, name_seed).await?;

    if let Some(tail) = compile_failure {
        let reason = format!("compilation failed: {}", trim_reason(&tail));
        let failures = subtasks
            .iter()
            .map(|st| SolutionFailure {
                position: st.position,
                is_example: st.is_example,
                verdict: SubtaskVerdict::CompileError,
                diff_summary: Some(reason.clone()),
            })
            .collect();
        // The validation record mirrors the failure: one run per subtask,
        // compile_error, no timing (the run never executed).
        let runs = subtasks
            .iter()
            .map(|st| SolutionSubtaskRun {
                position: st.position,
                is_example: st.is_example,
                verdict: SubtaskVerdict::CompileError,
                time_ms: None,
                memory_kb: None,
                exceeds_time_target: false,
                diff_summary: Some(reason.clone()),
            })
            .collect();
        return Ok(SolutionCheckOutcome {
            solution_index: index,
            language: statement.language,
            ok: false,
            failures,
            runs,
        });
    }

    let ctx = RunCtx {
        config,
        staging: &staging,
        name_seed,
        // R-phase 1: the payload is handed to every per-subtask run dir
        // through guarded writes (per-run isolation).
        payload: &prepared.payload,
    };

    let mut failures = Vec::new();
    let mut runs = Vec::new();
    for st in subtasks {
        let effective_io = st.effective_io_mode(statement.io_mode);
        let outcome = execute_subtask(
            &ctx,
            st,
            effective_io,
            statement.language,
            prepared.java_class.as_deref(),
        )
        .await?;
        if outcome.verdict != SubtaskVerdict::Correct {
            failures.push(SolutionFailure {
                position: st.position,
                is_example: st.is_example,
                verdict: outcome.verdict,
                diff_summary: outcome.diff_summary.clone(),
            });
        }
        // Phase 20 warning signal: the reference ran slower than the
        // subtask's time target (recorded even on `correct` — the time
        // curve is a score curve, not a fairness failure).
        let exceeds_time_target = outcome
            .time_ms
            .map(|t| t as i64 > st.time_target_ms as i64)
            .unwrap_or(false);
        runs.push(SolutionSubtaskRun {
            position: st.position,
            is_example: st.is_example,
            verdict: outcome.verdict,
            time_ms: outcome.time_ms,
            memory_kb: outcome.memory_kb,
            exceeds_time_target,
            diff_summary: outcome.diff_summary,
        });
    }

    Ok(SolutionCheckOutcome {
        solution_index: index,
        language: statement.language,
        ok: failures.is_empty(),
        failures,
        runs,
    })
}

// Validation persistence shapes (Phase 20) ----------------------------------
//
// The worker writes; the API reads (typed DTOs in apps/api/src/models.rs —
// ValidationDetail / ValidationSubtaskResult / ValidationSolutionRun). The
// snake_case shapes MUST stay in sync; the schema contract test pins them.

#[derive(serde::Serialize)]
struct FailureJson {
    solution_index: i32,
    language: Language,
    position: i32,
    is_example: bool,
    verdict: SubtaskVerdict,
    reason: Option<String>,
}

#[derive(serde::Serialize)]
struct DetailJson {
    failures: Vec<FailureJson>,
    reason: Option<String>,
}

#[derive(serde::Serialize)]
struct SolutionRunJson {
    solution_index: i32,
    language: Language,
    verdict: SubtaskVerdict,
    time_ms: Option<i32>,
    memory_kb: Option<i64>,
    exceeds_time_target: bool,
}

#[derive(serde::Serialize)]
struct SubtaskResultJson {
    position: i32,
    is_example: bool,
    /// The subtask's time target AT VALIDATION TIME — the comparison basis
    /// for `exceeds_time_target` (the author's own data; recorded so the
    /// result stays correct even if the statement is edited later).
    time_target_ms: i32,
    results: Vec<SolutionRunJson>,
}

/// The structured failure detail: one entry per failed (solution ×
/// subtask) run — which subtask, which solution, why.
fn build_validation_detail(outcome: &CurationCheckOutcome) -> serde_json::Value {
    let failures: Vec<FailureJson> = outcome
        .solutions
        .iter()
        .flat_map(|sol| {
            sol.runs
                .iter()
                .filter(|r| r.verdict != SubtaskVerdict::Correct)
                .map(move |r| FailureJson {
                    solution_index: sol.solution_index as i32,
                    language: sol.language,
                    position: r.position,
                    is_example: r.is_example,
                    verdict: r.verdict,
                    reason: r.diff_summary.clone(),
                })
        })
        .collect();
    serde_json::to_value(DetailJson {
        failures,
        reason: None,
    })
    .expect("detail serializes")
}

/// The per-subtask reference timings: one entry per subtask (position
/// order), one result per reference solution (solution order).
fn build_validation_per_subtask(
    outcome: &CurationCheckOutcome,
    subtasks: &[SubtaskRecord],
) -> serde_json::Value {
    let entries: Vec<SubtaskResultJson> = subtasks
        .iter()
        .map(|st| {
            let results: Vec<SolutionRunJson> = outcome
                .solutions
                .iter()
                .flat_map(|sol| {
                    sol.runs
                        .iter()
                        .filter(|r| r.position == st.position)
                        .map(|r| SolutionRunJson {
                            solution_index: sol.solution_index as i32,
                            language: sol.language,
                            verdict: r.verdict,
                            time_ms: r.time_ms,
                            memory_kb: r.memory_kb,
                            exceeds_time_target: r.exceeds_time_target,
                        })
                })
                .collect();
            SubtaskResultJson {
                position: st.position,
                is_example: st.is_example,
                time_target_ms: st.time_target_ms,
                results,
            }
        })
        .collect();
    serde_json::to_value(entries).expect("per_subtask serializes")
}

// Detail formatting (pure) --------------------------------------------------

/// One line per failing subtask, one block per solution. Capped so a
/// pathological statement cannot flood the request note.
fn format_detail(solutions: &[SolutionCheckOutcome]) -> String {
    let mut lines = Vec::new();
    for o in solutions {
        if o.failures.is_empty() {
            continue;
        }
        lines.push(format!(
            "reference solution #{} ({}):",
            o.solution_index + 1,
            o.language
        ));
        for f in &o.failures {
            let kind = if f.is_example { "example" } else { "hidden" };
            let mut line = format!("  subtask {} ({}): {}", f.position, kind, f.verdict);
            if let Some(d) = f.diff_summary.as_deref() {
                let d = d.trim();
                if !d.is_empty() {
                    line.push_str(" — ");
                    line.push_str(d);
                }
            }
            lines.push(line);
        }
    }
    lines.join("\n").chars().take(2000).collect()
}

fn trim_reason(tail: &str) -> String {
    let trimmed = tail.trim();
    if trimmed.is_empty() {
        "unknown error".to_string()
    } else {
        trimmed.chars().take(1000).collect()
    }
}

// Tests ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(failures: Vec<SolutionFailure>) -> SolutionCheckOutcome {
        SolutionCheckOutcome {
            solution_index: 0,
            language: Language::Python,
            ok: failures.is_empty(),
            failures,
            runs: Vec::new(),
        }
    }

    #[test]
    fn detail_is_empty_when_all_pass() {
        let outcomes = vec![outcome(vec![])];
        assert_eq!(format_detail(&outcomes), "");
    }

    #[test]
    fn detail_lists_each_failure_with_position_and_verdict() {
        let outcomes = vec![SolutionCheckOutcome {
            solution_index: 0,
            language: Language::Python,
            ok: false,
            failures: vec![
                SolutionFailure {
                    position: 2,
                    is_example: false,
                    verdict: SubtaskVerdict::WrongAnswer,
                    diff_summary: Some("output mismatch".to_string()),
                },
                SolutionFailure {
                    position: 0,
                    is_example: true,
                    verdict: SubtaskVerdict::TimeLimitExceeded,
                    diff_summary: None,
                },
            ],
            runs: Vec::new(),
        }];
        let detail = format_detail(&outcomes);
        assert!(detail.contains("reference solution #1 (python)"));
        assert!(detail.contains("subtask 2 (hidden): wrong_answer — output mismatch"));
        assert!(detail.contains("subtask 0 (example): time_limit_exceeded"));
    }

    #[test]
    fn multiple_solutions_are_listed() {
        let outcomes = vec![
            outcome(vec![SolutionFailure {
                position: 1,
                is_example: false,
                verdict: SubtaskVerdict::Crash,
                diff_summary: None,
            }]),
            SolutionCheckOutcome {
                solution_index: 1,
                language: Language::Cpp,
                ok: false,
                failures: vec![SolutionFailure {
                    position: 1,
                    is_example: false,
                    verdict: SubtaskVerdict::CompileError,
                    diff_summary: Some("compilation failed: g++: error".to_string()),
                }],
                runs: Vec::new(),
            },
        ];
        let detail = format_detail(&outcomes);
        assert!(detail.contains("reference solution #1 (python)"));
        assert!(detail.contains("reference solution #2 (cpp)"));
        assert!(detail.contains("compilation failed: g++: error"));
    }

    fn subtask_record(position: i32, is_example: bool, time_target_ms: i32) -> SubtaskRecord {
        SubtaskRecord {
            id: uuid::Uuid::nil(),
            statement_id: uuid::Uuid::nil(),
            position,
            weight: 1.0,
            is_example,
            hidden: !is_example,
            io_mode: None,
            input_text: Some("in".to_string()),
            input_files: None,
            expected_output: Some("out".to_string()),
            expected_files: None,
            time_target_ms,
            time_limit_ms: 5000,
            memory_limit_mb: 256,
            comparison: crate::models::ComparisonType::Exact,
            tolerance: None,
            evaluator_source: None,
            evaluator_args: None,
        }
    }

    fn run(
        position: i32,
        is_example: bool,
        verdict: SubtaskVerdict,
        time_ms: Option<i32>,
        exceeds: bool,
    ) -> SolutionSubtaskRun {
        SolutionSubtaskRun {
            position,
            is_example,
            verdict,
            time_ms,
            memory_kb: Some(1024),
            exceeds_time_target: exceeds,
            diff_summary: if verdict == SubtaskVerdict::Correct {
                None
            } else {
                Some("output mismatch (expected 3 bytes, got 5)".to_string())
            },
        }
    }

    #[test]
    fn validation_detail_lists_failed_runs_with_solution_and_subtask() {
        let outcome = CurationCheckOutcome {
            passed: false,
            detail: String::new(),
            solutions: vec![
                SolutionCheckOutcome {
                    solution_index: 0,
                    language: Language::Python,
                    ok: false,
                    failures: Vec::new(),
                    runs: vec![
                        run(0, true, SubtaskVerdict::Correct, Some(40), false),
                        run(1, false, SubtaskVerdict::WrongAnswer, Some(30), false),
                    ],
                },
                SolutionCheckOutcome {
                    solution_index: 1,
                    language: Language::Python,
                    ok: true,
                    failures: Vec::new(),
                    runs: vec![
                        run(0, true, SubtaskVerdict::Correct, Some(41), false),
                        run(1, false, SubtaskVerdict::Correct, Some(31), false),
                    ],
                },
            ],
        };
        let detail = build_validation_detail(&outcome);
        let failures = detail["failures"].as_array().unwrap();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0]["solution_index"], 0);
        assert_eq!(failures[0]["language"], "python");
        assert_eq!(failures[0]["position"], 1);
        assert_eq!(failures[0]["is_example"], false);
        assert_eq!(failures[0]["verdict"], "wrong_answer");
        assert!(failures[0]["reason"]
            .as_str()
            .unwrap()
            .contains("output mismatch"));
        // The check-completed shape carries no error reason.
        assert!(detail["reason"].is_null());
    }

    #[test]
    fn validation_per_subtask_records_timings_and_target_warnings() {
        let subtasks = vec![subtask_record(0, true, 100), subtask_record(1, false, 100)];
        let outcome = CurationCheckOutcome {
            passed: true,
            detail: String::new(),
            solutions: vec![SolutionCheckOutcome {
                solution_index: 0,
                language: Language::Python,
                ok: true,
                failures: Vec::new(),
                runs: vec![
                    // Correct but SLOWER than the 100 ms target → the
                    // Phase 20 warning signal (the check still passes).
                    run(0, true, SubtaskVerdict::Correct, Some(350), true),
                    run(1, false, SubtaskVerdict::Correct, Some(40), false),
                ],
            }],
        };
        let per_subtask = build_validation_per_subtask(&outcome, &subtasks);
        let entries = per_subtask.as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["position"], 0);
        assert_eq!(entries[0]["is_example"], true);
        // The target is recorded at validation time (the comparison basis).
        assert_eq!(entries[0]["time_target_ms"], 100);
        let results = entries[0]["results"].as_array().unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["solution_index"], 0);
        assert_eq!(results[0]["time_ms"], 350);
        assert_eq!(results[0]["exceeds_time_target"], true);
        assert_eq!(entries[1]["results"][0]["exceeds_time_target"], false);
        // The jsonb contract keys (the API DTO decodes exactly these).
        assert!(results[0].get("verdict").is_some());
        assert!(results[0].get("memory_kb").is_some());
    }

    #[test]
    fn detail_is_capped_at_2000_chars() {
        let big = "x".repeat(5000);
        let outcomes = vec![SolutionCheckOutcome {
            solution_index: 0,
            language: Language::Python,
            ok: false,
            failures: vec![SolutionFailure {
                position: 1,
                is_example: false,
                verdict: SubtaskVerdict::WrongAnswer,
                diff_summary: Some(big),
            }],
            runs: Vec::new(),
        }];
        let detail = format_detail(&outcomes);
        assert!(detail.chars().count() <= 2000);
    }
}
