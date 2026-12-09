// Typed contracts for the Prepass API. Keep in sync with
// apps/api/src/models.rs — the API and the frontend must agree on the
// shapes of every payload (AGENTS.md §6).

// Keep in sync with apps/api/src/models.rs — the API and the frontend must
// agree on the shapes of every payload (AGENTS.md §6). Rust/C/Go added in
// Phase 12 (language enum: migrations/0001 + 0006).
export type Language = 'python' | 'cpp' | 'java' | 'rust' | 'c' | 'go';
export type IoMode = 'stdin' | 'files' | 'both';
export type StatementCategory = 'curated' | 'user_uploaded';
export type CurationStatus = 'none' | 'pending' | 'approved' | 'rejected';
export type StatementStatus = 'draft' | 'published' | 'closed';
export type ComparisonType =
  | 'exact'
  | 'numeric_tolerance'
  | 'unordered_lines'
  | 'file_diff'
  | 'custom_evaluator';
export type UserRole = 'user' | 'author' | 'curator' | 'moderator' | 'admin';

export interface FileEntry {
  path: string;
  content_b64: string;
}

export interface ReferenceSolution {
  language: Language;
  source: string;
}

export interface SubtaskInput {
  is_example: boolean;
  weight?: number;
  io_mode?: IoMode;
  input_text?: string;
  input_files?: FileEntry[];
  expected_output?: string;
  expected_files?: FileEntry[];
  time_target_ms: number;
  time_limit_ms: number;
  memory_limit_mb: number;
  comparison: ComparisonType;
  tolerance?: number;
  evaluator_source?: string;
  evaluator_args?: unknown;
}

export interface CreateStatementRequest {
  slug?: string;
  title: string;
  statement_md: string;
  language: Language;
  io_mode: IoMode;
  reference_solutions?: ReferenceSolution[];
  subtasks: SubtaskInput[];
}

export interface StatementSummary {
  slug: string;
  title: string;
  language: Language;
  io_mode: IoMode;
  category: StatementCategory;
  curation_status: CurationStatus;
  status: StatementStatus;
  author_handle: string;
  created_at: string;
  hidden_subtask_count: number;
  /** Phase 18 close lifecycle: non-null means the statement is closed.
   * Browse lists never contain closed statements (always null there); the
   * author list renders the "Closed" chip from it. */
  closed_at: string | null;
}

export interface PublicExampleSubtask {
  io_mode: IoMode;
  input_text: string | null;
  input_files: FileEntry[] | null;
  expected_output: string | null;
  expected_files: FileEntry[] | null;
  time_target_ms: number;
  time_limit_ms: number;
  memory_limit_mb: number;
  comparison: ComparisonType;
  tolerance: number | null;
}

export interface StatementDetail {
  slug: string;
  title: string;
  statement_md: string;
  language: Language;
  io_mode: IoMode;
  category: StatementCategory;
  curation_status: CurationStatus;
  status: StatementStatus;
  author_handle: string;
  created_at: string;
  updated_at: string;
  example: PublicExampleSubtask;
  /** Phase 18: closed statements are served to their OWNER only (everyone
   * else gets 404) — these fields carry the closed indication. */
  closed_at: string | null;
  closed_reason: string | null;
}

export interface SubtaskAuthor {
  position: number;
  weight: number;
  is_example: boolean;
  hidden: boolean;
  io_mode: IoMode | null;
  input_text: string | null;
  input_files: FileEntry[] | null;
  expected_output: string | null;
  expected_files: FileEntry[] | null;
  time_target_ms: number;
  time_limit_ms: number;
  memory_limit_mb: number;
  comparison: ComparisonType;
  tolerance: number | null;
  evaluator_source: string | null;
  evaluator_args: unknown;
}

export interface AuthorStatement {
  id: string;
  slug: string;
  title: string;
  statement_md: string;
  language: Language;
  io_mode: IoMode;
  category: StatementCategory;
  curation_status: CurationStatus;
  status: StatementStatus;
  author_id: string;
  author_handle: string;
  reference_solutions: ReferenceSolution[];
  created_at: string;
  updated_at: string;
  subtasks: SubtaskAuthor[];
  /** Phase 18 close lifecycle: non-null means the statement is closed. */
  closed_at: string | null;
  closed_reason: string | null;
}

export interface Page<T> {
  items: T[];
  page: number;
  per_page: number;
  total: number;
}

export interface AuthUser {
  id: string;
  email: string;
  handle: string;
  role: UserRole;
  created_at: string;
}

export interface AuthResponse {
  token: string;
  user: AuthUser;
}

export interface ApiErrorBody {
  error: {
    code: string;
    message: string;
  };
}

// ---------------------------------------------------------------- submissions

export type SubmissionStatus = 'queued' | 'compiling' | 'running' | 'scored' | 'failed';

export type SubtaskVerdict =
  | 'correct'
  | 'wrong_answer'
  | 'time_limit_exceeded'
  | 'memory_limit_exceeded'
  | 'runtime_error'
  | 'crash'
  | 'compile_error';

/** One graded (hidden) subtask's result — user-safe. */
export interface SubtaskResultSummary {
  position: number;
  verdict: SubtaskVerdict;
  time_ms: number | null;
  memory_kb: number | null;
  output_score: number;
  time_factor: number;
  memory_ok: boolean;
  score: number;
  diff_summary: string | null;
}

/** Statement metadata embedded in submission responses (never hidden subtask data). */
export interface SubmissionStatementRef {
  slug: string;
  title: string;
  category: StatementCategory;
  curation_status: CurationStatus;
  status: StatementStatus;
  language: Language;
  io_mode: IoMode;
  author_handle: string;
  /** Phase 18: the owner keeps results access while a statement is closed —
   * these fields drive the results-page closed banner. */
  closed_at: string | null;
  closed_reason: string | null;
}

/** The results page's data source. */
export interface SubmissionDetail {
  id: string;
  status: SubmissionStatus;
  failure_reason: string | null;
  language: Language;
  created_at: string;
  updated_at: string;
  duration_ms: number | null;
  aggregate_pct: number | null;
  statement: SubmissionStatementRef;
  example: PublicExampleSubtask;
  results: SubtaskResultSummary[];
}

/** Submission list row — history. Never hidden data. */
export interface SubmissionSummary {
  id: string;
  statement_slug: string;
  statement_title: string;
  category: StatementCategory;
  language: Language;
  status: SubmissionStatus;
  aggregate_pct: number | null;
  created_at: string;
  updated_at: string;
}

/** Minimal acknowledgement from POST /statements/{slug}/submissions. */
export interface SubmissionCreated {
  id: string;
  statement_slug: string;
  status: SubmissionStatus;
  created_at: string;
}

/** Explicit-prompt reference solution payload. Only ever requested on demand. */
export interface ReferenceSolutionResponse {
  reference_solutions: ReferenceSolution[];
}

// ---------------------------------------------------------------- curation

export type CurationDecision = 'pending' | 'approved' | 'rejected';

/** A curation request as returned by the API. Never shown to public users. */
export interface CurationRequest {
  id: string;
  statement_id: string;
  statement_slug: string;
  statement_title: string;
  submitter_id: string;
  submitter_handle: string;
  reviewer_id: string | null;
  reviewer_handle: string | null;
  decision: CurationDecision;
  note: string | null;
  decided_at: string | null;
  reference_solution_passed: boolean | null;
  created_at: string;
  updated_at: string;
}

/** The curator/author review view of a single request: the pending
 * statement (text, scorer, example, hidden subtasks) + the request. */
export interface CurationRequestDetail {
  request: CurationRequest;
  statement: AuthorStatement;
}

// ---------------------------------------------------------------- admin (Phase 7)

export interface AuditActor {
  id: string;
  handle: string;
}

export interface RateLimitView {
  key: string;
  value: number;
  updated_by: AuditActor | null;
  updated_at: string;
}

// ---------------------------------------------------------------- admin statement tooling (Phase 18)

/** One statement row for the admin/moderator "Statements" tooling. Carries
 * the raw lifecycle `status` PLUS the close fields — closed is represented
 * by `closed_at !== null` (a closed statement keeps its status value; it was
 * published when it was closed). */
export interface AdminStatementSummary {
  id: string;
  slug: string;
  title: string;
  status: StatementStatus;
  category: StatementCategory;
  curation_status: CurationStatus;
  author_handle: string;
  closed_at: string | null;
  closed_reason: string | null;
  closed_by_handle: string | null;
  submission_count: number;
  created_at: string;
}

// ---------------------------------------------------------------- audit (Phase 10)

/** One privileged-mutation audit event. `detail` is action-specific (e.g.
 * role changes carry `{from, to}`; rate-limit edits carry
 * `{key, old_value, new_value}`). Secrets are never recorded. */
export interface AuditEvent {
  id: string;
  actor_id: string | null;
  actor_handle: string | null;
  action: string;
  target_type: string | null;
  target_id: string | null;
  detail: Record<string, unknown>;
  created_at: string;
}

/** Response of POST /admin/users/{id}/reset-password. The temp password is
 * shown exactly once — never stored in plaintext, never in the audit log. */
export interface AdminPasswordResetResponse {
  user: AuthUser;
  temp_password: string;
}

export interface SubmissionStats {
  total: number;
  queued: number;
  compiling: number;
  running: number;
  scored: number;
  failed: number;
  last_hour: number;
  last_24h: number;
  last_7d: number;
}

export interface JudgeRunStats {
  total: number;
  last_24h: number;
  avg_duration_ms: number | null;
}

export interface AdminStats {
  users: number;
  submissions: SubmissionStats;
  judge_runs: JudgeRunStats;
  /** Jobs waiting in the judging queue right now; null when unreachable/unconfigured. */
  queue_depth: number | null;
  /** Jobs claimed by workers (the processing list); null when unreachable/unconfigured. */
  processing_depth: number | null;
}
