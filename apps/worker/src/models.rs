//! Domain models used by the worker. These mirror the API's shapes
//! (docs/PLAN.md §3); the fields are re-defined locally so the worker does
//! not depend on the API crate. If the domain model grows, both crates
//! should move to a shared crate.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Languages supported by the judge (docs/PLAN.md §1; Rust/C/Go added in
/// Phase 12). The judging pipeline per language lives in the data-driven
/// registry (`crate::languages`); the enum here mirrors the Postgres
/// `language` type (migrations/0001 + 0006) and the API's enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "language", rename_all = "lowercase")]
pub enum Language {
    Python,
    Cpp,
    Java,
    Rust,
    C,
    Go,
}

impl Language {
    pub fn as_str(&self) -> &'static str {
        match self {
            Language::Python => "python",
            Language::Cpp => "cpp",
            Language::Java => "java",
            Language::Rust => "rust",
            Language::C => "c",
            Language::Go => "go",
        }
    }
}

impl std::fmt::Display for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "io_mode", rename_all = "lowercase")]
pub enum IoMode {
    Stdin,
    Files,
    Both,
}

impl IoMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            IoMode::Stdin => "stdin",
            IoMode::Files => "files",
            IoMode::Both => "both",
        }
    }
}

impl std::fmt::Display for IoMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "comparison_type", rename_all = "snake_case")]
pub enum ComparisonType {
    Exact,
    NumericTolerance,
    UnorderedLines,
    FileDiff,
    CustomEvaluator,
}

impl ComparisonType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ComparisonType::Exact => "exact",
            ComparisonType::NumericTolerance => "numeric_tolerance",
            ComparisonType::UnorderedLines => "unordered_lines",
            ComparisonType::FileDiff => "file_diff",
            ComparisonType::CustomEvaluator => "custom_evaluator",
        }
    }
}

impl std::fmt::Display for ComparisonType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "submission_status", rename_all = "lowercase")]
pub enum SubmissionStatus {
    Queued,
    Compiling,
    Running,
    Scored,
    Failed,
}

/// A single file entry for file-based I/O (same shape as the API DTO).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FileEntry {
    pub path: String,
    /// base64-encoded content.
    pub content_b64: String,
}

/// Job-type discriminator (Phase 20). The API sets it explicitly on NEW
/// job shapes; LEGACY payloads (pre-Phase-20 producers — the API's
/// submission/curation enqueues) carry NO `job_type` and default to the
/// id-field dispatch ([`JobPayload::dispatch`]: submission_id ⇒ submission,
/// curation_request_id ⇒ curation check). Field-additive only: existing
/// submission/curation payload bytes are unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobType {
    Submission,
    CurationCheck,
    ValidateStatement,
    /// Phase 23: a test-generator run (candidate subtasks or stress report).
    GenerateStatementTests,
}

/// What a claimed payload actually is — the dispatch result. `Malformed`
/// covers an unknown/inconsistent (type, id) combination: the job is
/// discarded with a warning and acked (it can never be processed safely).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobDispatch {
    Submission(Uuid),
    CurationCheck(Uuid),
    /// Phase 20: both ids — the statement to check AND the
    /// `statement_validations` row to finalize (the job's OWN row).
    Validation {
        statement_id: Uuid,
        row_id: Uuid,
    },
    /// Phase 23: both ids — the statement to generate for AND the
    /// `statement_generations` row to finalize (the job's OWN row). The
    /// row carries the kind (generate/stress), the seed count and the
    /// stress solution index — the payload stays id-only (the Phase 20
    /// contract).
    Generation {
        statement_id: Uuid,
        row_id: Uuid,
    },
    Malformed,
}

/// Job payload passed on the Redis queue. Exactly one id group is set:
///
///   * `submission_id` — a user upload to judge (Phase 4);
///   * `curation_request_id` — the curation auto-check for a pending
///     request (Phase 6);
///   * `validate_statement_id` + `validate_row_id` — an on-demand statement
///     validation (Phase 20: reference solutions vs ALL subtasks, no
///     curation request; the outcome lands in `statement_validations`).
///     BOTH ids are REQUIRED on the validation shape (no compat fallback —
///     validation jobs are brand-new this phase, so no legacy validation
///     payloads exist in the wild): the statement id says WHAT to check,
///     the row id says WHICH `statement_validations` row to finalize. A
///     requeued/recovered job therefore finalizes ITS OWN row — even if the
///     startup reaper errored it first (error → real result overwrite) —
///     and a stale job can never finalize a newer validation's row.
///   * `generate_statement_id` + `generate_row_id` — a test-generator run
///     (Phase 23: the generator per seed in the sandbox + expected outputs
///     via the reference solutions; candidates or the stress report land in
///     `statement_generations`). Same both-ids/finalize-own-row contract —
///     BOTH ids REQUIRED, no compat fallback (brand-new shape).
///
/// `job_type` (Phase 20) is the discriminator for the new shape; legacy
/// payloads omit it and dispatch on the id fields (see [`JobDispatch`]).
///
/// `attempt` (Phase 11) is the 1-based processing-attempt counter carried by
/// requeued jobs; a MISSING value means 1 — backward compatible with
/// pre-Phase-11 producers (the API enqueues without it). Serialization is
/// byte-stable by construction: serde_json emits struct fields in declaration
/// order and `None` fields are skipped, so the worker can requeue a canonical
/// payload and ack with the exact bytes it popped (LREM is byte-exact).
/// Legacy submission/curation payloads serialize byte-identically to before
/// (job_type is None → skipped).
///
/// NOTE: a pre-Phase-20 worker would reject the `job_type`/
/// `validate_statement_id`/`validate_row_id` fields (deny_unknown_fields)
/// and discard the job — do not mix worker revisions across a deploy (same
/// caveat as the Phase 6/11 payload extensions). The SAME mechanism applies
/// to the Phase 23 `generate_statement_id`/`generate_row_id` fields: a
/// pre-Phase-23 worker rejects a generation payload (and a pre-Phase-20
/// worker rejects the Phase 20 validation fields) — the worker revision on
/// both sides of a deploy must know every job type in flight.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobPayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_type: Option<JobType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submission_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curation_request_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validate_statement_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validate_row_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generate_statement_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generate_row_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
}

impl JobPayload {
    /// A submission job at the given attempt (1-based). Serializes
    /// byte-identically to the pre-Phase-20 shape (no job_type).
    pub fn submission(submission_id: Uuid, attempt: u32) -> Self {
        Self {
            job_type: None,
            submission_id: Some(submission_id),
            curation_request_id: None,
            validate_statement_id: None,
            validate_row_id: None,
            generate_statement_id: None,
            generate_row_id: None,
            attempt: Some(attempt.max(1)),
        }
    }

    /// A curation auto-check job at the given attempt (1-based). Serializes
    /// byte-identically to the pre-Phase-20 shape (no job_type).
    pub fn curation(request_id: Uuid, attempt: u32) -> Self {
        Self {
            job_type: None,
            submission_id: None,
            curation_request_id: Some(request_id),
            validate_statement_id: None,
            validate_row_id: None,
            generate_statement_id: None,
            generate_row_id: None,
            attempt: Some(attempt.max(1)),
        }
    }

    /// An on-demand statement-validation job at the given attempt
    /// (1-based) — the Phase 20 shape (explicit job_type discriminator +
    /// BOTH ids: the statement to check and the validation row to
    /// finalize).
    pub fn validation(statement_id: Uuid, row_id: Uuid, attempt: u32) -> Self {
        Self {
            job_type: Some(JobType::ValidateStatement),
            submission_id: None,
            curation_request_id: None,
            validate_statement_id: Some(statement_id),
            validate_row_id: Some(row_id),
            generate_statement_id: None,
            generate_row_id: None,
            attempt: Some(attempt.max(1)),
        }
    }

    /// A test-generator run at the given attempt (1-based) — the Phase 23
    /// shape (explicit job_type discriminator + BOTH ids: the statement to
    /// generate for and the `statement_generations` row to finalize). The
    /// row carries the kind (generate/stress), the seed count and the
    /// stress solution index — the payload stays id-only.
    pub fn generation(statement_id: Uuid, row_id: Uuid, attempt: u32) -> Self {
        Self {
            job_type: Some(JobType::GenerateStatementTests),
            submission_id: None,
            curation_request_id: None,
            validate_statement_id: None,
            validate_row_id: None,
            generate_statement_id: Some(statement_id),
            generate_row_id: Some(row_id),
            attempt: Some(attempt.max(1)),
        }
    }

    /// The attempt this payload represents (missing ⇒ 1, the backward-
    /// compatible default for producers that predate the processing list).
    pub fn attempt_no(&self) -> u32 {
        self.attempt.unwrap_or(1).max(1)
    }

    /// The dispatch matrix (Phase 20):
    ///
    ///   * `job_type = validate_statement` + BOTH `validate_statement_id`
    ///     and `validate_row_id` → Validation (the API's shape; both ids
    ///     are REQUIRED — a validation job with only one of them is
    ///     Malformed: the row id is what the job finalizes, and guessing
    ///     "the newest running row" would let a stale job clobber a newer
    ///     validation. No compat fallback — validation jobs are brand-new
    ///     this phase, no legacy validation payloads exist);
    ///   * `job_type = generate_statement_tests` + BOTH
    ///     `generate_statement_id` and `generate_row_id` → Generation
    ///     (Phase 23 — the same both-ids-required stance; one id alone is
    ///     Malformed);
    ///   * NO job_type + exactly one legacy id → the Phase 6/11 dispatch
    ///     (submission_id ⇒ Submission, curation_request_id ⇒ CurationCheck)
    ///     — the discriminator DEFAULTS to the legacy meaning, so new worker
    ///     + old jobs work;
    ///   * explicit `job_type` (submission / curation_check) + the matching
    ///     id → accepted (a producer may label legacy shapes explicitly);
    ///   * anything else (unknown type, missing/mismatched id, more than one
    ///     id) → Malformed — discard with a warning, never guess.
    pub fn dispatch(&self) -> JobDispatch {
        match (
            self.job_type,
            self.submission_id,
            self.curation_request_id,
            self.validate_statement_id,
            self.validate_row_id,
            self.generate_statement_id,
            self.generate_row_id,
        ) {
            (Some(JobType::ValidateStatement), None, None, Some(stmt), Some(row), None, None) => {
                JobDispatch::Validation {
                    statement_id: stmt,
                    row_id: row,
                }
            }
            // Phase 23: the generation shape — BOTH ids required (same
            // stance as validation: the row id is what the job finalizes;
            // guessing would let a stale job clobber a newer row).
            (
                Some(JobType::GenerateStatementTests),
                None,
                None,
                None,
                None,
                Some(stmt),
                Some(row),
            ) => JobDispatch::Generation {
                statement_id: stmt,
                row_id: row,
            },
            (None, Some(id), None, None, None, None, None) => JobDispatch::Submission(id),
            (None, None, Some(id), None, None, None, None) => JobDispatch::CurationCheck(id),
            (Some(JobType::Submission), Some(id), None, None, None, None, None) => {
                JobDispatch::Submission(id)
            }
            (Some(JobType::CurationCheck), None, Some(id), None, None, None, None) => {
                JobDispatch::CurationCheck(id)
            }
            _ => JobDispatch::Malformed,
        }
    }

    /// Canonical, byte-stable serialization (see the struct docs). Used for
    /// requeues so every requeued copy of a job looks identical.
    pub fn to_payload_string(&self) -> String {
        serde_json::to_string(self).expect("JobPayload always serializes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_attempt_defaults_to_one_when_missing() {
        // The shape the API enqueues today (no attempt field) — backward
        // compatible: a missing claim means attempt 1.
        let id = Uuid::from_u128(7);
        let raw = format!(r#"{{"submission_id":"{id}"}}"#);
        let job: JobPayload = serde_json::from_str(&raw).expect("legacy payload must parse");
        assert_eq!(job.attempt_no(), 1);
        assert_eq!(job.submission_id, Some(id));
    }

    #[test]
    fn payload_serialization_is_byte_stable_and_round_trips() {
        let id = Uuid::from_u128(42);
        // Fixed field order (declaration order) + attempt present.
        let raw = JobPayload::submission(id, 2).to_payload_string();
        assert_eq!(raw, format!(r#"{{"submission_id":"{id}","attempt":2}}"#));
        let back: JobPayload = serde_json::from_str(&raw).expect("round-trip");
        assert_eq!(back.submission_id, Some(id));
        assert_eq!(back.attempt_no(), 2);
        // The curation shape serializes the same way.
        let raw = JobPayload::curation(id, 1).to_payload_string();
        assert_eq!(
            raw,
            format!(r#"{{"curation_request_id":"{id}","attempt":1}}"#)
        );
    }

    #[test]
    fn payload_rejects_unknown_fields_and_both_ids_missing_is_allowed() {
        // deny_unknown_fields stays on (a typo'd payload must not silently
        // process the wrong job)...
        assert!(serde_json::from_str::<JobPayload>(
            r#"{"submission_id":"00000000-0000-0000-0000-000000000000","attemptx":1}"#
        )
        .is_err());
        // ...but a payload with NEITHER id parses (the queue discards it —
        // it is not a serialization error).
        let job: JobPayload = serde_json::from_str(r#"{"attempt":1}"#).expect("parses");
        assert!(job.submission_id.is_none() && job.curation_request_id.is_none());
        assert!(job.validate_statement_id.is_none());
        assert_eq!(job.dispatch(), JobDispatch::Malformed);
    }

    #[test]
    fn legacy_payloads_dispatch_without_a_job_type() {
        // The discriminator DEFAULTS to the legacy meaning: a pre-Phase-20
        // payload (no job_type) dispatches on its id field — new worker +
        // old jobs work.
        let id = Uuid::from_u128(7);
        let job: JobPayload =
            serde_json::from_str(&format!(r#"{{"submission_id":"{id}"}}"#)).unwrap();
        assert_eq!(job.dispatch(), JobDispatch::Submission(id));
        let job: JobPayload =
            serde_json::from_str(&format!(r#"{{"curation_request_id":"{id}"}}"#)).unwrap();
        assert_eq!(job.dispatch(), JobDispatch::CurationCheck(id));
    }

    #[test]
    fn validation_payload_round_trips_and_dispatches() {
        let stmt = Uuid::from_u128(9);
        let row = Uuid::from_u128(10);
        let raw = JobPayload::validation(stmt, row, 2).to_payload_string();
        assert_eq!(
            raw,
            format!(
                r#"{{"job_type":"validate_statement","validate_statement_id":"{stmt}","validate_row_id":"{row}","attempt":2}}"#
            )
        );
        let back: JobPayload = serde_json::from_str(&raw).expect("round-trip");
        assert_eq!(
            back.dispatch(),
            JobDispatch::Validation {
                statement_id: stmt,
                row_id: row
            }
        );
        assert_eq!(back.attempt_no(), 2);

        // The API's enqueue shape (no attempt) parses and dispatches.
        let api_shape = format!(
            r#"{{"job_type":"validate_statement","validate_statement_id":"{stmt}","validate_row_id":"{row}"}}"#
        );
        let job: JobPayload = serde_json::from_str(&api_shape).unwrap();
        assert_eq!(
            job.dispatch(),
            JobDispatch::Validation {
                statement_id: stmt,
                row_id: row
            }
        );
        assert_eq!(job.attempt_no(), 1);
    }

    #[test]
    fn generation_payload_round_trips_and_dispatches() {
        let stmt = Uuid::from_u128(11);
        let row = Uuid::from_u128(12);
        let raw = JobPayload::generation(stmt, row, 2).to_payload_string();
        assert_eq!(
            raw,
            format!(
                r#"{{"job_type":"generate_statement_tests","generate_statement_id":"{stmt}","generate_row_id":"{row}","attempt":2}}"#
            )
        );
        let back: JobPayload = serde_json::from_str(&raw).expect("round-trip");
        assert_eq!(
            back.dispatch(),
            JobDispatch::Generation {
                statement_id: stmt,
                row_id: row
            }
        );
        assert_eq!(back.attempt_no(), 2);

        // The API's enqueue shape (no attempt) parses and dispatches.
        let api_shape = format!(
            r#"{{"job_type":"generate_statement_tests","generate_statement_id":"{stmt}","generate_row_id":"{row}"}}"#
        );
        let job: JobPayload = serde_json::from_str(&api_shape).unwrap();
        assert_eq!(
            job.dispatch(),
            JobDispatch::Generation {
                statement_id: stmt,
                row_id: row
            }
        );
        assert_eq!(job.attempt_no(), 1);
    }

    #[test]
    fn generation_shapes_require_both_ids_and_reject_mixes() {
        let stmt = "00000000-0000-0000-0000-000000000003";
        let row = "00000000-0000-0000-0000-000000000004";
        // One id alone → Malformed (same stance as the validation shape).
        let bad: JobPayload = serde_json::from_str(&format!(
            r#"{{"job_type":"generate_statement_tests","generate_statement_id":"{stmt}"}}"#
        ))
        .unwrap();
        assert_eq!(bad.dispatch(), JobDispatch::Malformed);
        let bad: JobPayload = serde_json::from_str(&format!(
            r#"{{"job_type":"generate_statement_tests","generate_row_id":"{row}"}}"#
        ))
        .unwrap();
        assert_eq!(bad.dispatch(), JobDispatch::Malformed);
        // Generation ids under a WRONG job_type → Malformed.
        let bad: JobPayload = serde_json::from_str(&format!(
            r#"{{"job_type":"submission","generate_statement_id":"{stmt}","generate_row_id":"{row}"}}"#
        ))
        .unwrap();
        assert_eq!(bad.dispatch(), JobDispatch::Malformed);
        // Generation ids mixed with a validation id → Malformed.
        let bad: JobPayload = serde_json::from_str(&format!(
            r#"{{"job_type":"generate_statement_tests","generate_statement_id":"{stmt}","generate_row_id":"{row}","validate_row_id":"{row}"}}"#
        ))
        .unwrap();
        assert_eq!(bad.dispatch(), JobDispatch::Malformed);
    }

    #[test]
    fn legacy_serialization_is_unchanged_and_inconsistent_shapes_are_malformed() {
        let id = Uuid::from_u128(42);
        // Byte-identical to the pre-Phase-20 shapes (the existing stability
        // test above pins the submission shape; this pins curation + the
        // no-job_type guarantee).
        assert_eq!(
            JobPayload::curation(id, 1).to_payload_string(),
            format!(r#"{{"curation_request_id":"{id}","attempt":1}}"#)
        );
        assert!(!JobPayload::submission(id, 1)
            .to_payload_string()
            .contains("job_type"));

        // Inconsistent (type, id) combinations are Malformed — never guess.
        let bad: JobPayload = serde_json::from_str(
            r#"{"job_type":"validate_statement","submission_id":"00000000-0000-0000-0000-000000000001"}"#,
        )
        .unwrap();
        assert_eq!(bad.dispatch(), JobDispatch::Malformed);
        let bad: JobPayload = serde_json::from_str(
            r#"{"job_type":"submission","validate_statement_id":"00000000-0000-0000-0000-000000000001"}"#,
        )
        .unwrap();
        assert_eq!(bad.dispatch(), JobDispatch::Malformed);
        // Two ids at once → Malformed.
        let bad: JobPayload = serde_json::from_str(
            r#"{"submission_id":"00000000-0000-0000-0000-000000000001","validate_statement_id":"00000000-0000-0000-0000-000000000002"}"#,
        )
        .unwrap();
        assert_eq!(bad.dispatch(), JobDispatch::Malformed);

        // The validation shape REQUIRES both ids — one alone is Malformed
        // (the row id is what the job finalizes; guessing "the newest
        // running row" would let a stale job clobber a newer validation).
        let stmt = "00000000-0000-0000-0000-000000000001";
        let row = "00000000-0000-0000-0000-000000000002";
        let bad: JobPayload = serde_json::from_str(&format!(
            r#"{{"job_type":"validate_statement","validate_statement_id":"{stmt}"}}"#
        ))
        .unwrap();
        assert_eq!(bad.dispatch(), JobDispatch::Malformed);
        let bad: JobPayload = serde_json::from_str(&format!(
            r#"{{"job_type":"validate_statement","validate_row_id":"{row}"}}"#
        ))
        .unwrap();
        assert_eq!(bad.dispatch(), JobDispatch::Malformed);
        // Validation ids under a WRONG job_type → Malformed too.
        let bad: JobPayload = serde_json::from_str(&format!(
            r#"{{"job_type":"submission","validate_statement_id":"{stmt}","validate_row_id":"{row}"}}"#
        ))
        .unwrap();
        assert_eq!(bad.dispatch(), JobDispatch::Malformed);
    }
}

/// Verdicts reported per subtask (docs/PLAN.md §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "subtask_verdict", rename_all = "snake_case")]
pub enum SubtaskVerdict {
    Correct,
    WrongAnswer,
    TimeLimitExceeded,
    MemoryLimitExceeded,
    RuntimeError,
    Crash,
    CompileError,
}

impl SubtaskVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            SubtaskVerdict::Correct => "correct",
            SubtaskVerdict::WrongAnswer => "wrong_answer",
            SubtaskVerdict::TimeLimitExceeded => "time_limit_exceeded",
            SubtaskVerdict::MemoryLimitExceeded => "memory_limit_exceeded",
            SubtaskVerdict::RuntimeError => "runtime_error",
            SubtaskVerdict::Crash => "crash",
            SubtaskVerdict::CompileError => "compile_error",
        }
    }
}

impl std::fmt::Display for SubtaskVerdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Curation request decision (migrations/0003_curation.sql).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "curation_decision", rename_all = "lowercase")]
pub enum CurationDecision {
    Pending,
    Approved,
    Rejected,
}

impl CurationDecision {
    pub fn as_str(&self) -> &'static str {
        match self {
            CurationDecision::Pending => "pending",
            CurationDecision::Approved => "approved",
            CurationDecision::Rejected => "rejected",
        }
    }
}

impl std::fmt::Display for CurationDecision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Generator run kind (migrations/0010 `statement_generation_kind`;
/// Phase 23). 'generate' = candidate subtasks; 'stress' = the selected
/// reference solution judged against the generated cases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "statement_generation_kind", rename_all = "lowercase")]
pub enum GenerationKind {
    Generate,
    Stress,
}

impl GenerationKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            GenerationKind::Generate => "generate",
            GenerationKind::Stress => "stress",
        }
    }
}

/// Generator run status (migrations/0010 `statement_generation_status`;
/// Phase 23). `Running` = the job is queued/processing; `Completed` = the
/// job ran with at least one usable case (a stress run's pass rate is the
/// report, any rate completes); `Failed` = every seed failed; `Error` = the
/// job could not complete (the queue's failure paths + the reaper drive it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "statement_generation_status", rename_all = "lowercase")]
pub enum GenerationStatus {
    Running,
    Completed,
    Failed,
    Error,
}

impl GenerationStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            GenerationStatus::Running => "running",
            GenerationStatus::Completed => "completed",
            GenerationStatus::Failed => "failed",
            GenerationStatus::Error => "error",
        }
    }
}

/// A reference solution stored on the statement (jsonb). Used by the curation
/// auto-check (docs/PLAN.md §6) — never exposed to the public API.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct ReferenceSolution {
    pub language: Language,
    pub source: String,
}

/// A curation request row needed for the auto-check.
#[derive(Debug, Clone)]
pub struct CurationRequestRecord {
    #[allow(dead_code)]
    pub id: Uuid,
    pub statement_id: Uuid,
    pub submitter_id: Uuid,
    pub decision: CurationDecision,
}

/// Statement row needed for judging.
#[derive(Debug, Clone)]
pub struct StatementRecord {
    pub id: Uuid,
    pub slug: String,
    pub language: Language,
    pub io_mode: IoMode,
}

/// Subtask row needed for judging.
#[derive(Debug, Clone)]
pub struct SubtaskRecord {
    pub id: Uuid,
    pub statement_id: Uuid,
    pub position: i32,
    pub weight: f64,
    pub is_example: bool,
    pub hidden: bool,
    pub io_mode: Option<IoMode>,
    pub input_text: Option<String>,
    pub input_files: Option<Vec<FileEntry>>,
    pub expected_output: Option<String>,
    pub expected_files: Option<Vec<FileEntry>>,
    pub time_target_ms: i32,
    pub time_limit_ms: i32,
    pub memory_limit_mb: i32,
    pub comparison: ComparisonType,
    pub tolerance: Option<f64>,
    pub evaluator_source: Option<String>,
    pub evaluator_args: Option<serde_json::Value>,
}

impl SubtaskRecord {
    /// The I/O mode used for judging this subtask (explicit override wins).
    pub fn effective_io_mode(&self, statement_io_mode: IoMode) -> IoMode {
        self.io_mode.unwrap_or(statement_io_mode)
    }
}

#[derive(Debug, Clone)]
pub struct SubmissionRecord {
    pub id: Uuid,
    pub statement_id: Uuid,
    pub user_id: Uuid,
    pub language: Language,
    /// Relative storage key (validated before use) — never an absolute path.
    pub source_file: String,
    pub status: SubmissionStatus,
    pub created_at: DateTime<Utc>,
}
