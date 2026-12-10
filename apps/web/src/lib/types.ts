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

// ---------------------------------------------------------------- tags (Phase 28)

/** A tag as it rides a statement DTO (public metadata — migration 0015).
 *  `name` is the canonical (stored) name; `slug` is the auto-generated
 *  `/tags/{slug}` route key. Tags are NEW metadata ALONGSIDE the category
 *  (Phase 3) — keep in sync with apps/api/src/models.rs `TagRef`. */
export interface TagRef {
  name: string;
  slug: string;
}

/** A tag as returned by the tag endpoints (`GET /api/tags`,
 *  `GET /api/tags/{slug}`). `statement_count` counts the statements the
 *  tag is linked to UNDER THE BROWSE VISIBILITY RULE (published + open).
 *  Keep in sync with apps/api/src/models.rs `Tag`. */
export interface Tag {
  name: string;
  slug: string;
  statement_count: number;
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
  /** Phase 23: the author's test-generator program (Python — run in the
   *  sandbox per seed; reads a seed from argv[1], prints one subtask's
   *  stdin input to stdout). Author-only. */
  generator_source?: string | null;
  /** Phase 23: optional generator arguments — an arbitrary JSON document
   *  handed to the generator as a JSON file at argv[2]. */
  generator_args?: unknown | null;
  /** Phase 28: tag NAMES the statement carries (assign-or-create — the
   *  API matches existing tags case-insensitively and creates the missing
   *  ones; ≤10 distinct, each ≤50 chars). The PUT is a FULL REPLACEMENT
   *  (omitted/null clears — the generator_source stance). */
  tags?: string[] | null;
  /** Phase 28: the author-set difficulty rating (1..=5; null/omitted =
   *  unset). The PUT is a full replacement (omitted/null clears). */
  difficulty?: number | null;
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
  /** Phase 28: the statement's tags (public metadata — name + slug,
   * ordered by name). Rides EVERY summary surface (browse, favourites,
   * collection items, author list — the shared SUMMARY_COLUMNS rule). */
  tags: TagRef[];
  /** Phase 28: the author-set difficulty (1..=5; null = unset). */
  difficulty: number | null;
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
  /** The statement's UUID — Phase 26: the public detail carries it so the
   * owner's collection flows can drive the UUID-keyed items endpoints (the
   * slug remains the public identifier; the UUID grants no access beyond
   * it). Keep in sync with apps/api/src/models.rs `StatementDetail`. */
  id: string;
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
  /** Phase 26: whether the CALLER has favourited this statement. The detail
   * endpoint authenticates best-effort, so an anonymous visitor gets
   * `false` — the heart needs no second request (the documented fold-in;
   * keep in sync with apps/api/src/models.rs `StatementDetail`). */
  is_favourited: boolean;
  /** Phase 28: the statement's tags — the FULL set (the card truncation is
   * a UI decision; the DTO carries everything). */
  tags: TagRef[];
  /** Phase 28: the author-set difficulty (1..=5; null = unset). */
  difficulty: number | null;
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
  /** Phase 23: the author's test-generator program + optional JSON args
   *  (author-only — the generator is problem-setting tooling, like the
   *  reference solutions). */
  generator_source: string | null;
  generator_args: unknown | null;
  created_at: string;
  updated_at: string;
  subtasks: SubtaskAuthor[];
  /** Phase 18 close lifecycle: non-null means the statement is closed. */
  closed_at: string | null;
  closed_reason: string | null;
  /** Phase 28: the statement's tags (the author view + the curation review
   * payload carry them; the curator's approve override adjusts this set). */
  tags: TagRef[];
  /** Phase 28: the author-set difficulty (1..=5; null = unset). */
  difficulty: number | null;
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
  /** Phase 29: the caller's OWN leaderboard privacy setting (migration
   *  0016) — `true` hides them from the PUBLIC leaderboards (self/admin
   *  views excepted). Keep in sync with apps/api/src/models.rs `User`. */
  leaderboard_opt_out: boolean;
}

export interface AuthResponse {
  token: string;
  user: AuthUser;
}

/** Phase 22: PATCH /api/me body — change the handle and/or the password.
 * The password change bumps `auth_version` (Phase 10): every outstanding
 * session — including the caller's — is invalidated; the account page logs
 * out and redirects to /login with a notice. `current_password` is required
 * whenever `new_password` is set (a missing/incorrect current password is a
 * 400 — the session itself stays healthy). */
export interface UpdateMeRequest {
  handle?: string;
  current_password?: string;
  new_password?: string;
  /** Phase 29: the leaderboard privacy switch — `true` hides the user from
   *  the PUBLIC leaderboards (self/admin views excepted). Absent = no
   *  change. Keep in sync with apps/api/src/models.rs
   *  `UpdateUserRequest`. */
  leaderboard_opt_out?: boolean;
}

export interface ApiErrorBody {
  error: {
    code: string;
    message: string;
  };
  /** Phase 20: present on `lint_failed` (400) responses — the structured
   *  quality-lint findings that blocked the action. Absent otherwise. */
  findings?: LintFinding[];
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
  /** Phase 23: true when the subtask was graded by a custom evaluator —
   *  the results page renders the evaluator's partial credit
   *  (`output_score` 0..1) as an explicit "output credit" display. */
  custom_evaluator: boolean;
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

/** Phase 22: the owner-only view of a submission's stored source code
 * (GET /submissions/{id}/source). A missing stored file answers a clear
 * 404 (storage loss) — the results page renders that as a notice, not an
 * error crash. */
export interface SubmissionSource {
  language: Language;
  content: string;
}

/** Explicit-prompt reference solution payload. Only ever requested on demand. */
export interface ReferenceSolutionResponse {
  reference_solutions: ReferenceSolution[];
}

// ---------------------------------------------------------------- curation

export type CurationDecision = 'pending' | 'approved' | 'rejected';

/** Body for approve/reject (keep in sync with apps/api/src/models.rs
 *  `CurationDecisionRequest`). Phase 28: `tags` is the curator's tag
 *  override — APPROVE-ONLY semantics: an array REPLACES the author's tag
 *  set on approval (an empty array clears it); omitted/null keeps the
 *  author's tags. The reject path ignores the field. */
export interface CurationDecisionRequest {
  note?: string | null;
  checklist?: EditorialChecklist | null;
  tags?: string[] | null;
}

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
  /** Phase 19: the statement revision pinned at submit time (the version the
   * reviewer saw). NULL for legacy requests created before Phase 19 — the
   * indicator below stays off for them. */
  revision_no: number | null;
  /** Phase 19: the statement's CURRENT revision number (always present). */
  current_revision_no: number;
  /** Phase 19 "changed since last review" indicator: true when the statement
   * has revisions newer than the pinned one (post-decision edits — pending
   * edits are locked by the Phase 17 pending lock). */
  has_newer_revisions: boolean;
  /** Phase 24: the editorial checklist recorded on the request — the
    * curator's five-item review state (live-saved + saved with the decision).
    * null until a curator records one. On a rejection the FAILED items (+
    * their notes) are the structured feedback the author sees. */
  checklist: EditorialChecklist | null;
  /** Phase 24: the number of (non-deleted) comments on the request — the
    * in-app comment badge's count. */
  comment_count: number;
}

// ---------------------------------------------------------------- curation v2 (Phase 24)

/** One editorial checklist item. `passed` is TRI-STATE: null = not reviewed
 *  (deliberately distinct from false = failed — the reject gate counts
 *  FAILED items; an untouched item must never read as a failure). `note` is
 *  optional curator commentary (capped at 2000 chars server-side); on a
 *  rejection the failed items' notes are part of the structured author
 *  feedback. */
export interface ChecklistItem {
  passed: boolean | null;
  note: string | null;
}

/** The editorial checklist stored on a curation request — five fixed items
 *  (the spec's closed vocabulary). Keep in sync with
 *  apps/api/src/models.rs `EditorialChecklist`. */
export interface EditorialChecklist {
  clarity: ChecklistItem;
  example_quality: ChecklistItem;
  scorer_correctness: ChecklistItem;
  test_coverage: ChecklistItem;
  difficulty_fit: ChecklistItem;
}

/** The five checklist item keys in their fixed display order. */
export const CHECKLIST_ITEMS: { key: keyof EditorialChecklist; label: string }[] = [
  { key: 'clarity', label: 'Clarity' },
  { key: 'example_quality', label: 'Example quality' },
  { key: 'scorer_correctness', label: 'Scorer correctness' },
  { key: 'test_coverage', label: 'Test coverage' },
  { key: 'difficulty_fit', label: 'Difficulty fit' }
];

/** One curation comment (Phase 24). `body` is markdown TEXT stored verbatim
 *  — rendered by the Phase 13 sanitized Markdown component (the XSS
 *  boundary). null when soft-deleted (the API retracts the content with the
 *  deletion; the UI renders a "[deleted]" placeholder). Flat list per
 *  request (Phase 24 decision — the `parent_id` threading column is
 *  reserved, not exposed). */
export interface CurationComment {
  id: string;
  request_id: string;
  author_id: string;
  author_handle: string;
  body: string | null;
  created_at: string;
  deleted_at: string | null;
  deleted_by_handle: string | null;
}

/** The comment-list payload: the flat thread (chronological) + the caller's
 *  "new" state for the badge — comments created after the caller's last
 *  thread view, excluding the caller's own and soft-deleted ones. */
export interface CurationCommentList {
  comments: CurationComment[];
  new_comment_count: number;
}

/** The curator/author review view of a single request: the pending
 * statement (text, scorer, example, hidden subtasks) + the request. */
export interface CurationRequestDetail {
  request: CurationRequest;
  statement: AuthorStatement;
}

// ---------------------------------------------------------------- revisions (Phase 19)

export type DiffLineKind = 'added' | 'removed' | 'unchanged';

/** One line of the structured markdown diff. The diff is structured, not
 * rendered HTML — the frontend paints the lines. `text` carries no trailing
 * newline. */
export interface DiffLine {
  kind: DiffLineKind;
  text: string;
}

/** Field-level old → new change (statement-level fields and subtask fields
 * share this shape). `old`/`new` are JSON values — null means SQL NULL. */
export interface FieldChange {
  field: string;
  old: unknown;
  new: unknown;
}

export type SubtaskChangeKind = 'added' | 'removed' | 'modified';

/** One subtask's change between two revisions. Subtasks are matched by
 * POSITION (Phase 17 restarts positions at 0 on every edit, so position is
 * the stable index). `fields` is empty for added/removed subtasks. */
export interface SubtaskChange {
  position: number;
  kind: SubtaskChangeKind;
  fields: FieldChange[];
}

export type ReferenceSolutionChangeKind = 'added' | 'removed' | 'changed';

/** A reference-solution change — solutions are paired content-aware
 * (Phase 20): identical language+source pair first (verbatim = same
 * solution, so reordering/editing others can't mis-pair duplicates), the
 * remainder by language (first occurrence per language); they carry no
 * stable id. */
export interface ReferenceSolutionChange {
  kind: ReferenceSolutionChangeKind;
  language: Language;
  old_source: string | null;
  new_source: string | null;
}

/** The server-computed change summary between two revision snapshots. */
export interface RevisionChangeSummary {
  /** Human headline, e.g. "1 statement field changed, 1 subtask added". */
  headline: string;
  title_changed: boolean;
  statement_md_changed: boolean;
  language_changed: boolean;
  io_mode_changed: boolean;
  /** Old → new for the small statement-level fields (title, language,
   * io_mode). statement_md is absent — md_diff carries it. */
  statement_field_changes: FieldChange[];
  md_diff: DiffLine[];
  subtask_changes: SubtaskChange[];
  subtasks_added: number;
  subtasks_removed: number;
  subtasks_modified: number;
  subtask_field_changes: number;
  reference_solution_changes: ReferenceSolutionChange[];
}

/** One subtask inside a revision snapshot — the full content the review
 * needs (hidden-subtask data included; served author/curator-gated only). */
export interface RevisionSubtask {
  position: number;
  is_example: boolean;
  weight: number;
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

/** The full content snapshot of a revision. Lifecycle fields are
 * deliberately absent (Phase 18 handoff: revisions record content only). */
export interface RevisionSnapshot {
  title: string;
  statement_md: string;
  language: Language;
  io_mode: IoMode;
  reference_solutions: ReferenceSolution[];
  subtasks: RevisionSubtask[];
}

/** One row of the revision list (newest first). */
export interface RevisionListItem {
  revision_no: number;
  author_id: string;
  author_handle: string;
  created_at: string;
  /** Server-computed headline; null for revision 1 (the creation baseline
   * has no predecessor to diff against). */
  change_headline: string | null;
}

/** One revision with its snapshot + the change summary vs the previous
 * revision (or vs `?from=` when provided). Author/curator-gated only. */
export interface RevisionDetail {
  revision_no: number;
  author_id: string;
  author_handle: string;
  created_at: string;
  previous_revision_no: number | null;
  snapshot: RevisionSnapshot;
  change_summary: RevisionChangeSummary | null;
  compared_against: number | null;
}

// ---------------------------------------------------------------- statement validation (Phase 20)

/** Validation run status. `running` = queued/processing (passed is null);
 *  `passed`/`failed` = the check ran; `error` = the check could not
 *  complete (terminal, negative — `detail.reason` carries why). */
export type ValidationStatus = 'running' | 'passed' | 'failed' | 'error';

/** One (reference solution × subtask) execution — the reference timing for
 *  one subtask by one solution. `exceeds_time_target` is the warning signal
 *  (the reference ran slower than the subtask's time target) — recorded
 *  even when the verdict is `correct` and the validation passed. */
export interface ValidationSolutionRun {
  solution_index: number;
  language: Language;
  verdict: SubtaskVerdict;
  /** Measured in-container program time — null when the run never
   *  executed (e.g. a compile failure). */
  time_ms: number | null;
  memory_kb: number | null;
  exceeds_time_target: boolean;
}

/** One subtask's validation record — position + the per-solution runs.
 *  `time_target_ms` is the subtask's target AT VALIDATION TIME (the
 *  comparison basis for `exceeds_time_target`). */
export interface ValidationSubtaskResult {
  position: number;
  is_example: boolean;
  time_target_ms: number;
  results: ValidationSolutionRun[];
}

/** One failure — which subtask, which solution, why. */
export interface ValidationFailure {
  solution_index: number;
  language: Language;
  position: number;
  is_example: boolean;
  verdict: SubtaskVerdict;
  reason: string | null;
}

/** The structured detail payload: `failures` (empty when passed) + the
 *  `reason` for status='error' (what failed — exhausted attempts, lost
 *  job, worker restart). */
export interface ValidationDetail {
  failures: ValidationFailure[];
  reason: string | null;
}

/** One validation run — the latest-validation polling endpoint's payload.
 *  Owner-gated; `detail`/`per_subtask` are null while running. */
export interface StatementValidation {
  id: string;
  statement_id: string;
  status: ValidationStatus;
  /** null while running; false on error (terminal, negative). */
  passed: boolean | null;
  detail: ValidationDetail | null;
  per_subtask: ValidationSubtaskResult[] | null;
  requested_by: string;
  created_at: string;
  completed_at: string | null;
}

// ---------------------------------------------------------------- test generators (Phase 23)

/** Generator run kind: 'generate' = candidate subtasks for the authoring
 *  form; 'stress' = the selected reference solution judged against the
 *  generated cases. */
export type GenerationKind = 'generate' | 'stress';

/** Generator run status. `completed` = the job ran with at least one usable
 *  case (a stress run's pass rate is the report); `failed` = every seed
 *  failed; `error` = the job could not complete. */
export type GenerationStatus = 'running' | 'completed' | 'failed' | 'error';

/** One reference solution's run for one generated seed — did it produce an
 *  expected output cleanly, and how fast. */
export interface GenerationSolutionRun {
  solution_index: number;
  language: Language;
  ok: boolean;
  time_ms: number | null;
  memory_kb: number | null;
  reason: string | null;
}

/** One seed's generation outcome (per-case metadata: seed, generator exit
 *  status, the generated input, the agreed expected output, per-solution
 *  runs). Failed seeds carry the reason and no input/expected. */
export interface GenerationSeed {
  seed: number;
  status: 'ok' | 'failed';
  reason: string | null;
  generator_exit_code: number | null;
  input: string | null;
  expected_output: string | null;
  solutions: GenerationSolutionRun[];
}

/** One stress case — the selected solution judged against one generated
 *  case's expected output (exact comparison). Generation failures are
 *  reported as failed cases carrying the generation reason. */
export interface GenerationCase {
  seed: number;
  status: 'pass' | 'fail';
  reason: string | null;
  time_ms: number | null;
  memory_kb: number | null;
}

/** Stress-test summary — the headline numbers of the per-case report. */
export interface GenerationSummary {
  total: number;
  passed: number;
  failed: number;
}

/** The typed result payload of a generator run. */
export interface GenerationResult {
  candidate_count: number;
  seeds: GenerationSeed[];
  cases: GenerationCase[] | null;
  summary: GenerationSummary | null;
}

/** The typed detail payload — today only the error/summary reason. */
export interface GenerationDetail {
  reason: string | null;
}

/** One generator run — the POST responses + the latest-generation polling
 *  endpoint's payload. Owner-gated; `detail`/`result` are null while
 *  running. */
export interface StatementGeneration {
  id: string;
  statement_id: string;
  kind: GenerationKind;
  status: GenerationStatus;
  seed_count: number;
  stress_solution_index: number | null;
  detail: GenerationDetail | null;
  result: GenerationResult | null;
  requested_by: string;
  created_at: string;
  completed_at: string | null;
}

/** A candidate subtask returned from a completed generation into the
 *  authoring form — the author reviews/edits it as a normal subtask row
 *  (DRAFT; saved via the existing PUT). Client-side shape (derived from a
 *  GenerationSeed). */
export interface CandidateSubtask {
  seed: number;
  input: string;
  expected_output: string;
}

// ---------------------------------------------------------------- quality lint (Phase 20)

/** Lint finding severity. `error` blocks publish/curation-submit (400 with
 *  the findings); `warning` is advisory — surfaced, never blocking. */
export type LintSeverity = 'error' | 'warning';

/** One quality-lint finding. `code` is a stable identifier mirrored by the
 *  server lint engine (apps/api/src/lint.rs) and the client mirror
 *  (#lib/lint.ts) — the three agree on the code vocabulary. */
export interface LintFinding {
  severity: LintSeverity;
  code: string;
  message: string;
  /** Per-subtask findings carry the subtask position; statement-level
   *  findings are null. */
  subtask_position: number | null;
}

/** The lint report (GET /author/statements/{slug}/lint). */
export interface LintReport {
  findings: LintFinding[];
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

// ---------------------------------------------------------------- profiles & reputation (Phase 25)

/** One statement in a public profile's contribution history — PUBLIC fields
 *  only (the same visibility class as the browse cards). The profile lists
 *  PUBLISHED, OPEN statements only (the browse visibility rule) with the
 *  curation badge they would show in browse (`category`); drafts are private,
 *  closed statements stay off the public surface. `status` rides the contract
 *  for completeness (always 'published' under that filter). Keep in sync with
 *  apps/api/src/models.rs `UserProfileStatement`. */
export interface UserProfileStatement {
  slug: string;
  title: string;
  category: StatementCategory;
  curation_status: CurationStatus;
  status: StatementStatus;
  created_at: string;
}

/** The profile's submission activity — COUNTS ONLY (the spec's public-safe
 *  shape: no raw submission data). Keep in sync with
 *  apps/api/src/models.rs `UserProfileSubmissions`. */
export interface UserProfileSubmissions {
  total: number;
  scored: number;
}

/** The public profile — GET /api/users/{handle}/profile (no auth). Public
 *  surface ONLY: no email, no user id, no auth_version, nothing private (the
 *  API's leak-scan test pins the shape). Keep in sync with
 *  apps/api/src/models.rs `UserProfile`. */
export interface UserProfile {
  handle: string;
  role: UserRole;
  /** The account's creation date (the profile's "joined date"). */
  joined_at: string;
  reputation: number;
  /** Published + open statements authored, newest first. */
  statements: UserProfileStatement[];
  submissions: UserProfileSubmissions;
}

// ---------------------------------------------------------------- favourites & collections (Phase 26)

/** Collection visibility — keep in sync with apps/api/src/models.rs
 *  `CollectionVisibility` (migration 0013's `collection_visibility` enum). */
export type CollectionVisibility = 'public' | 'private';

/** One row of GET /api/me/favourites: the statement's PUBLIC DTO (the
 *  hidden-subtask rule — the browse card shape, nothing more) + the
 *  favourite state. `is_favourited` is always true here (every row IS a
 *  favourite); it rides the contract so a heart binds uniformly. Keep in
 *  sync with apps/api/src/models.rs `FavouriteStatement`. */
export interface FavouriteStatement extends StatementSummary {
  is_favourited: boolean;
  favourited_at: string;
}

/** The response of the favourite toggle (POST
 *  /api/statements/{slug}/favourite) — the NEW state. Keep in sync with
 *  apps/api/src/models.rs `FavouriteToggleResponse`. */
export interface FavouriteToggleResponse {
  is_favourited: boolean;
}

/** A collection in list/detail form — PUBLIC fields only. `is_owner` tells
 *  the caller whether THEY own it (drives the owner controls; false for
 *  anonymous visitors). `item_count` counts only the items whose statements
 *  are currently visible (published + open). Keep in sync with
 *  apps/api/src/models.rs `CollectionSummary`. */
export interface CollectionSummary {
  id: string;
  slug: string;
  title: string;
  description: string;
  visibility: CollectionVisibility;
  /** The spec's "admin/creator official collections" — settable only by
   *  curator/admin; official collections are public by definition. */
  is_official: boolean;
  owner_handle: string;
  item_count: number;
  is_owner: boolean;
  created_at: string;
  updated_at: string;
}

/** One item of a collection — the statement's PUBLIC DTO at its position
 *  (the hidden-subtask rule: collections reference statements, they never
 *  extend them). Keep in sync with
 *  apps/api/src/models.rs `CollectionItem`. */
export interface CollectionItem {
  /** The statement's UUID — the items endpoints are statement_id-keyed
   * (the spec's shape); the owner's UI drives them from this. */
  statement_id: string;
  position: number;
  statement: StatementSummary;
}

/** GET /api/collections/{slug} — the collection + its ordered items.
 *  Private collections 404 for non-owners (the documented 404-vs-403
 *  choice). Items whose statements left the public surface (unpublished /
 *  closed) are filtered out. Keep in sync with
 *  apps/api/src/models.rs `CollectionDetail`. */
export interface CollectionDetail extends CollectionSummary {
  items: CollectionItem[];
}

/** POST /api/collections body. Keep in sync with
 *  apps/api/src/models.rs `CreateCollectionRequest`. */
export interface CreateCollectionRequest {
  title: string;
  slug?: string;
  description?: string;
  visibility?: CollectionVisibility;
  /** Honoured for curator/admin callers only (the API 400s a non-staff
   *  caller setting it). */
  is_official?: boolean;
}

/** PATCH /api/collections/{slug} body — owner-only title/description/
 *  visibility; staff-only is_official. Keep in sync with
 *  apps/api/src/models.rs `UpdateCollectionRequest`. */
export interface UpdateCollectionRequest {
  title?: string;
  description?: string;
  visibility?: CollectionVisibility;
  is_official?: boolean;
}

/** POST /api/collections/{slug}/items body — `position` absent appends.
 *  Keep in sync with apps/api/src/models.rs `AddCollectionItemRequest`. */
export interface AddCollectionItemRequest {
  statement_id: string;
  position?: number;
}

/** PUT /api/collections/{slug}/items/order body — the FULL ordered list of
 *  the collection's currently-visible statement ids. Keep in sync with
 *  apps/api/src/models.rs `ReorderCollectionItemsRequest`. */
export interface ReorderCollectionItemsRequest {
  statement_ids: string[];
}

// ---------------------------------------------------------------- Phase 27: discussions

/** A discussion comment (per-statement thread). `body` is null when the
 *  comment was soft-deleted (the API retracts the content — the UI renders a
 *  "[deleted]" placeholder). `parent_id` is set for a REPLY (two-level
 *  threading: a reply's parent is always a top-level comment). Keep in sync
 *  with apps/api/src/models.rs `DiscussionComment`. */
export interface DiscussionComment {
  id: string;
  statement_id: string;
  parent_id: string | null;
  author_id: string;
  author_handle: string;
  body: string | null;
  created_at: string;
  deleted_at: string | null;
  deleted_by_handle: string | null;
}

/** One top-level comment WITH its replies — the two-level thread unit the
 *  list endpoint paginates over. Keep in sync with apps/api/src/models.rs
 *  `DiscussionThreadItem`. */
export interface DiscussionThreadItem {
  comment: DiscussionComment;
  replies: DiscussionComment[];
}

/** POST /api/statements/{slug}/comments body — `parent_id` absent = a
 *  top-level comment; present = a reply to that top-level comment. Keep in
 *  sync with apps/api/src/models.rs `DiscussionCommentRequest`. */
export interface DiscussionCommentRequest {
  body: string;
  parent_id?: string | null;
}

/** The comment-report queue status (the `comment_report_status` enum). Keep
 *  in sync with apps/api/src/models.rs `CommentReportStatus`. */
export type CommentReportStatus = 'pending' | 'resolved' | 'dismissed';

/** A comment report as returned by the moderator/admin queue — carries the
 *  reported comment's author + body (null when the comment was soft-deleted)
 *  and the statement it lives on. Keep in sync with apps/api/src/models.rs
 *  `CommentReport`. */
export interface CommentReport {
  id: string;
  comment_id: string;
  comment_author_id: string;
  comment_author_handle: string;
  comment_body: string | null;
  comment_created_at: string;
  statement_id: string;
  statement_slug: string;
  statement_title: string;
  reporter_id: string;
  reporter_handle: string;
  reason: string;
  status: CommentReportStatus;
  resolved_by: string | null;
  resolved_by_handle: string | null;
  resolved_at: string | null;
  created_at: string;
}

/** POST /api/statements/{slug}/comments/{id}/report body. Keep in sync with
 *  apps/api/src/models.rs `CommentReportRequest`. */
export interface CommentReportRequest {
  reason: string;
}

/** POST /api/admin/comment-reports/{id}/resolve body — `resolve` upholds the
 *  report (soft-deletes the comment); `dismiss` rejects it (the comment
 *  stays). Keep in sync with apps/api/src/models.rs
 *  `CommentReportActionRequest`. */
export interface CommentReportActionRequest {
  action: 'resolve' | 'dismiss';
}

// ---------------------------------------------------------------- leaderboards (Phase 29)

/** One row of the per-statement leaderboard. Keep in sync with
 *  apps/api/src/models.rs `LeaderboardEntry`. Public surface only — no
 *  user id, no email. */
export interface LeaderboardEntry {
  /** 1-based position (best_score DESC, best_achieved_at ASC, handle ASC). */
  rank: number;
  handle: string;
  role: UserRole;
  /** The highest aggregate ever scored on the statement (0–100). */
  best_score: number;
  /** The most recent aggregate scored on the statement (0–100). */
  latest_score: number;
  /** When the BEST was achieved (the earliest-achieved tie-break key). */
  best_achieved_at: string;
  /** True when this row IS the caller (the "your rank" highlight). */
  is_you: boolean;
}

/** The caller's standing on a board — the "your rank" row. Keep in sync
 *  with apps/api/src/models.rs `LeaderboardYou`. Present for authenticated
 *  callers with a score (even opted out / off the top N); `null` for
 *  anonymous callers and callers without a score. */
export interface LeaderboardYou {
  /** The caller's rank on the FULL scored population (opt-out never
   *  changes ranks — it only hides rows). */
  rank: number;
  best_score: number;
  latest_score: number;
  best_achieved_at: string;
  /** True when the caller has opted out of the public boards. */
  opted_out: boolean;
}

/** GET /api/statements/{slug}/leaderboard — the per-statement board.
 *  Keep in sync with apps/api/src/models.rs
 *  `StatementLeaderboardResponse`. */
export interface StatementLeaderboardResponse {
  /** The public top N (opted-out users excluded; admins see everyone). */
  entries: LeaderboardEntry[];
  /** The caller's standing — `null` when anonymous or unscored. */
  you: LeaderboardYou | null;
  /** Users with a score on the statement (the rank population). */
  participants: number;
}

/** One row of the global leaderboard. Keep in sync with
 *  apps/api/src/models.rs `GlobalLeaderboardEntry`. */
export interface GlobalLeaderboardEntry {
  /** 1-based position (total DESC, earliest best_achieved_at ASC, handle ASC). */
  rank: number;
  handle: string;
  role: UserRole;
  /** The SUM of per-statement bests across published+open statements the
   *  user has a score on (the documented global formula). */
  total: number;
  /** How many statements the sum spans. */
  statements_scored: number;
  /** True when this row IS the caller (the "your rank" highlight). */
  is_you: boolean;
}

/** The caller's standing on the global board. Keep in sync with
 *  apps/api/src/models.rs `GlobalLeaderboardYou`. */
export interface GlobalLeaderboardYou {
  rank: number;
  total: number;
  statements_scored: number;
  /** True when the caller has opted out of the public boards. */
  opted_out: boolean;
}

/** GET /api/leaderboards — the global board. Keep in sync with
 *  apps/api/src/models.rs `GlobalLeaderboardResponse`. */
export interface GlobalLeaderboardResponse {
  entries: GlobalLeaderboardEntry[];
  you: GlobalLeaderboardYou | null;
  /** Users with at least one counted best (the rank population). */
  participants: number;
}

// ------------------------------------------------- Phase 30: practice sessions

/** Practice session status. Keep in sync with apps/api/src/models.rs
 *  `PracticeSessionStatus` (migration 0017). The lifecycle: `active` →
 *  `summary` (ended — the summary is computed + stored) or `active` →
 *  `abandoned`; both terminal states are immutable. */
export type PracticeSessionStatus = 'active' | 'summary' | 'abandoned';

/** Request body of POST /api/practice/sessions. `time_budget_minutes` is
 *  MINUTES bounded 5..=480; `statement_slugs` carries 1..=20 published +
 *  open statements (the pick order IS the problem order). Keep in sync with
 *  apps/api/src/models.rs `CreatePracticeSessionRequest`. */
export interface CreatePracticeSessionRequest {
  time_budget_minutes: number;
  statement_slugs: string[];
}

/** One problem of a session — the statement's PUBLIC summary + the fixed
 *  position (0..n-1, the pick order). Keep in sync with
 *  apps/api/src/models.rs `PracticeSessionItem`. */
export interface PracticeSessionItem {
  statement_id: string;
  position: number;
  statement: StatementSummary;
}

/** One problem row of a STORED session summary (computed on `end`).
 *  `best_score` is the highest aggregate pct among the session-tagged
 *  submissions for the problem (each submission's LATEST judge run — never
 *  a read of `scores`); `null` when the problem was never scored during the
 *  session. Keep in sync with apps/api/src/models.rs
 *  `PracticeSessionSummaryProblem`. */
export interface PracticeSessionSummaryProblem {
  statement_id: string;
  /** Snapped at `end` (the record keeps the title/slug even if the
   *  statement is renamed or deleted later). */
  statement_slug: string;
  statement_title: string;
  position: number;
  /** Every session-tagged submission for the problem (scored or not). */
  attempts: number;
  best_score: number | null;
  best_submission_id: string | null;
}

/** The STORED session summary (computed on `end` — the store-on-end
 *  snapshot). `total_score` = the sum of the per-problem bests (a problem
 *  without a best contributes 0); `average_score` = total over ALL session
 *  problems. Keep in sync with apps/api/src/models.rs
 *  `PracticeSessionSummary`. */
export interface PracticeSessionSummary {
  elapsed_seconds: number;
  problems: PracticeSessionSummaryProblem[];
  total_score: number;
  average_score: number;
  problems_scored: number;
  attempts: number;
}

/** GET /api/practice/sessions/current + /{id} — the session with its items
 *  + the stored summary (when summarized). `elapsed_seconds` is live for an
 *  active session, frozen (ended_at − started_at) for a terminal one. Keep
 *  in sync with apps/api/src/models.rs `PracticeSessionDetail`. */
export interface PracticeSessionDetail {
  id: string;
  status: PracticeSessionStatus;
  time_budget_minutes: number;
  started_at: string;
  ended_at: string | null;
  elapsed_seconds: number;
  items: PracticeSessionItem[];
  /** The stored snapshot — present only once the session is summarized. */
  summary: PracticeSessionSummary | null;
}

/** One row of GET /api/practice/sessions — the caller's session history
 *  (newest first, paginated). Keep in sync with
 *  apps/api/src/models.rs `PracticeSessionHistoryItem`. */
export interface PracticeSessionHistoryItem {
  id: string;
  status: PracticeSessionStatus;
  time_budget_minutes: number;
  started_at: string;
  ended_at: string | null;
  /** The session's problem count (fixed at start). */
  item_count: number;
  summary: PracticeSessionSummary | null;
}

// ------------------------------------------------------- Phase 31: contests

/** Contest status. Keep in sync with apps/api/src/models.rs
 *  `ContestStatus` (migration 0018). The lifecycle: `draft` → `published`
 *  → `finished`/`cancelled`; `finished` and `cancelled` are TERMINAL. The
 *  Phase 32 auto-finish is LAZY COMPUTE: a published contest past `ends_at`
 *  stays `published` (the standings report `final` on read — no worker job,
 *  no status flip); the manual finish remains available. */
export type ContestStatus = 'draft' | 'published' | 'finished' | 'cancelled';

/** Contest visibility. Keep in sync with apps/api/src/models.rs
 *  `ContestVisibility` (migration 0018). Public contests list for everyone;
 *  private ones only for their creator and admins (the detail 404s for
 *  everyone else — existence hidden). */
export type ContestVisibility = 'public' | 'private';

/** The contest's WINDOW STATE — computed server-side (now vs the window)
 *  and carried by the detail DTO. Independent of `status`: a draft's window
 *  may be "open" time-wise (participation is still blocked — the tagging
 *  validation requires `published` AND inside the window). Keep in sync with
 *  apps/api/src/models.rs `ContestWindowState`. */
export type ContestWindowState = 'not_started' | 'open' | 'ended';

/** One row of GET /api/contests — the visibility-filtered listing (the
 *  public card: status/window/problem-count — never hidden data; no
 *  description_md on the listing). `problem_count` counts only the VISIBLE
 *  problems (published + open — the collections' count rule). `is_manager`
 *  is true for the creator and admins. Keep in sync with
 *  apps/api/src/models.rs `ContestSummary`. */
export interface ContestSummary {
  id: string;
  slug: string;
  title: string;
  status: ContestStatus;
  visibility: ContestVisibility;
  starts_at: string;
  ends_at: string;
  problem_count: number;
  creator_handle: string;
  is_manager: boolean;
  created_at: string;
  updated_at: string;
}

/** One problem of a contest — the statement's PUBLIC summary (the
 *  hidden-subtask rule: contest problems never extend statements) + the
 *  position (the problem order). Keep in sync with
 *  apps/api/src/models.rs `ContestProblem`. */
export interface ContestProblem {
  statement_id: string;
  position: number;
  statement: StatementSummary;
}

/** The caller's participation state in a contest (rides the detail DTO for
 *  authenticated callers; `null` for anonymous). Lean this phase: the
 *  tagged-submission COUNT (standings are Phase 32). Keep in sync with
 *  apps/api/src/models.rs `ContestYourParticipation`. */
export interface ContestYourParticipation {
  submission_count: number;
}

/** GET /api/contests/{slug} — the contest detail: the summary fields + the
 *  description + the ORDERED problem list + the server-computed
 *  `window_state` + the caller's participation state (when authed). Keep in
 *  sync with apps/api/src/models.rs `ContestDetail` (the summary fields are
 *  flattened into the top level). */
export interface ContestDetail extends ContestSummary {
  description_md: string;
  problems: ContestProblem[];
  window_state: ContestWindowState;
  /** The caller's participation — `null` for anonymous callers. */
  you: ContestYourParticipation | null;
}

/** POST /api/contests body. `slug` is user-chosen or auto-generated from
 *  the title; `visibility` defaults to public; the contest is DRAFT by
 *  default (status is not settable — the lifecycle endpoints own it). The
 *  window MAY be in the past at creation (documented — the lifecycle gates
 *  participation). Keep in sync with
 *  apps/api/src/models.rs `CreateContestRequest`. */
export interface CreateContestRequest {
  slug?: string;
  title: string;
  description_md?: string;
  starts_at: string;
  ends_at: string;
  visibility?: ContestVisibility;
}

/** PATCH /api/contests/{slug} body — the editable card/schedule fields.
 *  Edit rules: draft → all editable; published → the WINDOW is locked (the
 *  contest is live) but title/description/visibility stay editable;
 *  finished/cancelled → immutable (409). The slug is never editable. Keep
 *  in sync with apps/api/src/models.rs `UpdateContestRequest`. */
export interface UpdateContestRequest {
  title?: string;
  description_md?: string;
  starts_at?: string;
  ends_at?: string;
  visibility?: ContestVisibility;
}

/** POST /api/contests/{slug}/problems body — add a problem. `position` is
 *  optional (absent appends at max + 1). The statement must be published +
 *  open (404 otherwise). Draft-only (a published contest's problem set is
 *  locked — 409). Keep in sync with
 *  apps/api/src/models.rs `AddContestProblemRequest`. */
export interface AddContestProblemRequest {
  statement_id: string;
  position?: number;
}

/** One row of GET /api/statements/{slug}/contests — a contest that is LIVE
 *  (published + inside its window) AND includes the statement, with the
 *  visibility filter applied. Powers the statement page's "submit to this
 *  contest" offer + the submit page's tagging checkbox. The `id` is the tag
 *  the submit endpoint validates. Keep in sync with
 *  apps/api/src/models.rs `StatementContestRef`. */
export interface StatementContestRef {
  id: string;
  slug: string;
  title: string;
  starts_at: string;
  ends_at: string;
}

// ------------------------------------------------------- Phase 32: standings

/** The standings' lifecycle state — LIVE until `ends_at`, FINAL after.
 *  Computed LAZILY at read time (the auto-finish decision — no worker job,
 *  no status flip; a published contest past its window stays `published`
 *  while the board reports `final`). Keep in sync with
 *  apps/api/src/models.rs `ContestStandingsState`. */
export type ContestStandingsState = 'live' | 'final';

/** One problem COLUMN of the standings board — the contest's VISIBLE
 *  problems (published + open — the detail's item-visibility rule), ordered
 *  by position. Keep in sync with
 *  apps/api/src/models.rs `ContestStandingsProblem`. */
export interface ContestStandingsProblem {
  statement_id: string;
  statement_slug: string;
  statement_title: string;
  position: number;
}

/** One user's BEST on one problem (inside the window) — the highest
 *  aggregate pct among their contest-tagged in-window SCORED submissions;
 *  `achieved_at` is the winning submission's created_at. Keep in sync with
 *  apps/api/src/models.rs `ContestStandingsBest`. */
export interface ContestStandingsBest {
  statement_id: string;
  best_score: number;
  achieved_at: string;
}

/** One user's row on the standings board (public surface only — rank,
 *  handle, role, total, the tie-break key, the per-problem bests). `total`
 *  = the SUM of the per-problem bests; `first_best` = the earliest
 *  per-problem best time (the tie-break key). `problems` is SPARSE (only
 *  problems with a scored in-window best) — align cells to the board's
 *  `problems` columns by `statement_id`. Keep in sync with
 *  apps/api/src/models.rs `ContestStandingsEntry`. */
export interface ContestStandingsEntry {
  rank: number;
  handle: string;
  role: UserRole;
  total: number;
  first_best: string;
  problems: ContestStandingsBest[];
  is_you: boolean;
}

/** The caller's standing on the board — `null` for anonymous callers AND
 *  callers without an in-window scored best (the board has no zero rows).
 *  `opted_out` powers the self-view note (the Phase 29 pattern). Keep in
 *  sync with apps/api/src/models.rs `ContestStandingsYou`. */
export interface ContestStandingsYou {
  rank: number;
  total: number;
  problems_scored: number;
  opted_out: boolean;
}

/** GET /api/contests/{slug}/standings — the contest standings, computed
 *  LIVE over the window (not a stored snapshot): per-problem best over the
 *  contest-tagged submissions inside the closed window, user total = the
 *  sum of the per-problem bests, tie-break earliest-achieved, the caller's
 *  rank. `entries` is the FULL board (no cap). Keep in sync with
 *  apps/api/src/models.rs `ContestStandingsResponse`. */
export interface ContestStandingsResponse {
  state: ContestStandingsState;
  problems: ContestStandingsProblem[];
  entries: ContestStandingsEntry[];
  you: ContestStandingsYou | null;
  participants: number;
}
