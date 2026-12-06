//! Domain models used by the worker. These mirror the API's shapes
//! (docs/PLAN.md §3); the fields are re-defined locally so the worker does
//! not depend on the API crate. If the domain model grows, both crates
//! should move to a shared crate.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Languages supported by the judge (docs/PLAN.md §1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "language", rename_all = "lowercase")]
pub enum Language {
    Python,
    Cpp,
    Java,
}

impl Language {
    pub fn as_str(&self) -> &'static str {
        match self {
            Language::Python => "python",
            Language::Cpp => "cpp",
            Language::Java => "java",
        }
    }

    /// Source-file extension for this language.
    pub fn extension(&self) -> &'static str {
        match self {
            Language::Python => "py",
            Language::Cpp => "cpp",
            Language::Java => "java",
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

/// Job payload passed on the Redis queue. Exactly one of the two fields is
/// set — a submission job is a user upload to judge; a curation-check job is
/// the curation auto-check for a pending request (Phase 6).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobPayload {
    pub submission_id: Option<Uuid>,
    pub curation_request_id: Option<Uuid>,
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
