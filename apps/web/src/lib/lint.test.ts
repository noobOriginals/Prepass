// Phase 20 gate: the client lint mirror (#lib/lint.ts). The server engine
// (apps/api/src/lint.rs) owns the blocking gates; these tests pin the
// MIRRORED rules — the same codes and the same bounds — so the two cannot
// drift silently. The duplicate-title rule is server-only (needs the DB)
// and deliberately absent here.
import { describe, expect, it } from 'vitest';
import {
  blockingFindings,
  filePathViolation,
  lintStatementDraft,
  HARNESS_MEMORY_MAX_MB,
  MAX_FILE_BYTES,
  type LintDraftInput,
  type LintSubtaskInput
} from '#lib/lint';
import type { FileEntry } from '#lib/types';

function subtask(overrides: Partial<LintSubtaskInput> = {}): LintSubtaskInput {
  return {
    position: 0,
    is_example: true,
    weight: 1,
    io_mode: null,
    input_text: 'in',
    input_files: null,
    expected_output: 'out',
    expected_files: null,
    time_target_ms: 100,
    time_limit_ms: 500,
    memory_limit_mb: 256,
    comparison: 'exact',
    ...overrides
  };
}

function draft(overrides: Partial<LintDraftInput> = {}): LintDraftInput {
  return {
    statement_md: '# t',
    language: 'python',
    io_mode: 'stdin',
    reference_solutions: [{ language: 'python', source: 'print(1)' }],
    subtasks: [subtask(), subtask({ position: 1, is_example: false })],
    ...overrides
  };
}

function codes(findings: ReturnType<typeof lintStatementDraft>): string[] {
  return findings.map((f) => f.code);
}

describe('lintStatementDraft — clean draft', () => {
  it('has no findings', () => {
    expect(lintStatementDraft(draft())).toEqual([]);
  });
});

describe('limits coherence', () => {
  it('flags time_target > time_limit', () => {
    const findings = lintStatementDraft(
      draft({
        subtasks: [
          subtask({ time_target_ms: 900, time_limit_ms: 500 }),
          subtask({ position: 1, is_example: false, time_target_ms: 900, time_limit_ms: 500 })
        ]
      })
    );
    const f = findings.find((x) => x.code === 'subtask_time_coherence');
    expect(f).toBeDefined();
    expect(f!.severity).toBe('error');
    expect(f!.subtask_position).toBe(0);
  });

  it('flags nonpositive limits', () => {
    const findings = lintStatementDraft(
      draft({ subtasks: [subtask({ memory_limit_mb: 0 }), subtask({ position: 1, is_example: false })] })
    );
    expect(codes(findings)).toContain('subtask_nonpositive_limit');
  });

  it('flags memory above the harness maximum', () => {
    const findings = lintStatementDraft(
      draft({
        subtasks: [
          subtask({ memory_limit_mb: HARNESS_MEMORY_MAX_MB + 1 }),
          subtask({ position: 1, is_example: false })
        ]
      })
    );
    expect(codes(findings)).toContain('subtask_memory_too_large');
  });

  it('flags out-of-bounds weights', () => {
    const findings = lintStatementDraft(
      draft({ subtasks: [subtask({ weight: 0 }), subtask({ position: 1, is_example: false })] })
    );
    expect(codes(findings)).toContain('subtask_weight_out_of_bounds');
    const findings2 = lintStatementDraft(
      draft({ subtasks: [subtask({ weight: 101 }), subtask({ position: 1, is_example: false })] })
    );
    expect(codes(findings2)).toContain('subtask_weight_out_of_bounds');
  });

  it('flags a time limit beyond one hour', () => {
    const findings = lintStatementDraft(
      draft({
        subtasks: [
          subtask({ time_target_ms: 100, time_limit_ms: 3_600_001 }),
          subtask({ position: 1, is_example: false })
        ]
      })
    );
    expect(codes(findings)).toContain('subtask_time_limit_too_large');
  });
});

describe('example rule', () => {
  it('flags zero examples', () => {
    const findings = lintStatementDraft(
      draft({ subtasks: [subtask({ is_example: false }), subtask({ position: 1, is_example: false })] })
    );
    expect(codes(findings)).toContain('example_count');
  });

  it('flags two examples', () => {
    const findings = lintStatementDraft(
      draft({ subtasks: [subtask(), subtask({ position: 1, is_example: true })] })
    );
    expect(codes(findings)).toContain('example_count');
  });
});

describe('md bounds', () => {
  it('flags statement_md over the limit', () => {
    const findings = lintStatementDraft(draft({ statement_md: 'x'.repeat(200_001) }));
    expect(codes(findings)).toContain('statement_md_too_large');
  });

  it('accepts statement_md at the limit', () => {
    const findings = lintStatementDraft(draft({ statement_md: 'x'.repeat(200_000) }));
    expect(codes(findings)).not.toContain('statement_md_too_large');
  });
});

describe('reference solutions', () => {
  it('warns (does not error) when there are none', () => {
    const findings = lintStatementDraft(draft({ reference_solutions: [] }));
    const f = findings.find((x) => x.code === 'no_reference_solutions');
    expect(f).toBeDefined();
    expect(f!.severity).toBe('warning');
    expect(blockingFindings(findings)).toEqual([]);
  });

  it('flags a language mismatch against the statement language', () => {
    const findings = lintStatementDraft(
      draft({ reference_solutions: [{ language: 'cpp', source: 'int main() {}' }] })
    );
    const f = findings.find((x) => x.code === 'reference_language_mismatch');
    expect(f).toBeDefined();
    expect(f!.severity).toBe('error');
  });

  it('flags an empty source and more than five solutions', () => {
    const findings = lintStatementDraft(
      draft({ reference_solutions: [{ language: 'python', source: '   ' }] })
    );
    expect(codes(findings)).toContain('reference_solution_missing_source');

    const six = Array.from({ length: 6 }, (_, i) => ({
      language: 'python' as const,
      source: `print(${i})`
    }));
    const findings2 = lintStatementDraft(draft({ reference_solutions: six }));
    expect(codes(findings2)).toContain('too_many_reference_solutions');
  });

  it('warns on exact duplicates', () => {
    const findings = lintStatementDraft(
      draft({
        reference_solutions: [
          { language: 'python', source: 'print(1)' },
          { language: 'python', source: 'print(1)' }
        ]
      })
    );
    const f = findings.find((x) => x.code === 'duplicate_reference_solution');
    expect(f).toBeDefined();
    expect(f!.severity).toBe('warning');
  });
});

describe('files-mode shape (forward-looking — the Phase 21 editor)', () => {
  const b64 = (s: string) => btoa(s);

  function filesDraft(input_files: FileEntry[] | null, expected_files: FileEntry[] | null) {
    return draft({
      io_mode: 'files',
      subtasks: [
        subtask({
          io_mode: 'files',
          comparison: 'file_diff',
          input_text: null,
          expected_output: null,
          input_files,
          expected_files
        }),
        subtask({
          position: 1,
          is_example: false,
          io_mode: 'files',
          comparison: 'file_diff',
          input_text: null,
          expected_output: null,
          input_files,
          expected_files
        })
      ]
    });
  }

  it('accepts a well-formed files subtask', () => {
    const files: FileEntry[] = [{ path: 'in/a.txt', content_b64: b64('hello') }];
    expect(lintStatementDraft(filesDraft(files, files))).toEqual([]);
  });

  it('flags a missing/empty payload', () => {
    expect(codes(lintStatementDraft(filesDraft(null, null)))).toContain('files_mode_payload');
    expect(codes(lintStatementDraft(filesDraft([], [])))).toContain('files_mode_payload');
  });

  it('flags traversal and absolute paths', () => {
    const files: FileEntry[] = [{ path: '../escape.txt', content_b64: b64('x') }];
    expect(codes(lintStatementDraft(filesDraft(files, files)))).toContain('files_path');
    const abs: FileEntry[] = [{ path: '/etc/passwd', content_b64: b64('x') }];
    expect(codes(lintStatementDraft(filesDraft(abs, abs)))).toContain('files_path');
  });

  it('flags more than 16 files per side', () => {
    const files: FileEntry[] = Array.from({ length: 17 }, (_, i) => ({
      path: `f${i}.txt`,
      content_b64: b64('x')
    }));
    expect(codes(lintStatementDraft(filesDraft(files, files)))).toContain('files_count');
  });

  it('flags a file over 64 KiB and a side over 256 KiB', () => {
    const big: FileEntry[] = [{ path: 'big.bin', content_b64: btoa('x'.repeat(MAX_FILE_BYTES + 1)) }];
    expect(codes(lintStatementDraft(filesDraft(big, big)))).toContain('file_too_large');

    // 5 files × 60 KiB = 300 KiB > 256 KiB total (each file under the
    // per-file cap).
    const chunk = 'x'.repeat(60 * 1024);
    const many: FileEntry[] = Array.from({ length: 5 }, (_, i) => ({
      path: `f${i}.txt`,
      content_b64: btoa(chunk)
    }));
    expect(codes(lintStatementDraft(filesDraft(many, many)))).toContain('files_total_too_large');
  });

  it('flags invalid base64 and empty content', () => {
    const bad: FileEntry[] = [{ path: 'a.txt', content_b64: 'not-base64!!' }];
    expect(codes(lintStatementDraft(filesDraft(bad, bad)))).toContain('file_content_invalid');
    const empty: FileEntry[] = [{ path: 'a.txt', content_b64: '' }];
    expect(codes(lintStatementDraft(filesDraft(empty, empty)))).toContain('file_content_invalid');
  });

  it('flags text in files mode and a wrong comparison', () => {
    const files: FileEntry[] = [{ path: 'a.txt', content_b64: b64('x') }];
    const d = filesDraft(files, files);
    d.subtasks[0].input_text = 'leak';
    d.subtasks[1].expected_output = 'leak';
    expect(codes(lintStatementDraft(d))).toContain('text_in_files_mode');

    const d2 = draft({
      io_mode: 'files',
      subtasks: [
        subtask({ io_mode: 'files', comparison: 'exact', input_files: files, expected_files: files }),
        subtask({ position: 1, is_example: false })
      ]
    });
    expect(codes(lintStatementDraft(d2))).toContain('files_comparison');
  });
});

describe('stdin-mode shape', () => {
  it('flags files in stdin mode and file_diff in stdin mode', () => {
    const files: FileEntry[] = [{ path: 'a.txt', content_b64: btoa('x') }];
    const findings = lintStatementDraft(
      draft({
        subtasks: [
          subtask({ input_files: files, comparison: 'file_diff' }),
          subtask({ position: 1, is_example: false })
        ]
      })
    );
    const c = codes(findings);
    expect(c).toContain('stdin_files');
    expect(c).toContain('file_diff_in_stdin_mode');
  });
});

describe('filePathViolation — mirrors the server predicate', () => {
  it('accepts well-formed paths', () => {
    expect(filePathViolation('a.txt')).toBeNull();
    expect(filePathViolation('in/a.txt')).toBeNull();
    expect(filePathViolation('my-file_v1.0/dat.bin')).toBeNull();
  });

  it('rejects the server-rejected shapes', () => {
    expect(filePathViolation('')).not.toBeNull();
    expect(filePathViolation('../up')).not.toBeNull();
    expect(filePathViolation('/absolute')).not.toBeNull();
    expect(filePathViolation('win\\path')).not.toBeNull();
    expect(filePathViolation('trailing/')).not.toBeNull();
    expect(filePathViolation('./dot')).not.toBeNull();
    expect(filePathViolation('bad name.txt')).not.toBeNull();
    expect(filePathViolation('a/'.repeat(9))).not.toBeNull(); // > 8 components
  });
});

describe('error/warning split', () => {
  it('warnings never block; errors do', () => {
    // Warning-only draft (no reference solutions) → nothing blocks.
    const warningOnly = lintStatementDraft(draft({ reference_solutions: [] }));
    expect(warningOnly.length).toBeGreaterThan(0);
    expect(blockingFindings(warningOnly)).toEqual([]);

    // One error → it blocks.
    const withError = lintStatementDraft(
      draft({
        subtasks: [
          subtask({ time_target_ms: 900 }),
          subtask({ position: 1, is_example: false })
        ]
      })
    );
    expect(blockingFindings(withError).length).toBe(1);
  });
});
