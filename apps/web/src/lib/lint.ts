// Quality lint — CLIENT MIRROR (Phase 20).
//
// The same rule set the server lint engine runs (apps/api/src/lint.rs),
// checked against the authoring DRAFT for instant feedback in
// StatementForm. The SERVER REMAINS THE AUTHORITY: these checks mirror the
// server's codes and bounds, but the publish/curation-submit gates are the
// server's (a statement that passes here can still be rejected there — and
// vice versa is impossible for the mirrored rules, since both sides check
// the same data with the same bounds).
//
// CODE VOCABULARY — must stay in sync with the server engine:
//   errors:   example_count, subtask_nonpositive_limit,
//             subtask_time_coherence, subtask_time_limit_too_large,
//             subtask_memory_too_large, subtask_weight_out_of_bounds,
//             stdin_files, file_diff_in_stdin_mode, text_in_files_mode,
//             files_comparison, files_mode_payload, files_count,
//             files_path, file_content_invalid, file_too_large,
//             files_total_too_large, io_mode_both,
//             too_many_reference_solutions, reference_solution_missing_source,
//             reference_language_mismatch, statement_md_too_large,
//             duplicate_title (SERVER-ONLY — see below)
//   warnings: no_reference_solutions, duplicate_reference_solution
//
// THE ONE RULE THE CLIENT CANNOT MIRROR: `duplicate_title` — it needs the
// database (does ANOTHER statement carry this title?). The server checks it
// at publish/curation-submit; the client silently skips it.
//
// Bounds are centralized on the server (apps/api/src/validation.rs); the
// constants below mirror them — change one, change both.

import type {
  ComparisonType,
  FileEntry,
  IoMode,
  Language,
  LintFinding,
  ReferenceSolution
} from '#lib/types';

// ---- mirrored bounds (server: apps/api/src/validation.rs) ----------------

/** Harness-wide memory ceiling. The server's CONFIG is authoritative (env
 *  `HARNESS_MEMORY_MAX_MB`, default 2048); the client mirror uses the
 *  default — a deployment that raises the cap makes this check stricter
 *  than the server (acceptable for instant feedback; the server decides). */
export const HARNESS_MEMORY_MAX_MB = 2048;
export const MAX_MD_LEN = 200_000;
export const MAX_REFERENCE_SOLUTIONS = 5;
export const MAX_FILES_PER_SIDE = 16;
export const MAX_FILE_BYTES = 65_536;
export const MAX_TOTAL_FILE_BYTES = 262_144;
export const MAX_TIME_MS = 3_600_000;
/** Path depth cap (server: validation.rs file_path_violation). */
export const MAX_PATH_COMPONENTS = 8;
export const MAX_PATH_LEN = 256;

// ---- input shape ----------------------------------------------------------

/** One subtask's lint-relevant slice (the StatementForm draft maps into
 *  this; the server builds it from stored rows). */
export interface LintSubtaskInput {
  position: number;
  is_example: boolean;
  weight: number;
  /** Per-subtask I/O override; null = the statement's mode. */
  io_mode: IoMode | null;
  input_text: string | null;
  input_files: FileEntry[] | null;
  expected_output: string | null;
  expected_files: FileEntry[] | null;
  time_target_ms: number;
  time_limit_ms: number;
  memory_limit_mb: number;
  comparison: ComparisonType;
}

/** The authoring draft the lint runs over. */
export interface LintDraftInput {
  statement_md: string;
  language: Language;
  io_mode: IoMode;
  reference_solutions: ReferenceSolution[];
  subtasks: LintSubtaskInput[];
}

// ---- engine ----------------------------------------------------------------

function error(
  code: string,
  message: string,
  subtask_position: number | null = null
): LintFinding {
  return { severity: 'error', code, message, subtask_position };
}

function warning(code: string, message: string): LintFinding {
  return { severity: 'warning', code, message, subtask_position: null };
}

/** The path-rule violation for one file path (mirror of the server's
 *  `file_path_violation` — validation.rs). Null when well-formed. */
export function filePathViolation(path: string): string | null {
  if (path.length === 0 || path.length > MAX_PATH_LEN) {
    return 'must be 1-256 characters';
  }
  if (path.startsWith('/') || path.startsWith('\\') || path.includes('\\')) {
    return "must be a relative path with '/' separators";
  }
  const components = path.split('/');
  if (components.length > MAX_PATH_COMPONENTS) {
    return `too many path components (max ${MAX_PATH_COMPONENTS})`;
  }
  for (const c of components) {
    if (c === '' || c === '.' || c === '..') {
      return "must not contain empty components, '.' or '..'";
    }
  }
  if (!/^[A-Za-z0-9._\/-]+$/.test(path)) {
    return "may only contain letters, digits, '-', '_', '.' and '/'";
  }
  return null;
}

/** Decoded byte length of a base64 content field; null when it is not
 *  valid base64. `atob` is available in the browser and in Node (the
 *  vitest gate). */
function decodedLength(content_b64: string): number | null {
  try {
    // atob is global in the browser and in Node (the vitest gate).
    return atob(content_b64).length;
  } catch {
    return null;
  }
}

/** Run every client-mirrorable lint rule over the draft. PURE — no I/O. */
export function lintStatementDraft(input: LintDraftInput): LintFinding[] {
  const findings: LintFinding[] = [];

  // ---- md bounds ----
  if ([...input.statement_md].length > MAX_MD_LEN) {
    findings.push(
      error(
        'statement_md_too_large',
        `statement_md exceeds the ${MAX_MD_LEN} character limit — shorten it before publishing`
      )
    );
  }

  // ---- subtask-level rules ----
  const exampleCount = input.subtasks.filter((s) => s.is_example).length;
  if (exampleCount !== 1) {
    findings.push(
      error(
        'example_count',
        `exactly one subtask must be marked as the example (is_example = true) — found ${exampleCount}`
      )
    );
  }

  for (const st of input.subtasks) {
    const pos = st.position;
    const effIo = st.io_mode ?? input.io_mode;

    // -- limits coherence --
    if (
      !Number.isFinite(st.time_target_ms) ||
      st.time_target_ms <= 0 ||
      !Number.isFinite(st.time_limit_ms) ||
      st.time_limit_ms <= 0 ||
      !Number.isFinite(st.memory_limit_mb) ||
      st.memory_limit_mb <= 0
    ) {
      findings.push(
        error(
          'subtask_nonpositive_limit',
          `subtask #${pos}: time_target_ms, time_limit_ms and memory_limit_mb must all be > 0`,
          pos
        )
      );
    }
    if (st.time_target_ms > st.time_limit_ms) {
      findings.push(
        error(
          'subtask_time_coherence',
          `subtask #${pos}: time_target_ms (${st.time_target_ms}) must be <= time_limit_ms (${st.time_limit_ms}) — the target is the score-curve knee, it cannot sit past the kill point`,
          pos
        )
      );
    }
    if (st.time_limit_ms > MAX_TIME_MS) {
      findings.push(
        error(
          'subtask_time_limit_too_large',
          `subtask #${pos}: time_limit_ms must be <= ${MAX_TIME_MS} (1 hour)`,
          pos
        )
      );
    }
    if (st.memory_limit_mb > HARNESS_MEMORY_MAX_MB) {
      findings.push(
        error(
          'subtask_memory_too_large',
          `subtask #${pos}: memory_limit_mb (${st.memory_limit_mb}) exceeds the harness maximum (${HARNESS_MEMORY_MAX_MB})`,
          pos
        )
      );
    }
    if (!Number.isFinite(st.weight) || st.weight <= 0 || st.weight > 100) {
      findings.push(
        error('subtask_weight_out_of_bounds', `subtask #${pos}: weight must be between 0 and 100`, pos)
      );
    }

    // -- I/O-shape rules (mirror the server) --
    if (effIo === 'stdin') {
      if (st.input_files !== null || st.expected_files !== null) {
        findings.push(
          error('stdin_files', `subtask #${pos}: files are not allowed in stdin mode`, pos)
        );
      }
      if (st.comparison === 'file_diff') {
        findings.push(
          error(
            'file_diff_in_stdin_mode',
            `subtask #${pos}: file_diff is not valid in stdin mode`,
            pos
          )
        );
      }
    } else if (effIo === 'files') {
      if (st.input_text !== null || st.expected_output !== null) {
        findings.push(
          error(
            'text_in_files_mode',
            `subtask #${pos}: text output is not allowed in files mode`,
            pos
          )
        );
      }
      if (st.comparison !== 'file_diff' && st.comparison !== 'custom_evaluator') {
        findings.push(
          error(
            'files_comparison',
            `subtask #${pos}: files mode requires file_diff or custom_evaluator comparison`,
            pos
          )
        );
      }
      lintFileSide(st.input_files, pos, 'input_files', findings);
      lintFileSide(st.expected_files, pos, 'expected_files', findings);
    } else if (effIo === 'both') {
      findings.push(
        error('io_mode_both', `subtask #${pos}: io_mode 'both' is not supported`, pos)
      );
    }
  }

  // ---- reference solutions ----
  if (input.reference_solutions.length > MAX_REFERENCE_SOLUTIONS) {
    findings.push(
      error(
        'too_many_reference_solutions',
        `at most ${MAX_REFERENCE_SOLUTIONS} reference solutions are allowed — found ${input.reference_solutions.length}`
      )
    );
  }
  if (input.reference_solutions.length === 0) {
    findings.push(
      warning(
        'no_reference_solutions',
        'no reference solution yet — add at least one: validation and curation auto-check run them against every subtask'
      )
    );
  }
  input.reference_solutions.forEach((sol, i) => {
    if (sol.source.trim() === '') {
      findings.push(
        error(
          'reference_solution_missing_source',
          `reference solution #${i + 1}: source is required (or remove the row)`
        )
      );
    }
    if (sol.language !== input.language) {
      findings.push(
        error(
          'reference_language_mismatch',
          `reference solution #${i + 1} uses '${sol.language}' but the statement language is '${input.language}' — the auto-check and validation run every solution in the statement's language`
        )
      );
    }
  });
  // Exact duplicates (same language + source) — allowed by the model but
  // almost always a copy-paste slip.
  const seen = new Set<string>();
  let duplicated = false;
  for (const sol of input.reference_solutions) {
    const key = `${sol.language}\u0000${sol.source}`;
    if (seen.has(key)) {
      duplicated = true;
      break;
    }
    seen.add(key);
  }
  if (duplicated) {
    findings.push(
      warning(
        'duplicate_reference_solution',
        'two reference solutions are identical (same language and source) — remove the duplicate unless it is deliberate'
      )
    );
  }

  return findings;
}

/** One side's (input_files / expected_files) payload check — mirror of the
 *  server's `lint_file_side`. */
function lintFileSide(
  files: FileEntry[] | null,
  pos: number,
  label: string,
  findings: LintFinding[]
): void {
  if (files === null) {
    findings.push(
      error('files_mode_payload', `subtask #${pos}: files mode requires ${label}`, pos)
    );
    return;
  }
  if (files.length === 0) {
    findings.push(
      error('files_mode_payload', `subtask #${pos}: ${label} must not be empty`, pos)
    );
    return;
  }
  if (files.length > MAX_FILES_PER_SIDE) {
    findings.push(
      error(
        'files_count',
        `subtask #${pos}: ${label} has ${files.length} files — at most ${MAX_FILES_PER_SIDE} per side`,
        pos
      )
    );
  }
  let totalBytes = 0;
  for (const f of files) {
    const violation = filePathViolation(f.path);
    if (violation !== null) {
      findings.push(
        error('files_path', `subtask #${pos}: ${label}: path '${f.path}': ${violation}`, pos)
      );
    }
    const len = decodedLength(f.content_b64);
    if (len === null) {
      findings.push(
        error(
          'file_content_invalid',
          `subtask #${pos}: ${label}: path '${f.path}': content_b64 is not valid base64`,
          pos
        )
      );
      continue;
    }
    if (len === 0) {
      findings.push(
        error(
          'file_content_invalid',
          `subtask #${pos}: ${label}: path '${f.path}': content must not be empty`,
          pos
        )
      );
      continue;
    }
    if (len > MAX_FILE_BYTES) {
      findings.push(
        error(
          'file_too_large',
          `subtask #${pos}: ${label}: path '${f.path}': too large (max ${MAX_FILE_BYTES} bytes)`,
          pos
        )
      );
    }
    totalBytes += len;
  }
  if (totalBytes > MAX_TOTAL_FILE_BYTES) {
    findings.push(
      error(
        'files_total_too_large',
        `subtask #${pos}: ${label}: total size must be <= ${MAX_TOTAL_FILE_BYTES} bytes`,
        pos
      )
    );
  }
}

/** The blocking subset — error-severity findings (the publish/curation
 *  split: errors block, warnings pass; the server owns the gate, this is
 *  the client's pre-flight mirror). */
export function blockingFindings(findings: LintFinding[]): LintFinding[] {
  return findings.filter((f) => f.severity === 'error');
}
