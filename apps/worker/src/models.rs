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

/// Job payload passed on the Redis queue. Exactly one of the two id fields
/// is set — a submission job is a user upload to judge; a curation-check job
/// is the curation auto-check for a pending request (Phase 6).
///
/// `attempt` (Phase 11) is the 1-based processing-attempt counter carried by
/// requeued jobs; a MISSING value means 1 — backward compatible with
/// pre-Phase-11 producers (the API enqueues without it). Serialization is
/// byte-stable by construction: serde_json emits struct fields in declaration
/// order and `None` fields are skipped, so the worker can requeue a canonical
/// payload and ack with the exact bytes it popped (LREM is byte-exact).
///
/// NOTE: a pre-Phase-11 worker would reject the `attempt` field
/// (deny_unknown_fields) and discard the job — do not mix worker revisions
/// across a deploy (same caveat as the Phase 6 payload extension).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submission_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curation_request_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
}

impl JobPayload {
    /// A submission job at the given attempt (1-based).
    pub fn submission(submission_id: Uuid, attempt: u32) -> Self {
        Self {
            submission_id: Some(submission_id),
            curation_request_id: None,
            attempt: Some(attempt.max(1)),
        }
    }

    /// A curation auto-check job at the given attempt (1-based).
    pub fn curation(request_id: Uuid, attempt: u32) -> Self {
        Self {
            submission_id: None,
            curation_request_id: Some(request_id),
            attempt: Some(attempt.max(1)),
        }
    }

    /// The attempt this payload represents (missing ⇒ 1, the backward-
    /// compatible default for producers that predate the processing list).
    pub fn attempt_no(&self) -> u32 {
        self.attempt.unwrap_or(1).max(1)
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
