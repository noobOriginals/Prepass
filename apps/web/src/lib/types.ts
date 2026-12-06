// Typed contracts for the Prepass API. Keep in sync with
// apps/api/src/models.rs — the API and the frontend must agree on the
// shapes of every payload (AGENTS.md §6).

export type Language = 'python' | 'cpp' | 'java';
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
