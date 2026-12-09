//! Curation auto-check (docs/PLAN.md §6).
//!
//! Runs each reference solution against ALL subtasks — the example included —
//! in the sandbox. A solution passes only when every subtask comes back with
//! the `correct` verdict (output matched, nothing killed, memory within
//! limit). No rows are persisted — the caller (queue worker) records the
//! outcome on the curation request and the statement.
//!
//! The check is fail-closed: a solution that cannot compile fails (with the
//! compiler tail), a subtask that cannot be judged fails (with its reason).
//!
//! Phase 17: the subtasks loaded here (`db::load_check_statement` →
//! `load_subtask_records`) are filtered to `is_current = TRUE` — the check
//! runs against the subtasks that are current at CHECK time. Statements are
//! locked while a curation request is pending (the API rejects edits with a
//! 409), so the reviewed version and the checked version are the same; an
//! edit after a rejection is checked against the edited set on resubmission.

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
    #[error("statement not found for curation request")]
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

/// The result of checking one reference solution.
#[derive(Debug, Clone)]
pub struct SolutionCheckOutcome {
    pub solution_index: usize,
    pub language: Language,
    pub ok: bool,
    pub failures: Vec<SolutionFailure>,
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

    let outcome =
        run_reference_solutions(config, request_id, attempt, &statement, &subtasks).await?;

    // Persist before returning — the request must reflect the outcome even
    // if the caller ignores it.
    db::finalize_curation_check(pool, request_id, outcome.passed, &outcome.detail).await?;

    Ok(outcome)
}

/// Check every reference solution against every subtask.
async fn run_reference_solutions(
    config: &Arc<WorkerConfig>,
    request_id: Uuid,
    attempt: u32,
    statement: &CheckStatementRecord,
    subtasks: &[SubtaskRecord],
) -> Result<CurationCheckOutcome, CheckError> {
    let mut solutions = Vec::new();

    if statement.reference_solutions.is_empty() {
        // Cannot happen — enforced at submission time — but fail closed.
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
            request_id,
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

/// Run one reference solution against all subtasks.
async fn run_one_solution(
    config: &Arc<WorkerConfig>,
    request_id: Uuid,
    attempt: u32,
    index: usize,
    source: &str,
    statement: &CheckStatementRecord,
    subtasks: &[SubtaskRecord],
) -> Result<SolutionCheckOutcome, CheckError> {
    // Attempt-suffixed staging dir — a retried check must never inherit
    // files a crashed attempt left behind (Phase 11).
    let staging = create_run_staging(
        config,
        &format!("prepass-curation-check-{request_id}-solution-{index}-a{attempt}"),
    )?;

    let (prepared, compile_failure) =
        prepare_and_compile(config, &staging, statement.language, source, request_id).await?;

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
        return Ok(SolutionCheckOutcome {
            solution_index: index,
            language: statement.language,
            ok: false,
            failures,
        });
    }

    let ctx = RunCtx {
        config,
        staging: &staging,
        name_seed: request_id,
    };

    let mut failures = Vec::new();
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
                diff_summary: outcome.diff_summary,
            });
        }
    }

    Ok(SolutionCheckOutcome {
        solution_index: index,
        language: statement.language,
        ok: failures.is_empty(),
        failures,
    })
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
            },
        ];
        let detail = format_detail(&outcomes);
        assert!(detail.contains("reference solution #1 (python)"));
        assert!(detail.contains("reference solution #2 (cpp)"));
        assert!(detail.contains("compilation failed: g++: error"));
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
        }];
        let detail = format_detail(&outcomes);
        assert!(detail.chars().count() <= 2000);
    }
}
