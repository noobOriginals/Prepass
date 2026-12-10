//! Domain models and request/response DTOs.
//!
//! Rule: `password_hash` never leaves the database. API-facing user objects
//! are built from the [`User`] DTO only.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Roles, ordered from least to most privileged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "user_role", rename_all = "lowercase")]
pub enum Role {
    User,
    Author,
    Curator,
    Moderator,
    Admin,
}

impl Role {
    pub const ALL: [Role; 5] = [
        Role::User,
        Role::Author,
        Role::Curator,
        Role::Moderator,
        Role::Admin,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Author => "author",
            Role::Curator => "curator",
            Role::Moderator => "moderator",
            Role::Admin => "admin",
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Role {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "user" => Ok(Role::User),
            "author" => Ok(Role::Author),
            "curator" => Ok(Role::Curator),
            "moderator" => Ok(Role::Moderator),
            "admin" => Ok(Role::Admin),
            other => Err(format!("invalid role: {other}")),
        }
    }
}

/// Public representation of a user (never includes the password hash).
///
/// Phase 29: `leaderboard_opt_out` rides the DTO — it is the caller's OWN
/// privacy setting (migration 0016), surfaced by the authenticated
/// `/api/me` (and the admin user surfaces, which already expose the full
/// user row). The PUBLIC profile endpoint keeps its own explicit
/// DTO ([`UserProfile`]) and does NOT carry it.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub handle: String,
    pub role: Role,
    pub created_at: DateTime<Utc>,
    /// Phase 29: hidden from the PUBLIC leaderboards when true (self/admin
    /// views excepted — see handlers/leaderboard.rs). Default false.
    pub leaderboard_opt_out: bool,
}

// ---------------------------------------------------------------- requests

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterRequest {
    pub email: String,
    pub password: String,
    pub handle: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateUserRequest {
    pub handle: Option<String>,
    pub current_password: Option<String>,
    pub new_password: Option<String>,
    /// Phase 29: the leaderboard privacy switch (migration 0016) — `true`
    /// hides the user from the PUBLIC leaderboards (self/admin views
    /// excepted). Absent = no change.
    pub leaderboard_opt_out: Option<bool>,
}

// ---------------------------------------------------------------- responses

#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub token: String,
    pub user: User,
}

// ---------------------------------------------------------------- statements

/// Statements supported languages (docs/PLAN.md §1; Rust/C/Go added in
/// Phase 12 — mirrors the Postgres `language` enum, migrations/0001 + 0006,
/// and the worker's `Language`).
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

/// I/O modes: stdin/stdout and file-based (docs/PLAN.md §1).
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

/// Curated (curator-verified) vs user-uploaded (docs/PLAN.md §1 decision 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "statement_category", rename_all = "snake_case")]
pub enum StatementCategory {
    Curated,
    UserUploaded,
}

impl StatementCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            StatementCategory::Curated => "curated",
            StatementCategory::UserUploaded => "user_uploaded",
        }
    }
}

impl std::fmt::Display for StatementCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "curation_status", rename_all = "lowercase")]
pub enum CurationStatus {
    None,
    Pending,
    Approved,
    Rejected,
}

impl CurationStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            CurationStatus::None => "none",
            CurationStatus::Pending => "pending",
            CurationStatus::Approved => "approved",
            CurationStatus::Rejected => "rejected",
        }
    }
}

impl std::fmt::Display for CurationStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "statement_status", rename_all = "lowercase")]
pub enum StatementStatus {
    Draft,
    Published,
    Closed,
}

impl StatementStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            StatementStatus::Draft => "draft",
            StatementStatus::Published => "published",
            StatementStatus::Closed => "closed",
        }
    }
}

impl std::fmt::Display for StatementStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Built-in output comparison specs (docs/PLAN.md §5).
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

/// A single file entry for file-based I/O. `content_b64` is base64-encoded
/// content; paths must be relative and stay inside the submission workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FileEntry {
    pub path: String,
    pub content_b64: String,
}

/// A reference solution — used by the curation auto-check (docs/PLAN.md §6).
/// Never exposed to the public API; only visible to the author (Phase 6).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct ReferenceSolution {
    pub language: Language,
    pub source: String,
}

// ---------------------------------------------------------------- requests

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubtaskInput {
    pub is_example: bool,
    #[serde(default)]
    pub weight: Option<f64>,
    #[serde(default)]
    pub io_mode: Option<IoMode>,
    #[serde(default)]
    pub input_text: Option<String>,
    #[serde(default)]
    pub input_files: Option<Vec<FileEntry>>,
    #[serde(default)]
    pub expected_output: Option<String>,
    #[serde(default)]
    pub expected_files: Option<Vec<FileEntry>>,
    pub time_target_ms: i32,
    pub time_limit_ms: i32,
    pub memory_limit_mb: i32,
    pub comparison: ComparisonType,
    #[serde(default)]
    pub tolerance: Option<f64>,
    #[serde(default)]
    pub evaluator_source: Option<String>,
    #[serde(default)]
    pub evaluator_args: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateStatementRequest {
    #[serde(default)]
    pub slug: Option<String>,
    pub title: String,
    pub statement_md: String,
    pub language: Language,
    pub io_mode: IoMode,
    #[serde(default)]
    pub reference_solutions: Option<Vec<ReferenceSolution>>,
    /// Phase 23: the author's test-generator program (PYTHON — run in the
    /// sandbox per seed; reads a seed from argv[1], prints one subtask's
    /// stdin input to stdout). Optional; author-only (never public). Bounds
    /// are enforced in validation.rs.
    #[serde(default)]
    pub generator_source: Option<String>,
    /// Phase 23: optional generator arguments — an arbitrary JSON document,
    /// handed to the generator as a JSON file at argv[2] (a staged path —
    /// the args never need shell-quoting in the run wrapper). Bounded in
    /// validation.rs.
    #[serde(default)]
    pub generator_args: Option<serde_json::Value>,
    /// Phase 28: tag NAMES the statement carries (assign-or-create — the
    /// API matches existing tags case-insensitively and creates the
    /// missing ones; the canonical name is stored). Trimmed + deduped +
    /// capped (≤10, each ≤50 chars) in validation.rs; the PUT is a FULL
    /// REPLACEMENT like every other field (omitted/null clears the tags —
    /// the generator_source stance).
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    /// Phase 28: the author-set difficulty rating (1..=5; null/omitted =
    /// unset). Validated in validation.rs (400 outside 1..=5); rides the
    /// public DTOs. The PUT is a full replacement (omitted/null clears).
    #[serde(default)]
    pub difficulty: Option<i16>,
    pub subtasks: Vec<SubtaskInput>,
}

// ---------------------------------------------------------------- tags (Phase 28)

/// A tag as it rides a statement DTO (public metadata — migration 0015).
/// `name` is the canonical (stored) name; `slug` is the auto-generated
/// `/tags/{slug}` route key. Tags are NEW metadata alongside the category
/// (Phase 3) — the curation badge system is untouched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagRef {
    pub name: String,
    pub slug: String,
}

/// A tag as returned by the tag endpoints (`GET /api/tags`,
/// `GET /api/tags/{slug}`). `statement_count` counts the statements the
/// tag is linked to UNDER THE BROWSE VISIBILITY RULE (published + open —
/// drafts/closed never surface, so the count always matches what the
/// `/tags/{slug}` page and the `?tag=` browse filter list; documented
/// Phase 28 decision).
#[derive(Debug, Clone, Serialize)]
pub struct Tag {
    pub name: String,
    pub slug: String,
    pub statement_count: i64,
}

// ---------------------------------------------------------------- public responses

/// Summary card for browse lists. Contains no hidden subtask data.
///
/// `closed_at` (Phase 18): the close lifecycle is represented by
/// `closed_at IS NOT NULL`, NOT by a `status` value — a closed statement was
/// published when it was closed and keeps `status = 'published'`. Browse
/// lists never contain closed statements (the field is always null there);
/// the author list uses it to render the "Closed" chip.
#[derive(Debug, Clone, Serialize)]
pub struct StatementSummary {
    pub slug: String,
    pub title: String,
    pub language: Language,
    pub io_mode: IoMode,
    pub category: StatementCategory,
    pub curation_status: CurationStatus,
    pub status: StatementStatus,
    pub author_handle: String,
    pub created_at: DateTime<Utc>,
    pub hidden_subtask_count: i64,
    pub closed_at: Option<DateTime<Utc>>,
    /// Phase 28: the statement's tags (public metadata — name + slug,
    /// ordered by name). Rides EVERY summary surface (browse, favourites,
    /// collection items, author list — the shared SUMMARY_COLUMNS rule:
    /// one column list, every public surface, no drift).
    pub tags: Vec<TagRef>,
    /// Phase 28: the author-set difficulty (1..=5; null = unset).
    pub difficulty: Option<i16>,
}

/// The one visible subtask — the example. Shown in public, exactly per
/// docs/PLAN.md decision 12: input + expected output, plus requirements.
#[derive(Debug, Clone, Serialize)]
pub struct PublicExampleSubtask {
    pub io_mode: IoMode,
    pub input_text: Option<String>,
    pub input_files: Option<Vec<FileEntry>>,
    pub expected_output: Option<String>,
    pub expected_files: Option<Vec<FileEntry>>,
    pub time_target_ms: i32,
    pub time_limit_ms: i32,
    pub memory_limit_mb: i32,
    pub comparison: ComparisonType,
    pub tolerance: Option<f64>,
}

/// Public statement detail — the ONLY shape that reaches unauthenticated
/// users. Hidden subtasks, evaluator source, and reference solutions are
/// never included.
///
/// Closed statements (Phase 18) are 404 for everyone EXCEPT the owner: the
/// endpoint authenticates best-effort and serves a closed statement to its
/// author with `closed_at`/`closed_reason` set (the "closed" indication on
/// the owner's statement page). For every other caller the fields are null.
#[derive(Debug, Clone, Serialize)]
pub struct StatementDetail {
    /// The statement's UUID. Phase 26: the public detail DTO carries it so
    /// owner flows can drive the UUID-keyed collection-items endpoints (the
    /// statement UUID is not a secret — it grants no access beyond the
    /// slug-keyed endpoints; the slug remains the public identifier).
    pub id: Uuid,
    pub slug: String,
    pub title: String,
    pub statement_md: String,
    pub language: Language,
    pub io_mode: IoMode,
    pub category: StatementCategory,
    pub curation_status: CurationStatus,
    pub status: StatementStatus,
    pub author_handle: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub example: PublicExampleSubtask,
    pub closed_at: Option<DateTime<Utc>>,
    pub closed_reason: Option<String>,
    /// Phase 26: whether the CALLER has favourited this statement. The
    /// detail endpoint authenticates best-effort (Phase 18 pattern), so an
    /// anonymous caller simply gets `false` — one less round-trip than a
    /// separate state endpoint (documented Phase 26 decision).
    pub is_favourited: bool,
    /// Phase 28: the statement's tags (public metadata — the FULL set;
    /// the card truncation is a UI decision, the DTO carries everything).
    pub tags: Vec<TagRef>,
    /// Phase 28: the author-set difficulty (1..=5; null = unset).
    pub difficulty: Option<i16>,
}

// ---------------------------------------------------------------- author responses

/// Fully-specified subtask — author-only (includes hidden subtasks and
/// evaluator source). Never serialized into public responses.
#[derive(Debug, Clone, Serialize)]
pub struct SubtaskAuthor {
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

/// Author-only statement detail: everything, including hidden subtasks,
/// evaluator sources and reference solutions. `closed_at`/`closed_reason`
/// (Phase 18) carry the close lifecycle — the owner's views (author list,
/// edit page, curation review payload) render the closed indication from
/// them.
#[derive(Debug, Clone, Serialize)]
pub struct AuthorStatement {
    pub id: Uuid,
    pub slug: String,
    pub title: String,
    pub statement_md: String,
    pub language: Language,
    pub io_mode: IoMode,
    pub category: StatementCategory,
    pub curation_status: CurationStatus,
    pub status: StatementStatus,
    pub author_id: Uuid,
    pub author_handle: String,
    pub reference_solutions: Vec<ReferenceSolution>,
    /// Phase 23: the author's test-generator program + optional JSON args
    /// (author-only — the generator is problem-setting tooling, like the
    /// reference solutions).
    pub generator_source: Option<String>,
    pub generator_args: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub subtasks: Vec<SubtaskAuthor>,
    pub closed_at: Option<DateTime<Utc>>,
    pub closed_reason: Option<String>,
    /// Phase 28: the statement's tags (public metadata — the author view
    /// and the curation review payload carry them; the curator's approve
    /// override adjusts this set).
    pub tags: Vec<TagRef>,
    /// Phase 28: the author-set difficulty (1..=5; null = unset).
    pub difficulty: Option<i16>,
}

// ---------------------------------------------------------------- submissions

/// Submission lifecycle states (docs/PLAN.md §3). Written by the API (queued)
/// and the worker (compiling/running/scored/failed).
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

impl SubmissionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SubmissionStatus::Queued => "queued",
            SubmissionStatus::Compiling => "compiling",
            SubmissionStatus::Running => "running",
            SubmissionStatus::Scored => "scored",
            SubmissionStatus::Failed => "failed",
        }
    }

    /// True when the submission is in a terminal state (not being judged).
    pub fn is_terminal(&self) -> bool {
        matches!(self, SubmissionStatus::Scored | SubmissionStatus::Failed)
    }
}

impl std::fmt::Display for SubmissionStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Per-subtask verdicts reported by the judge (docs/PLAN.md §5).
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

// ---------------------------------------------------------------- responses

/// One graded (hidden) subtask's result — user-safe: verdict, measured
/// time/memory, score components and a non-sensitive diff summary.
#[derive(Debug, Clone, Serialize)]
pub struct SubtaskResultDto {
    pub position: i32,
    pub verdict: SubtaskVerdict,
    pub time_ms: Option<i32>,
    pub memory_kb: Option<i64>,
    pub output_score: f64,
    pub time_factor: f64,
    pub memory_ok: bool,
    pub score: f64,
    pub diff_summary: Option<String>,
    /// Phase 23: true when the subtask was graded by a CUSTOM EVALUATOR —
    /// the results page renders the evaluator's partial credit (`score`
    /// 0..1, persisted as `output_score` since Phase 4) as an explicit
    /// "output credit" display instead of a bare percentage. The flag
    /// exposes the grading METHOD only — no hidden subtask data (inputs,
    /// expected outputs, evaluator source) rides on it.
    pub custom_evaluator: bool,
}

/// The statement metadata embedded in submission responses — everything
/// needed to render the results page chrome (never hidden subtask data).
/// `closed_at`/`closed_reason` (Phase 18) drive the results-page closed
/// banner: the owner keeps results access while a statement is closed (or
/// unpublished) — the page renders, with the banner.
#[derive(Debug, Clone, Serialize)]
pub struct SubmissionStatementRef {
    pub slug: String,
    pub title: String,
    pub category: StatementCategory,
    pub curation_status: CurationStatus,
    pub status: StatementStatus,
    pub language: Language,
    pub io_mode: IoMode,
    pub author_handle: String,
    pub closed_at: Option<DateTime<Utc>>,
    pub closed_reason: Option<String>,
}

/// Submission detail — the results page's data source.
#[derive(Debug, Clone, Serialize)]
pub struct SubmissionDetail {
    pub id: Uuid,
    pub status: SubmissionStatus,
    pub failure_reason: Option<String>,
    pub language: Language,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub duration_ms: Option<i64>,
    pub aggregate_pct: Option<f64>,
    pub statement: SubmissionStatementRef,
    pub example: PublicExampleSubtask,
    pub results: Vec<SubtaskResultDto>,
}

/// Submission list row — history. Contains no hidden subtask data.
#[derive(Debug, Clone, Serialize)]
pub struct SubmissionSummary {
    pub id: Uuid,
    pub statement_slug: String,
    pub statement_title: String,
    pub category: StatementCategory,
    pub language: Language,
    pub status: SubmissionStatus,
    pub aggregate_pct: Option<f64>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Minimal acknowledgement returned from POST /api/statements/{slug}/submissions.
#[derive(Debug, Clone, Serialize)]
pub struct SubmissionCreated {
    pub id: Uuid,
    pub statement_slug: String,
    pub status: SubmissionStatus,
    pub created_at: DateTime<Utc>,
}

/// Phase 22: the owner-only view of a submission's stored source code
/// (`GET /api/submissions/{id}/source`). The source is the user's own
/// upload, stored as text (Phase 5/16) — no hidden subtask data is ever
/// involved. A missing stored file answers a clear 404 (storage loss),
/// never a 500.
#[derive(Debug, Clone, Serialize)]
pub struct SubmissionSource {
    pub language: Language,
    pub content: String,
}

/// Explicit-prompt reference solution payload (docs/PLAN.md §6). Only ever
/// returned when the user explicitly asks for it — never in public detail
/// views.
#[derive(Debug, Clone, Serialize)]
pub struct ReferenceSolutionResponse {
    pub reference_solutions: Vec<ReferenceSolution>,
}
// ---------------------------------------------------------------- curation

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

/// Body for approve/reject requests.
///
/// Phase 24: the free-text `note` is OPTIONAL for both decisions — a
/// rejection's structured feedback is the editorial checklist's FAILED items
/// (+ their notes), which the reject handler requires (at least one failed
/// item; see handlers/curation.rs). `checklist` optionally carries the
/// curator's current checklist — it is saved with the decision (the review
/// page also live-saves via `PUT .../checklist`; the decision payload is the
/// authoritative snapshot).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurationDecisionRequest {
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub checklist: Option<EditorialChecklist>,
    /// Phase 28: the curator's tag override (the spec's "curators may
    /// adjust tags on approval"). APPROVE-ONLY semantics (documented):
    ///   * `Some(names)` REPLACES the author's tag set on approval — the
    ///     names are normalized + resolved/created exactly like the
    ///     authoring path (case-insensitive dedup, ≤10, ≤50 chars) and
    ///     the links swap ATOMICALLY with the approval (same
    ///     transaction; a 409'd approval changes nothing). An EMPTY list
    ///     clears the tags.
    ///   * `None` (omitted) KEEPS the author's tags untouched.
    ///
    /// The reject path IGNORES the field (a rejection is feedback, never
    /// a public act — the tags stay the author's).
    #[serde(default)]
    pub tags: Option<Vec<String>>,
}

/// A curation request as returned by the API — never embedded in the public
/// statement view. Contains the auto-check outcome and (after review) the
/// reviewer.
#[derive(Debug, Clone, Serialize)]
pub struct CurationRequest {
    pub id: Uuid,
    pub statement_id: Uuid,
    pub statement_slug: String,
    pub statement_title: String,
    pub submitter_id: Uuid,
    pub submitter_handle: String,
    pub reviewer_id: Option<Uuid>,
    pub reviewer_handle: Option<String>,
    pub decision: CurationDecision,
    /// Auto-check failure detail (rejection by the system) or the
    /// reviewer's note — never shown on public surfaces.
    pub note: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    /// Auto-check result: did the reference solution(s) pass all subtasks?
    /// NULL until the auto-check has run.
    pub reference_solution_passed: Option<bool>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Phase 19: the statement revision this request pinned at submit time —
    /// the exact version the reviewer sees. NULL for legacy requests created
    /// before Phase 19 (no pin recorded; the indicator below stays off for
    /// them — documented behavior).
    pub revision_no: Option<i32>,
    /// Phase 19: the statement's CURRENT revision number. Always present —
    /// every statement carries a revision baseline (migration 0008 backfill
    /// or the create handler).
    pub current_revision_no: i32,
    /// Phase 19 "changed since last review" indicator: true when the
    /// statement has revisions NEWER than the pinned one. Reachable when
    /// the author edits after a decision (pending edits are locked by the
    /// Phase 17 pending lock) and before/without resubmitting. Always false
    /// for legacy (NULL-pinned) requests.
    pub has_newer_revisions: bool,
    /// Phase 24: the editorial checklist recorded on the request — the
    /// curator's five-item review state (live-saved via `PUT .../checklist`
    /// and/or saved with the decision). NULL until a curator records one.
    /// On a rejection the FAILED items (+ notes) are the structured feedback
    /// the author sees. Reviewer-scope data — served only within the
    /// curation request scope (curators/admins + the submitter).
    pub checklist: Option<EditorialChecklist>,
    /// Phase 24: the number of (non-deleted) comments on the request — the
    /// in-app comment badge's count. Soft-deleted comments do not count.
    pub comment_count: i64,
}

/// The reviewer's full view of a request: the pending statement (text,
/// scorer, example, hidden subtasks) plus the request itself. Authorized to
/// curators/admins and the statement's owner only.
#[derive(Debug, Clone, Serialize)]
pub struct CurationRequestDetail {
    pub request: CurationRequest,
    pub statement: AuthorStatement,
}

// ---------------------------------------------------------------- curation v2 (Phase 24)

/// One editorial checklist item. `passed` is TRI-STATE: `None` = not
/// reviewed (deliberately distinct from `Some(false)` = failed — the
/// reject gate counts FAILED items, and an untouched item must never read
/// as a failure). `note` is optional curator commentary (capped at
/// `MAX_CHECKLIST_NOTE_LEN` by the API; on a rejection the failed items'
/// notes are part of the structured author feedback).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChecklistItem {
    pub passed: Option<bool>,
    pub note: Option<String>,
}

/// The editorial checklist stored on a curation request (migration 0011:
/// `curation_requests.checklist`, jsonb). FIXED-KEY object — the five items
/// are the spec's closed vocabulary; fixed keys keep the DTO typed and make
/// partial saves impossible (a missing key is a 400, not a silent drop).
///
/// Rejection rule (Phase 24): a rejection requires at least one item with
/// `passed == Some(false)` — "rejections must be actionable". Approval does
/// NOT require a completed checklist (documented stance: the checklist is
/// the structured core of a REJECTION's feedback; approving is the happy
/// path and stays unblocked).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EditorialChecklist {
    pub clarity: ChecklistItem,
    pub example_quality: ChecklistItem,
    pub scorer_correctness: ChecklistItem,
    pub test_coverage: ChecklistItem,
    pub difficulty_fit: ChecklistItem,
}

/// The per-item note cap (Phase 24). The checklist notes are feedback
/// fragments, not essays — the cap keeps the jsonb column + the author
/// feedback surface bounded. (The comment body cap lives with the comment
/// DTOs below.)
pub const MAX_CHECKLIST_NOTE_LEN: usize = 2_000;

/// The comment body cap (Phase 24) — mirrors Phase 27's eventual discussion
/// body cap (one vocabulary for "comment body" across the product). The DB
/// CHECK in migration 0011 pins the same bound as a backstop.
pub const MAX_CURATION_COMMENT_LEN: usize = 10_000;

impl EditorialChecklist {
    /// The items marked FAILED (`passed == Some(false)`) — the structured
    /// core of a rejection's author feedback. Returns the stable item keys
    /// in the fixed order so the feedback renders deterministically.
    pub fn failed_items(&self) -> Vec<(&'static str, &ChecklistItem)> {
        [
            ("clarity", &self.clarity),
            ("example_quality", &self.example_quality),
            ("scorer_correctness", &self.scorer_correctness),
            ("test_coverage", &self.test_coverage),
            ("difficulty_fit", &self.difficulty_fit),
        ]
        .into_iter()
        .filter(|(_, item)| item.passed == Some(false))
        .collect()
    }

    /// True when at least one item is marked failed — the reject gate.
    pub fn has_failures(&self) -> bool {
        !self.failed_items().is_empty()
    }

    /// Validate every item's note against the cap. Returns the offending
    /// item keys (empty = valid).
    pub fn note_violations(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for (key, item) in [
            ("clarity", &self.clarity),
            ("example_quality", &self.example_quality),
            ("scorer_correctness", &self.scorer_correctness),
            ("test_coverage", &self.test_coverage),
            ("difficulty_fit", &self.difficulty_fit),
        ] {
            if let Some(note) = &item.note {
                if note.chars().count() > MAX_CHECKLIST_NOTE_LEN {
                    out.push(key);
                }
            }
        }
        out
    }
}

/// One curation comment (Phase 24). `body` is MARKDOWN TEXT stored verbatim
/// (the Phase 13 sanitized renderer is the XSS boundary — the API never
/// renders or rewrites it). SOFT DELETE: a deleted comment is served with
/// `body = null` + `deleted_at`/`deleted_by_handle` set — the row stays
/// (audit trail + conversation shape), the content is retracted; the UI
/// renders a "[deleted]" placeholder. Threading: the table carries a
/// `parent_id` (reserved), but Phase 24 is a FLAT list per request — the
/// DTO intentionally does not expose it (no reply structure in this phase;
/// documented migration-0011 decision).
#[derive(Debug, Clone, Serialize)]
pub struct CurationComment {
    pub id: Uuid,
    pub request_id: Uuid,
    pub author_id: Uuid,
    pub author_handle: String,
    /// NULL when soft-deleted (the content is retracted with the deletion).
    pub body: Option<String>,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    /// Who soft-deleted it (null for live comments) — the UI may show
    /// "deleted by X" for the moderator case.
    pub deleted_by_handle: Option<String>,
}

/// The comment-list payload: the flat thread (chronological) + the caller's
/// "new" state for the badge — comments created after the caller's last
/// thread view (`comment_seen_by`), EXCLUDING the caller's own and
/// soft-deleted ones. The mark-seen endpoint
/// (`POST .../comments/seen`) advances the caller's view.
#[derive(Debug, Clone, Serialize)]
pub struct CurationCommentList {
    pub comments: Vec<CurationComment>,
    pub new_comment_count: i64,
}

/// Body for `POST .../comments` — the markdown text (non-empty after trim,
/// capped at `MAX_CURATION_COMMENT_LEN`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurationCommentRequest {
    pub body: String,
}

// ---------------------------------------------------------------- revisions (Phase 19)

/// One line of the structured markdown diff (Phase 19). The diff is
/// STRUCTURED, not rendered HTML — the frontend decides how to paint the
/// lines. `text` carries the line content WITHOUT the trailing newline.
#[derive(Debug, Clone, Serialize)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffLineKind {
    Added,
    Removed,
    Unchanged,
}

/// A field-level old → new change (statement-level fields and subtask
/// fields share this shape). `old`/`new` are JSON values — `null` means the
/// value was SQL NULL / absent.
#[derive(Debug, Clone, Serialize)]
pub struct FieldChange {
    pub field: String,
    pub old: Option<serde_json::Value>,
    pub new: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubtaskChangeKind {
    /// Present only in the new revision.
    Added,
    /// Present only in the old revision.
    Removed,
    /// Kept subtask (matched by POSITION — see the revisions module docs)
    /// with at least one changed field.
    Modified,
}

/// One subtask's change between two revisions. Subtasks are matched by
/// POSITION within the statement (Phase 17 restarts positions at 0 on every
/// edit, so position is the stable index; content matching was rejected —
/// content is exactly what the diff is measuring).
#[derive(Debug, Clone, Serialize)]
pub struct SubtaskChange {
    pub position: i32,
    pub kind: SubtaskChangeKind,
    /// Field-level old → new changes. EMPTY for added/removed subtasks —
    /// the whole subtask moved, not individual fields.
    pub fields: Vec<FieldChange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReferenceSolutionChangeKind {
    Added,
    Removed,
    Changed,
}

/// A reference-solution change. Solutions carry no stable id, so pairing is
/// content-aware (Phase 20): solutions with the SAME language AND source on
/// both sides pair first (a verbatim solution is the same solution —
/// reordering or editing OTHER solutions must not mis-pair it), and the
/// remainder pair by language (first occurrence per language): an unpaired
/// old solution is removed, an unpaired new one is added, a paired one with
/// a different source is changed (see the revisions module docs).
#[derive(Debug, Clone, Serialize)]
pub struct ReferenceSolutionChange {
    pub kind: ReferenceSolutionChangeKind,
    pub language: Language,
    pub old_source: Option<String>,
    pub new_source: Option<String>,
}

/// The server-computed change summary between two revision snapshots —
/// markdown diff (structured line-level), subtask field-level changes and
/// reference-solution changes, plus a human headline for the revision list.
#[derive(Debug, Clone, Serialize)]
pub struct RevisionChangeSummary {
    /// Human-readable headline, e.g. "1 statement field changed, 1 subtask
    /// added" — the revision-list summary.
    pub headline: String,
    pub title_changed: bool,
    pub statement_md_changed: bool,
    pub language_changed: bool,
    pub io_mode_changed: bool,
    /// Old → new for the SMALL statement-level fields (title, language,
    /// io_mode). `statement_md` is deliberately absent — its old/new would
    /// double the payload; `md_diff` carries it.
    pub statement_field_changes: Vec<FieldChange>,
    /// Structured line-level markdown diff (old → new).
    pub md_diff: Vec<DiffLine>,
    pub subtask_changes: Vec<SubtaskChange>,
    pub subtasks_added: usize,
    pub subtasks_removed: usize,
    pub subtasks_modified: usize,
    /// Total field-level changes across kept (modified) subtasks.
    pub subtask_field_changes: usize,
    pub reference_solution_changes: Vec<ReferenceSolutionChange>,
}

/// One subtask inside a revision snapshot — the full content the review
/// needs (hidden-subtask inputs/expected outputs included; the snapshot is
/// only ever served through the author/curator-gated revision endpoints).
///
/// `hidden` is deliberately NOT snapshotted — it is derived (`hidden = NOT
/// is_example`, a DB constraint) and adding it would only invite drift.
/// Lifecycle fields (status/category/curation/closed_*) are NOT part of a
/// snapshot either — Phase 18 handoff: revisions record CONTENT only.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevisionSubtask {
    pub position: i32,
    pub is_example: bool,
    pub weight: f64,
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

/// The full content snapshot stored in `statement_revisions.snapshot`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevisionSnapshot {
    pub title: String,
    pub statement_md: String,
    pub language: Language,
    pub io_mode: IoMode,
    pub reference_solutions: Vec<ReferenceSolution>,
    pub subtasks: Vec<RevisionSubtask>,
}

/// One row of the revision list (GET .../revisions). Revision counts are
/// small, so the list is a plain array — no pagination.
#[derive(Debug, Clone, Serialize)]
pub struct RevisionListItem {
    pub revision_no: i32,
    pub author_id: Uuid,
    pub author_handle: String,
    pub created_at: DateTime<Utc>,
    /// Server-computed headline (e.g. "2 statement fields changed, 1 subtask
    /// added"). `null` for revision 1 — the creation baseline has no
    /// predecessor to diff against.
    pub change_headline: Option<String>,
}

/// One revision with its snapshot and the change summary vs the previous
/// revision (or vs `?from=` when provided). Author/curator-gated ONLY —
/// snapshots contain hidden-subtask data.
#[derive(Debug, Clone, Serialize)]
pub struct RevisionDetail {
    pub revision_no: i32,
    pub author_id: Uuid,
    pub author_handle: String,
    pub created_at: DateTime<Utc>,
    /// The revision immediately before this one (`null` for revision 1).
    pub previous_revision_no: Option<i32>,
    /// The full content snapshot — hidden-subtask data included.
    pub snapshot: RevisionSnapshot,
    /// Change summary vs `compared_against`. `null` only for revision 1
    /// without `?from=`.
    pub change_summary: Option<RevisionChangeSummary>,
    /// The revision the change summary was computed against (`null` when
    /// there is none).
    pub compared_against: Option<i32>,
}

// ---------------------------------------------------------------- statement validation (Phase 20)

/// Validation run status (migrations/0009 `statement_validation_status`).
/// Postgres enum — the repo's status-column convention (submission_status,
/// curation_decision, ...), bound as a typed sqlx value.
///
/// Semantics: `Running` = the job is queued/processing (`passed` is NULL);
/// `Passed`/`Failed` = the check ran (every reference solution vs ALL
/// subtasks); `Error` = the check could NOT complete (exhausted attempts,
/// lost job, worker restart) — terminal and negative (`passed` is false,
/// `detail.reason` carries why).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "statement_validation_status", rename_all = "lowercase")]
pub enum ValidationStatus {
    Running,
    Passed,
    Failed,
    Error,
}

impl ValidationStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ValidationStatus::Running => "running",
            ValidationStatus::Passed => "passed",
            ValidationStatus::Failed => "failed",
            ValidationStatus::Error => "error",
        }
    }
}

impl std::fmt::Display for ValidationStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One (reference solution × subtask) execution result inside
/// `per_subtask` — the reference TIMING for one subtask by one solution.
/// Contains no subtask inputs/expected outputs (the author authored both
/// sides; the endpoint is owner-gated regardless).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationSolutionRun {
    /// 0-based index into the statement's reference_solutions list.
    pub solution_index: i32,
    pub language: Language,
    pub verdict: SubtaskVerdict,
    /// Measured in-container program time (the Phase 11 basis) — null only
    /// when the run never executed (e.g. a compile failure).
    pub time_ms: Option<i32>,
    pub memory_kb: Option<i64>,
    /// true when the reference run exceeded the subtask's time_target_ms —
    /// a WARNING signal (the reference is slower than the target) even when
    /// the verdict is `correct` and the validation passed.
    pub exceeds_time_target: bool,
}

/// One subtask's validation record — position + the per-solution runs.
/// `time_target_ms` is the subtask's target AT VALIDATION TIME (the
/// comparison basis for `exceeds_time_target` — recorded so the result
/// stays correct even if the statement is edited later).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationSubtaskResult {
    pub position: i32,
    pub is_example: bool,
    pub time_target_ms: i32,
    pub results: Vec<ValidationSolutionRun>,
}

/// One failure inside `detail.failures` — which subtask, which solution,
/// why (the verdict + the judge's diff summary).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationFailure {
    pub solution_index: i32,
    pub language: Language,
    pub position: i32,
    pub is_example: bool,
    pub verdict: SubtaskVerdict,
    /// The judge's reason (diff summary / compile tail) — null when absent.
    pub reason: Option<String>,
}

/// The structured `detail` payload of a validation run.
///
/// Check-completed states (passed/failed) carry `failures` (empty when
/// passed) and `reason: null`. The error state (the check could not
/// complete) carries an empty `failures` and the `reason` — what failed
/// (exhausted attempts, lost job, worker restart).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationDetail {
    pub failures: Vec<ValidationFailure>,
    pub reason: Option<String>,
}

/// One validation run — `GET /api/author/statements/{slug}/validation`
/// (latest) and the `POST .../validate` response. Owner-gated ONLY (the
/// per-subtask data is the author's own; no public endpoint reads the
/// table). `detail`/`per_subtask` are null while running.
#[derive(Debug, Clone, Serialize)]
pub struct StatementValidation {
    pub id: Uuid,
    pub statement_id: Uuid,
    pub status: ValidationStatus,
    /// NULL while running; false on error (see the ValidationStatus docs).
    pub passed: Option<bool>,
    pub detail: Option<ValidationDetail>,
    pub per_subtask: Option<Vec<ValidationSubtaskResult>>,
    pub requested_by: Uuid,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

// ---------------------------------------------------------------- test generators (Phase 23)

/// Generator run kind (migrations/0010 `statement_generation_kind`).
/// `Generate` produces candidate subtasks for the authoring form; `Stress`
/// judges the SELECTED reference solution against the generated cases
/// ("does my reference solution reliably solve the generated cases").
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

impl std::fmt::Display for GenerationKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Generator run status (migrations/0010 `statement_generation_status`).
///
/// Semantics: `Running` = queued/processing (`result`/`detail` NULL);
/// `Completed` = the job ran and produced at least one usable case
/// (generate: >= 1 candidate; stress: the pipeline ran — the per-case report
/// is the outcome at any pass rate); `Failed` = the job ran but EVERY seed
/// failed (per-seed reasons in `result.seeds`); `Error` = the job could NOT
/// complete (exhausted attempts, lost job, worker restart — `detail.reason`
/// carries why). Terminal states always carry a reason where one applies.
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

impl std::fmt::Display for GenerationStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One reference solution's run for one generated seed (generation phase) —
/// did the solution produce an expected output cleanly, and how fast. The
/// synthesized generation runs use a generous budget (the generator time
/// budget + the harness memory cap), so `ok: true` means "clean exit"; the
/// candidate's expected output is the agreed stdout (every solution must
/// agree — a disagreement fails the seed).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerationSolutionRun {
    /// 0-based index into the statement's reference_solutions list.
    pub solution_index: i32,
    pub language: Language,
    /// true = clean run (exit 0) that produced output; false = crash /
    /// timeout / OOM / oversized output (the `reason` says which).
    pub ok: bool,
    pub time_ms: Option<i32>,
    pub memory_kb: Option<i64>,
    pub reason: Option<String>,
}

/// One seed's generation outcome — the per-case metadata (seed, generator
/// exit status, the generated input, the agreed expected output, and the
/// per-solution runs). `status = 'failed'` seeds carry the reason and no
/// input/expected (partial results are the norm — one bad seed never sinks
/// the run).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerationSeed {
    /// The seed number passed to the generator (argv[1]), 0-based.
    pub seed: i32,
    /// 'ok' | 'failed'.
    pub status: String,
    pub reason: Option<String>,
    /// The generator's exit code (null when the run never completed —
    /// timeout/kill).
    pub generator_exit_code: Option<i32>,
    /// The generated stdin input (null on failure).
    pub input: Option<String>,
    /// The agreed expected output — every reference solution's stdout, which
    /// must be byte-identical for the seed to yield a candidate (null on
    /// failure/disagreement).
    pub expected_output: Option<String>,
    /// One entry per reference solution (empty when the generator itself
    /// failed).
    pub solutions: Vec<GenerationSolutionRun>,
}

/// One stress-test case — the SELECTED reference solution judged against one
/// generated case's expected output (exact comparison — the candidate's
/// natural comparison; documented). Seeds whose generation failed are
/// reported as failed cases carrying the generation reason (no timing).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerationCase {
    pub seed: i32,
    /// 'pass' | 'fail'.
    pub status: String,
    pub reason: Option<String>,
    /// The stress run's timing (null when the case never ran — a generation
    /// failure, or a crash/timeout with no measurement).
    pub time_ms: Option<i32>,
    pub memory_kb: Option<i64>,
}

/// Stress-test summary (the headline numbers of the per-case report).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerationSummary {
    pub total: i32,
    pub passed: i32,
    pub failed: i32,
}

/// The typed `result` jsonb of a generator run (migrations/0010). `generate`
/// rows carry `candidate_count` + `seeds`; `stress` rows additionally carry
/// `cases` + `summary`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerationResult {
    /// Seeds that produced a candidate (input + agreed expected output).
    pub candidate_count: i32,
    /// Every seed's outcome, in seed order (ok AND failed).
    pub seeds: Vec<GenerationSeed>,
    /// Stress only: the per-case pass/fail report.
    pub cases: Option<Vec<GenerationCase>>,
    /// Stress only: the headline summary.
    pub summary: Option<GenerationSummary>,
}

/// The typed `detail` jsonb of a generator run — today only the
/// error/summary reason (NULL on a completed run).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerationDetail {
    pub reason: Option<String>,
}

/// One generator run — `POST .../generate-tests` / `POST .../stress-test`
/// responses and `GET .../generations/latest` (the polling endpoint).
/// Owner-gated ONLY (the generated inputs/expected outputs are author-
/// gated data; no public endpoint reads the table). `detail`/`result` are
/// null while running.
#[derive(Debug, Clone, Serialize)]
pub struct StatementGeneration {
    pub id: Uuid,
    pub statement_id: Uuid,
    pub kind: GenerationKind,
    pub status: GenerationStatus,
    /// The requested seed count (1..=50 — the API cap, mirrored by the DB
    /// CHECK).
    pub seed_count: i32,
    /// Stress only: the 0-based reference-solution index that was judged.
    pub stress_solution_index: Option<i32>,
    pub detail: Option<GenerationDetail>,
    pub result: Option<GenerationResult>,
    pub requested_by: Uuid,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

// ---------------------------------------------------------------- quality lint (Phase 20)

/// Lint finding severity. `Error` blocks publish and curation-submit
/// (400 with the findings); `Warning` is advisory — surfaced, never
/// blocking. The split is deliberate: errors are shapes that break the
/// statement (incoherent limits, malformed files payloads, language
/// mismatches, duplicate titles); warnings are quality signals (no
/// reference solution yet, duplicate solutions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LintSeverity {
    Error,
    Warning,
}

impl LintSeverity {
    pub fn as_str(&self) -> &'static str {
        match self {
            LintSeverity::Error => "error",
            LintSeverity::Warning => "warning",
        }
    }
}

/// One quality-lint finding. `code` is a STABLE identifier mirrored by the
/// client lint engine (apps/web/src/lib/lint.ts) — the two implementations
/// must agree on the code vocabulary; the message is human-readable and
/// free to evolve. `subtask_position` addresses a per-subtask finding
/// (null for statement-level findings).
#[derive(Debug, Clone, Serialize)]
pub struct LintFinding {
    pub severity: LintSeverity,
    pub code: String,
    pub message: String,
    pub subtask_position: Option<i32>,
}

/// The lint report — `GET /api/author/statements/{slug}/lint` (on demand).
/// The blocking publish/curation-submit paths 400 with the same findings
/// (error severity only gates; see `LintSeverity`).
#[derive(Debug, Clone, Serialize)]
pub struct LintReport {
    pub findings: Vec<LintFinding>,
}

// ---------------------------------------------------------------- admin (Phase 7)

/// The role an admin is allowed to assign (any role; the admin guards the
/// destructive cases). Kept as a plain string at the transport boundary and
/// parsed/validated server-side.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateUserRoleRequest {
    pub role: String,
}

// ---------------------------------------------------------------- admin statement tooling (Phase 18)

/// Body for POST /api/admin/statements/{id}/close. The reason is required —
/// a takedown is recorded for the audit trail and shown back to whoever
/// looks at the statement. Optional at the transport boundary so a missing
/// or blank reason produces the handler's clear 400 (not a deserialization
/// rejection).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloseStatementRequest {
    #[serde(default)]
    pub reason: Option<String>,
}

/// One statement row for the admin/moderator "Statements" tooling (Phase
/// 18). Carries the full moderation-relevant state: the raw lifecycle
/// `status` PLUS the close fields (`closed_at IS NOT NULL` means closed —
/// a closed statement keeps its `status` value; it was published when it
/// was closed). No hidden subtask data.
#[derive(Debug, Clone, Serialize)]
pub struct AdminStatementSummary {
    pub id: Uuid,
    pub slug: String,
    pub title: String,
    pub status: StatementStatus,
    pub category: StatementCategory,
    pub curation_status: CurationStatus,
    pub author_handle: String,
    /// Close lifecycle (Phase 18): non-null means the statement is closed.
    pub closed_at: Option<DateTime<Utc>>,
    pub closed_reason: Option<String>,
    /// Resolved moderator/admin who closed it (null when never closed or
    /// the closer's account was deleted — the FK is ON DELETE SET NULL).
    pub closed_by_handle: Option<String>,
    /// Cheap correlated count — enough to spot hot statements at a glance.
    pub submission_count: i64,
    pub created_at: DateTime<Utc>,
}

/// Body for PUT /api/admin/rate-limit.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateRateLimitRequest {
    pub value: i32,
}

/// Who last changed the rate limit (audit trail).
#[derive(Debug, Clone, Serialize)]
pub struct AuditActor {
    pub id: Uuid,
    pub handle: String,
}

/// The admin-facing view of one rate-limit config row (audit trail included).
#[derive(Debug, Clone, Serialize)]
pub struct RateLimitView {
    pub key: String,
    pub value: i32,
    pub updated_by: Option<AuditActor>,
    pub updated_at: DateTime<Utc>,
}

// ---------------------------------------------------------------- audit (Phase 10)

/// Query params for GET /api/admin/audit-events.
#[derive(Debug, Deserialize)]
pub struct ListAuditEventsQuery {
    #[serde(default)]
    pub page: Option<i64>,
    #[serde(default)]
    pub per_page: Option<i64>,
    /// Optional exact-action filter (e.g. `role_changed`).
    #[serde(default)]
    pub action: Option<String>,
}

/// One audit event, with the actor's handle resolved (null for system
/// actions or deleted actors). `detail` is the action-specific payload —
/// never contains secrets (temporary passwords are not recorded).
#[derive(Debug, Clone, Serialize)]
pub struct AuditEventView {
    pub id: Uuid,
    pub actor_id: Option<Uuid>,
    pub actor_handle: Option<String>,
    pub action: String,
    pub target_type: Option<String>,
    pub target_id: Option<Uuid>,
    pub detail: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

/// Response of POST /api/admin/users/{id}/reset-password. The temp password
/// is shown exactly once — it is never stored (only its Argon2id hash) and
/// never recorded in the audit log.
#[derive(Debug, Serialize)]
pub struct AdminPasswordResetResponse {
    pub user: User,
    pub temp_password: String,
}

/// Submission throughput/status counts (judge jobs).
#[derive(Debug, Clone, Serialize)]
pub struct SubmissionStats {
    pub total: i64,
    pub queued: i64,
    pub compiling: i64,
    pub running: i64,
    pub scored: i64,
    pub failed: i64,
    pub last_hour: i64,
    pub last_24h: i64,
    pub last_7d: i64,
}

/// Judge-run aggregate. `avg_duration_ms` is rounded to the nearest ms.
#[derive(Debug, Clone, Serialize)]
pub struct JudgeRunStats {
    pub total: i64,
    pub last_24h: i64,
    pub avg_duration_ms: Option<i64>,
}

/// Admin overview: jobs/submissions, status and throughput (Phase 7).
/// `queue_depth` is the number of jobs waiting in the judging queue right
/// now; `processing_depth` the number claimed by workers (the Phase 11
/// processing list). Both are `null` when the queue is unreachable (or not
/// configured) — never faked.
#[derive(Debug, Clone, Serialize)]
pub struct AdminStats {
    pub users: i64,
    pub submissions: SubmissionStats,
    pub judge_runs: JudgeRunStats,
    pub queue_depth: Option<i64>,
    pub processing_depth: Option<i64>,
}

// ---------------------------------------------------------------- profiles & reputation (Phase 25)

/// Reputation award type (migrations/0012 `reputation_event_type`). The
/// closed vocabulary of the lean reputation system (docs/PLAN.md §9 roadmap
/// 4): `CuratorAccepted` = a statement was approved by a curator (+10, the
/// approve transaction's award); `FirstPublish` = a user-created statement
/// published for the first time (+1, the publish transaction's award —
/// deduped per statement by the migration's partial unique index).
///
/// Never serialized into a public payload in Phase 25 (the profile shows the
/// `users.reputation` number; the events log is the audit trail) — the enum
/// exists so the award paths bind a typed value instead of a raw string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "reputation_event_type", rename_all = "snake_case")]
pub enum ReputationEventType {
    CuratorAccepted,
    FirstPublish,
}

/// One statement in a public profile's contribution history. PUBLIC fields
/// only — the same visibility class as the browse cards (no hidden subtasks,
/// no reference solutions, no generator sources). The Phase 25 scope
/// decision: the profile lists PUBLISHED, OPEN statements only (the exact
/// browse visibility rule) with the curation badge they would show in browse
/// (`category`); drafts are private, closed statements stay off the public
/// surface (a takedown must not resurrect on a profile). `status` rides the
/// contract for completeness (always `published` under that filter).
#[derive(Debug, Clone, Serialize)]
pub struct UserProfileStatement {
    pub slug: String,
    pub title: String,
    pub category: StatementCategory,
    pub curation_status: CurationStatus,
    pub status: StatementStatus,
    pub created_at: DateTime<Utc>,
}

/// The profile's submission activity — COUNTS ONLY (the spec's
/// public-safe shape: no raw submission data, no per-submission rows, no
/// scores). `total` = every submission the user ever made (any status);
/// `scored` = the ones that reached a terminal scored state.
#[derive(Debug, Clone, Serialize)]
pub struct UserProfileSubmissions {
    pub total: i64,
    pub scored: i64,
}

/// The public profile payload — `GET /api/users/{handle}/profile` (no auth).
///
/// LEAK RULE (pinned by the phase-25 leak-scan test): the profile carries
/// ONLY the public surface — handle, role (public: browse shows it), joined
/// date, reputation, contribution history, submission COUNTS. No email, no
/// user id, no password hash, no `auth_version`, no rate-limit state, no
/// submission rows. The DTO is built explicitly from public columns only.
#[derive(Debug, Clone, Serialize)]
pub struct UserProfile {
    pub handle: String,
    pub role: Role,
    /// The account's creation date (the profile's "joined date").
    pub joined_at: DateTime<Utc>,
    pub reputation: i32,
    /// Published + open statements authored, newest first.
    pub statements: Vec<UserProfileStatement>,
    pub submissions: UserProfileSubmissions,
}

// ---------------------------------------------------------------- favourites & collections (Phase 26)

/// Collection visibility (migration 0013). DECISION: an enum (the repo's
/// status-column convention) rather than a boolean — it leaves room for a
/// future visibility tier without a destructive change. `public` collections
/// list for everyone; `private` ones only for their owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "collection_visibility", rename_all = "lowercase")]
pub enum CollectionVisibility {
    Public,
    Private,
}

impl CollectionVisibility {
    pub fn as_str(&self) -> &'static str {
        match self {
            CollectionVisibility::Public => "public",
            CollectionVisibility::Private => "private",
        }
    }
}

/// One row of `GET /api/me/favourites`: the statement's PUBLIC DTO (the
/// hidden-subtask rule — only [`StatementSummary`] surfaces) + the favourite
/// state. `is_favourited` is always `true` here (every row IS a favourite);
/// it rides the contract so a UI heart can bind uniformly. `favourited_at`
/// is when the favourite was added (the list orders by it, newest first).
#[derive(Debug, Clone, Serialize)]
pub struct FavouriteStatement {
    #[serde(flatten)]
    pub statement: StatementSummary,
    pub is_favourited: bool,
    pub favourited_at: DateTime<Utc>,
}

/// The response of the favourite toggle (`POST
/// /api/statements/{slug}/favourite`) — the NEW state.
#[derive(Debug, Clone, Serialize)]
pub struct FavouriteToggleResponse {
    pub is_favourited: bool,
}

/// Request body of `POST /api/collections/{slug}/items`. `position` is
/// OPTIONAL: absent appends (max position + 1); present inserts at that
/// position (gaps allowed — the documented ordering shape).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddCollectionItemRequest {
    pub statement_id: Uuid,
    #[serde(default)]
    pub position: Option<i32>,
}

/// Request body of `PUT /api/collections/{slug}/items/order` — the FULL
/// ordered list of the collection's currently-visible statement ids. The
/// set must match the collection's visible items exactly (a 400 otherwise);
/// the handler renumbers them to 0..n-1.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReorderCollectionItemsRequest {
    pub statement_ids: Vec<Uuid>,
}

/// A collection in list/detail form. PUBLIC fields only — the owner handle
/// is public (profiles link it), the item count is public; no private data.
/// `is_owner` tells the caller whether THEY own it (drives the owner
/// controls on the collection pages; `false` for anonymous callers).
#[derive(Debug, Clone, Serialize)]
pub struct CollectionSummary {
    pub id: Uuid,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub visibility: CollectionVisibility,
    /// The spec's "admin/creator official collections" — settable only by
    /// curator/admin (documented role gate). Official collections are
    /// public by definition (migration 0013 CHECK + the API's force-public
    /// rule), so they surface for everyone regardless of the owner.
    pub is_official: bool,
    pub owner_handle: String,
    /// The number of items whose statements are currently VISIBLE
    /// (published + open — the same rule as the items list itself, so the
    /// count never disagrees with what the detail page renders).
    pub item_count: i64,
    pub is_owner: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// One item of a collection — the statement's PUBLIC DTO at its position.
/// The hidden-subtask rule stands: favourites/collections reference
/// statements, but only the public [`StatementSummary`] surfaces (no hidden
/// subtasks, no reference solutions, no generator sources).
#[derive(Debug, Clone, Serialize)]
pub struct CollectionItem {
    /// The statement's UUID — Phase 26: the items endpoints are
    /// statement_id-keyed (the spec's shape), so the owner's UI needs it
    /// from the collection detail (the public summary is slug-keyed). Not
    /// a secret (see `StatementDetail.id`).
    pub statement_id: Uuid,
    pub position: i32,
    pub statement: StatementSummary,
}

/// `GET /api/collections/{slug}` — the collection + its ordered items.
/// Visibility-enforced: private collections 404 for non-owners (the
/// documented 404-vs-403 choice — existence is hidden, matching the
/// statement-endpoint convention). Items whose statements are no longer
/// published+open are filtered out of the list (a takedown must not
/// resurrect through a collection; an unpublished draft must not leak).
#[derive(Debug, Clone, Serialize)]
pub struct CollectionDetail {
    #[serde(flatten)]
    pub summary: CollectionSummary,
    pub items: Vec<CollectionItem>,
}

/// `POST /api/collections` body. `slug` is OPTIONAL (user-chosen or
/// auto-generated from the title — the documented decision); `visibility`
/// defaults to `public`; `is_official` is honoured for curator/admin
/// callers ONLY (a non-staff caller setting it to true is a 400 — no
/// silent downgrade).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateCollectionRequest {
    pub title: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub visibility: Option<CollectionVisibility>,
    #[serde(default)]
    pub is_official: Option<bool>,
}

/// `PATCH /api/collections/{slug}` body — every field optional.
/// `is_official` is staff-only (curator/admin); the rest are owner-only.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateCollectionRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub visibility: Option<CollectionVisibility>,
    #[serde(default)]
    pub is_official: Option<bool>,
}

// ---------------------------------------------------------------- Phase 27: discussions

/// Max characters for a discussion comment body (migration 0014 — the same
/// vocabulary as [`MAX_CURATION_COMMENT_LEN`]).
pub const MAX_DISCUSSION_COMMENT_LEN: usize = 10_000;

/// Max characters for a comment-report reason (migration 0014).
pub const MAX_COMMENT_REPORT_REASON_LEN: usize = 2_000;

/// A discussion comment as returned by the API. `body` is NULL when the
/// comment has been soft-deleted (the API retracts the content with the
/// deletion — the Phase 24 pattern); the UI renders a "[deleted]" placeholder.
/// `parent_id` is Some for a REPLY (two-level threading: a reply's parent is
/// always a top-level comment — the API enforces the depth rule).
#[derive(Debug, Clone, Serialize)]
pub struct DiscussionComment {
    pub id: Uuid,
    pub statement_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub author_id: Uuid,
    pub author_handle: String,
    /// NULL when soft-deleted (the content is retracted with the deletion).
    pub body: Option<String>,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    /// Who soft-deleted it (null for live comments) — the UI may show
    /// "deleted by X" for the moderator case.
    pub deleted_by_handle: Option<String>,
}

/// One top-level comment WITH its replies — the two-level thread unit the
/// list endpoint paginates over. `replies` are the direct children of
/// `comment` (a reply never carries replies of its own — the depth rule).
#[derive(Debug, Clone, Serialize)]
pub struct DiscussionThreadItem {
    pub comment: DiscussionComment,
    pub replies: Vec<DiscussionComment>,
}

/// Body for `POST /api/statements/{slug}/comments`. `parent_id` is OPTIONAL
/// (None = a top-level comment; Some = a reply to that top-level comment).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscussionCommentRequest {
    pub body: String,
    #[serde(default)]
    pub parent_id: Option<Uuid>,
}

/// A comment report as returned by the moderator/admin queue. Carries the
/// reported comment's author + body (NULL when the comment was soft-deleted)
/// and the statement it lives on, so a moderator can act without leaving the
/// queue. `status` is the [`CommentReportStatus`].
#[derive(Debug, Clone, Serialize)]
pub struct CommentReport {
    pub id: Uuid,
    pub comment_id: Uuid,
    pub comment_author_id: Uuid,
    pub comment_author_handle: String,
    /// NULL when the reported comment was soft-deleted (retracted).
    pub comment_body: Option<String>,
    pub comment_created_at: DateTime<Utc>,
    pub statement_id: Uuid,
    pub statement_slug: String,
    pub statement_title: String,
    pub reporter_id: Uuid,
    pub reporter_handle: String,
    pub reason: String,
    pub status: CommentReportStatus,
    pub resolved_by: Option<Uuid>,
    pub resolved_by_handle: Option<String>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// Body for `POST /api/statements/{slug}/comments/{id}/report` — the
/// reporter's reason (non-empty after trim, capped at
/// [`MAX_COMMENT_REPORT_REASON_LEN`]).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommentReportRequest {
    pub reason: String,
}

/// Body for `POST /api/admin/comment-reports/{id}/resolve` — the moderator's
/// action. `resolve` = the report is UPHELD (the comment is soft-deleted);
/// `dismiss` = the report is REJECTED (the comment stays). Validated in the
/// handler (a plain String here so the handler owns the 400 message).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommentReportActionRequest {
    pub action: String,
}

/// The report-queue status (migration 0014 — the `comment_report_status`
/// Postgres enum). Serde + sqlx labels are the lowercase enum labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "comment_report_status", rename_all = "lowercase")]
pub enum CommentReportStatus {
    Pending,
    Resolved,
    Dismissed,
}

impl CommentReportStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            CommentReportStatus::Pending => "pending",
            CommentReportStatus::Resolved => "resolved",
            CommentReportStatus::Dismissed => "dismissed",
        }
    }
}

// ---------------------------------------------------------------- leaderboards (Phase 29)

/// One row of the PER-STATEMENT leaderboard (`GET
/// /api/statements/{slug}/leaderboard`).
///
/// LEAK RULE: the row carries ONLY the public surface — rank, handle,
/// role (public: the profile + browse already expose it), the two cached
/// scores and the best's timestamp. No user id, no email (pinned by the
/// phase-29 API tests' key-set assertions).
#[derive(Debug, Clone, Serialize)]
pub struct LeaderboardEntry {
    /// 1-based position on the board (best_score DESC, best_achieved_at
    /// ASC, handle ASC — deterministic).
    pub rank: i64,
    pub handle: String,
    pub role: Role,
    /// The highest aggregate ever scored on this statement (0..=100).
    pub best_score: f64,
    /// The most recent aggregate scored on this statement (0..=100).
    pub latest_score: f64,
    /// When the BEST was achieved — the earliest-achieved tie-break key.
    pub best_achieved_at: DateTime<Utc>,
    /// True when this row IS the caller (the "your rank" highlight).
    pub is_you: bool,
}

/// The CALLER's standing on a board — the "your rank" row.
///
/// Present for authenticated callers who have a score (even when opted
/// out or outside the top N — the self view always shows the caller their
/// own data); `null` for anonymous callers and for callers without a
/// score. `opted_out` tells the UI to explain the hidden row.
#[derive(Debug, Clone, Serialize)]
pub struct LeaderboardYou {
    /// The caller's rank on the FULL scored population (opt-out never
    /// changes ranks — it only hides rows; documented in the handler).
    pub rank: i64,
    pub best_score: f64,
    pub latest_score: f64,
    pub best_achieved_at: DateTime<Utc>,
    /// True when the caller has opted out of the public boards.
    pub opted_out: bool,
}

/// `GET /api/statements/{slug}/leaderboard` — the per-statement board.
///
/// `entries` = the public top N (opted-out users excluded from OTHER
/// callers' boards; the caller's OWN row rides the list flagged `is_you`
/// even when opted out — the self-view exception; admins see everyone).
/// `participants` = the number of users with a score on the statement
/// (opt-out does not change it — ranks are population-based).
#[derive(Debug, Clone, Serialize)]
pub struct StatementLeaderboardResponse {
    pub entries: Vec<LeaderboardEntry>,
    pub you: Option<LeaderboardYou>,
    pub participants: i64,
}

/// One row of the GLOBAL leaderboard (`GET /api/leaderboards`).
///
/// `total` = the SUM of the user's per-statement BEST scores across the
/// counted statements (the documented formula — see
/// handlers/leaderboard.rs): every PUBLISHED + OPEN statement the user has
/// a score on. Closed/unpublished statements' scores never count.
#[derive(Debug, Clone, Serialize)]
pub struct GlobalLeaderboardEntry {
    /// 1-based position (total DESC, earliest best_achieved_at ASC, handle
    /// ASC — deterministic).
    pub rank: i64,
    pub handle: String,
    pub role: Role,
    /// The sum of per-statement bests (the documented global formula).
    pub total: f64,
    /// How many statements the sum spans (context for `total`).
    pub statements_scored: i64,
    /// True when this row IS the caller (the "your rank" highlight).
    pub is_you: bool,
}

/// The CALLER's standing on the global board — the "your rank" row (same
/// self-view rule as [`LeaderboardYou`]).
#[derive(Debug, Clone, Serialize)]
pub struct GlobalLeaderboardYou {
    /// The caller's rank on the FULL counted population (opt-out never
    /// changes ranks — it only hides rows).
    pub rank: i64,
    pub total: f64,
    pub statements_scored: i64,
    /// True when the caller has opted out of the public boards.
    pub opted_out: bool,
}

/// `GET /api/leaderboards` — the global board (sum of per-statement bests;
/// the formula is documented in handlers/leaderboard.rs).
#[derive(Debug, Clone, Serialize)]
pub struct GlobalLeaderboardResponse {
    pub entries: Vec<GlobalLeaderboardEntry>,
    pub you: Option<GlobalLeaderboardYou>,
    /// The number of users with at least one counted best (opt-out does
    /// not change it — ranks are population-based).
    pub participants: i64,
}

// ------------------------------------------------- Phase 30: practice sessions

/// Practice session status (migration 0017). The lifecycle: `active` →
/// `summary` (ended — the summary is computed + stored) or `active` →
/// `abandoned`. Both terminal states are immutable (the API 409s any
/// transition out of one; the DB's ended_at CHECK pins the shape).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "practice_session_status", rename_all = "lowercase")]
pub enum PracticeSessionStatus {
    Active,
    Summary,
    Abandoned,
}

impl PracticeSessionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            PracticeSessionStatus::Active => "active",
            PracticeSessionStatus::Summary => "summary",
            PracticeSessionStatus::Abandoned => "abandoned",
        }
    }
}

/// Request body of `POST /api/practice/sessions` — the picked problems +
/// the time budget. `time_budget_minutes` is MINUTES (the documented
/// unit) bounded 5..=480 (400 outside); `statement_slugs` must carry 1..=20
/// published + open statements (400/404 otherwise — see
/// handlers/practice.rs). The pick order IS the session's problem order
/// (positions 0..n-1, fixed at start).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreatePracticeSessionRequest {
    pub time_budget_minutes: i32,
    pub statement_slugs: Vec<String>,
}

/// One problem of a practice session — the statement's PUBLIC summary
/// (the hidden-subtask rule: session items never extend statements) +
/// the fixed position (0..n-1, the pick order).
#[derive(Debug, Clone, Serialize)]
pub struct PracticeSessionItem {
    pub statement_id: Uuid,
    pub position: i32,
    pub statement: StatementSummary,
}

/// One problem row of a STORED session summary (computed on `end` — the
/// snapshot). `best_score` is the highest aggregate pct among the
/// session-tagged submissions for the problem (the submission's LATEST
/// judge run's aggregate — the results page's rule; null when the problem
/// was never scored during the session). `best_submission_id` names the
/// submission achieving it (ties keep the EARLIEST submission — the
/// leaderboard's "earliest wins" philosophy). `attempts` counts every
/// session-tagged submission for the problem (scored or not).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PracticeSessionSummaryProblem {
    pub statement_id: Uuid,
    /// Snapped at `end` (the record keeps the title/slug even if the
    /// statement is renamed or deleted later).
    pub statement_slug: String,
    pub statement_title: String,
    pub position: i32,
    pub attempts: i64,
    pub best_score: Option<f64>,
    pub best_submission_id: Option<Uuid>,
}

/// The STORED session summary (`practice_sessions.summary`, computed on
/// `end` — the documented store-on-end snapshot). Totals: `total_score` =
/// the sum of the per-problem bests (a problem without a best contributes
/// 0 — an honest record: unscored problems drag the total); `average_score`
/// = total over ALL session problems (the fixed problem set is the
/// denominator); `problems_scored` = the problems with a best; `attempts` =
/// the total tagged submissions. `elapsed_seconds` = started_at → ended_at.
///
/// Scores/titles only — all owner-visible (the session is private); no
/// hidden-subtask data (the phase-30 tests pin the key sets).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PracticeSessionSummary {
    pub elapsed_seconds: i64,
    pub problems: Vec<PracticeSessionSummaryProblem>,
    pub total_score: f64,
    pub average_score: f64,
    pub problems_scored: i64,
    pub attempts: i64,
}

/// `GET /api/practice/sessions/current` + `GET /api/practice/sessions/{id}`
/// — the session with its items + the stored summary (when summarized).
/// `elapsed_seconds` is live for an active session (now − started_at) and
/// frozen (ended_at − started_at) for a terminal one.
#[derive(Debug, Clone, Serialize)]
pub struct PracticeSessionDetail {
    pub id: Uuid,
    pub status: PracticeSessionStatus,
    pub time_budget_minutes: i32,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub elapsed_seconds: i64,
    pub items: Vec<PracticeSessionItem>,
    /// The stored snapshot — present only once the session is summarized
    /// (null while active/abandoned).
    pub summary: Option<PracticeSessionSummary>,
}

/// One row of `GET /api/practice/sessions` — the caller's session history
/// (newest first, paginated). Carries the stored summary (when summarized)
/// so the history renders per-session totals without N detail fetches.
#[derive(Debug, Clone, Serialize)]
pub struct PracticeSessionHistoryItem {
    pub id: Uuid,
    pub status: PracticeSessionStatus,
    pub time_budget_minutes: i32,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    /// The session's problem count (fixed at start).
    pub item_count: i64,
    pub summary: Option<PracticeSessionSummary>,
}

// ------------------------------------------------------- Phase 31: contests

/// Contest status (migration 0018). The lifecycle: `draft` → `published` →
/// `finished`/`cancelled`. `finished` and `cancelled` are TERMINAL (the API
/// 409s any transition out of one). Phase 32 adds the auto-finish
/// transition at `ends_at`; Phase 31 finishes manually.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "contest_status", rename_all = "lowercase")]
pub enum ContestStatus {
    Draft,
    Published,
    Finished,
    Cancelled,
}

impl ContestStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ContestStatus::Draft => "draft",
            ContestStatus::Published => "published",
            ContestStatus::Finished => "finished",
            ContestStatus::Cancelled => "cancelled",
        }
    }
}

/// Contest visibility (migration 0018 — the repo's visibility-enum
/// convention, like `collection_visibility`). Public contests list for
/// everyone; private ones only for their creator and admins (the detail
/// 404s for everyone else — existence hidden).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "contest_visibility", rename_all = "lowercase")]
pub enum ContestVisibility {
    Public,
    Private,
}

impl ContestVisibility {
    pub fn as_str(&self) -> &'static str {
        match self {
            ContestVisibility::Public => "public",
            ContestVisibility::Private => "private",
        }
    }
}

/// The contest's WINDOW STATE — computed server-side (now vs the window)
/// and carried by the detail DTO. Independent of `status`: a draft's
/// window may be "open" time-wise (participation is still blocked — the
/// tagging validation requires `published` AND inside the window).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContestWindowState {
    /// now < starts_at — the window has not opened yet.
    NotStarted,
    /// starts_at <= now <= ends_at — the window is open.
    Open,
    /// now > ends_at — the window has closed.
    Ended,
}

/// Request body of `POST /api/contests` — the contest's schedule + card.
/// `slug` is user-chosen or auto-generated from the title (the collections'
/// shape); `visibility` defaults to public; the contest is DRAFT by
/// default (status is not settable here — the lifecycle endpoints own it).
/// The window MAY be in the past at creation (documented decision — the
/// lifecycle gates participation; `publish` requires `ends_at > now()`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateContestRequest {
    pub slug: Option<String>,
    pub title: String,
    pub description_md: Option<String>,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub visibility: Option<ContestVisibility>,
}

/// Request body of `PATCH /api/contests/{slug}` — the editable card/schedule
/// fields. Edit rules (documented in handlers/contests.rs): draft → all of
/// these editable; published → the WINDOW is locked (the contest is live)
/// but title/description/visibility stay editable; finished/cancelled →
/// immutable (409). The slug is never editable (URL stability).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateContestRequest {
    pub title: Option<String>,
    pub description_md: Option<String>,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub visibility: Option<ContestVisibility>,
}

/// Request body of `POST /api/contests/{slug}/problems` — add a problem.
/// `position` is optional: absent appends (max + 1), present inserts at
/// that position (gaps allowed — the collection_items ordering shape). The
/// statement must be published + open (404 otherwise — the collections'
/// rule). Draft-only (a published contest's problem set is locked — 409).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddContestProblemRequest {
    pub statement_id: Uuid,
    pub position: Option<i32>,
}

/// One row of `GET /api/contests` — the visibility-filtered listing. The
/// listing carries the public card data only (status/window/problem-count —
/// never hidden data). `problem_count` counts only the contest's VISIBLE
/// problems (published + open — the collections' count rule, so the count
/// never disagrees with the detail page's list). `is_manager` is true for
/// the creator and admins (the management affordance's data source).
#[derive(Debug, Clone, Serialize)]
pub struct ContestSummary {
    pub id: Uuid,
    pub slug: String,
    pub title: String,
    pub status: ContestStatus,
    pub visibility: ContestVisibility,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub problem_count: i64,
    pub creator_handle: String,
    pub is_manager: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// One problem of a contest — the statement's PUBLIC summary (the
/// hidden-subtask rule: contest problems never extend statements) + the
/// position (the problem order).
#[derive(Debug, Clone, Serialize)]
pub struct ContestProblem {
    pub statement_id: Uuid,
    pub position: i32,
    pub statement: StatementSummary,
}

/// The caller's participation state in a contest (rides the detail DTO for
/// authenticated callers; `null` for anonymous). Lean this phase: the
/// tagged-submission COUNT (standings are Phase 32 — computed live over
/// the window, never from this counter).
#[derive(Debug, Clone, Serialize)]
pub struct ContestYourParticipation {
    /// The caller's submissions tagged with this contest.
    pub submission_count: i64,
}

/// `GET /api/contests/{slug}` — the contest detail: the summary fields +
/// the description + the ORDERED problem list + the server-computed
/// `window_state` + the caller's participation state (when authed).
/// Visibility-enforced (private → creator/admin only; 404 otherwise).
#[derive(Debug, Clone, Serialize)]
pub struct ContestDetail {
    #[serde(flatten)]
    pub summary: ContestSummary,
    pub description_md: String,
    pub problems: Vec<ContestProblem>,
    pub window_state: ContestWindowState,
    /// The caller's participation — `null` for anonymous callers.
    pub you: Option<ContestYourParticipation>,
}

/// One row of `GET /api/statements/{slug}/contests` — a contest that is
/// LIVE (published + inside its window) AND includes the statement, with
/// the visibility filter applied (public contests for everyone; private
/// only for their creator/admins). Powers the statement page's "submit to
/// this contest" offer + the submit page's tagging checkbox (the Phase 30
/// "solve in this session" parallel). The `id` is the tag the submit
/// endpoint validates.
#[derive(Debug, Clone, Serialize)]
pub struct StatementContestRef {
    pub id: Uuid,
    pub slug: String,
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
}

// ------------------------------------------------------- Phase 32: standings

/// The standings' lifecycle state (Phase 32 — the spec: "live standings
/// until `ends_at`, final after"). Computed LAZILY at read time (the
/// auto-finish decision — documented in handlers/contests.rs): a published
/// contest past `ends_at` reports `final` WITHOUT a worker job or a status
/// flip (the manual finish remains available).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContestStandingsState {
    /// The board is LIVE — it grows as in-window scored submissions are
    /// judged. A published contest whose window has not opened yet is also
    /// `live` (the board is simply empty until the window opens — no
    /// submission can be tagged before it).
    Live,
    /// The board is FINAL — frozen: the window has ended (`now > ends_at`),
    /// or the contest is `finished`/`cancelled` (terminal — no new tags can
    /// arrive; the board is the record).
    Final,
}

/// One problem COLUMN of the standings board — the contest's VISIBLE
/// problems (published + open — the same item-visibility rule as the detail
/// page's problem list; a takedown must not resurrect through a public
/// board), ordered by position. The hidden-subtask rule: titles/slugs are
/// the public surface; nothing else rides the column.
#[derive(Debug, Clone, Serialize)]
pub struct ContestStandingsProblem {
    pub statement_id: Uuid,
    pub statement_slug: String,
    pub statement_title: String,
    pub position: i32,
}

/// One user's BEST on one problem (inside the window) — the Phase 30
/// aggregation shape: the highest aggregate pct among the user's
/// contest-tagged IN-WINDOW SCORED submissions for the problem; the tie
/// keeps the EARLIEST submission (`submitted_at ASC`, then
/// `submission_id ASC`). `achieved_at` is the winning submission's
/// `created_at` (immutable after judging — the Phase 30 template's
/// `submitted_at`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContestStandingsBest {
    pub statement_id: Uuid,
    /// The best aggregate pct (0..=100) — the problem's contribution to the
    /// user's total.
    pub best_score: f64,
    /// When the best submission was made (the earliest-achieved key).
    pub achieved_at: DateTime<Utc>,
}

/// One user's row on the standings board. LEAK RULE (the Phase 29 pattern):
/// the row carries ONLY the public surface — rank, handle, role (public:
/// the profile + browse already expose it), the total, the tie-break key
/// and the per-problem bests (scores/titles are public per the contest's
/// visibility). No user id, no email (pinned by the phase-32 tests' key-set
/// assertions).
#[derive(Debug, Clone, Serialize)]
pub struct ContestStandingsEntry {
    /// 1-based position on the board (total DESC, first_best ASC, handle
    /// ASC — deterministic; ranks NEVER move for opt-out).
    pub rank: i64,
    pub handle: String,
    pub role: Role,
    /// The user's total — the SUM of the per-problem bests (the spec).
    pub total: f64,
    /// The EARLIEST per-problem best time across the user's bests — the
    /// tie-break key (the Phase 29 global board's `first_best` semantics:
    /// total DESC → first_best ASC → handle ASC).
    pub first_best: DateTime<Utc>,
    /// The user's per-problem bests — SPARSE (only problems with a scored
    /// in-window best; a problem without one contributes 0 to the total and
    /// renders as an empty cell), ordered by `statement_id` (the UI aligns
    /// cells to the `problems` columns by `statement_id`).
    pub problems: Vec<ContestStandingsBest>,
    /// True when this row IS the caller (the "your rank" highlight — the
    /// Phase 29 pattern).
    pub is_you: bool,
}

/// The caller's standing on the board (rides the standings response for
/// authenticated callers; `null` for anonymous callers AND for callers
/// without an in-window scored best — the board has no zero rows, the
/// Phase 29 rule). `opted_out` powers the UI's self-view note (the Phase
/// 29 pattern: the opted-out caller ALWAYS sees their own row).
#[derive(Debug, Clone, Serialize)]
pub struct ContestStandingsYou {
    /// The caller's rank over the FULL board population (opt-out never
    /// moves ranks — the Phase 29 rule).
    pub rank: i64,
    pub total: f64,
    /// The number of problems the caller has a best on.
    pub problems_scored: i64,
    pub opted_out: bool,
}

/// `GET /api/contests/{slug}/standings` — the contest standings, computed
/// LIVE over the window (NOT a stored snapshot — the Phase 31 handoff):
/// per-problem best over the contest-tagged submissions INSIDE the closed
/// window (`starts_at <= submitted_at <= ends_at`), user total = the sum of
/// the per-problem bests, tie-break earliest-achieved, the caller's rank.
/// Visibility: per the contest's visibility (public → everyone; private →
/// creator/admin — 404 for others, the Phase 31 rule). Opt-out: honored
/// with the Phase 29 self/admin exceptions (documented in the handler).
#[derive(Debug, Clone, Serialize)]
pub struct ContestStandingsResponse {
    /// `live` until `ends_at`, `final` after (the lazy auto-finish —
    /// computed at read time; no worker job, no status flip).
    pub state: ContestStandingsState,
    /// The problem COLUMNS (the contest's visible problems, position
    /// order) — a draft contest's board is empty (problems: []).
    pub problems: Vec<ContestStandingsProblem>,
    /// The ranked entries — the FULL board (no cap: the participant pool is
    /// bounded by the contest's visibility + window; the leaderboard's top
    /// N exists for the global board's scale — documented in the handler).
    pub entries: Vec<ContestStandingsEntry>,
    /// The caller's standing — `null` for anonymous callers + callers
    /// without an in-window scored best.
    pub you: Option<ContestStandingsYou>,
    /// The rank population — every user with at least one in-window scored
    /// best (opt-out does NOT change it — the Phase 29 rule).
    pub participants: i64,
}
