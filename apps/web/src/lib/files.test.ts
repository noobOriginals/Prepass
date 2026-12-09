// Phase 21 gate: the file I/O helpers (#lib/files.ts) and the wiring from
// the authoring editor's rows into the lint mirror (#lib/lint.ts). The lint
// mirror's own files-mode rules (traversal, sizes, base64, comparison) are
// pinned in lint.test.ts (Phase 20's forward-looking tests) — these tests pin
// the OTHER half of the contract: the editor's TEXT rows survive the
// base64 encode/decode round trip, and rows encoded the way the form encodes
// them are accepted/rejected by the mirror exactly as the server would.
import { describe, expect, it } from 'vitest';
import { decodeFileContent, encodeFileContent } from '#lib/files';
import { lintStatementDraft, type LintDraftInput, type LintSubtaskInput } from '#lib/lint';
import type { FileEntry } from '#lib/types';

describe('encodeFileContent / decodeFileContent — round trips', () => {
  it('round-trips ASCII', () => {
    const text = 'hello\nworld\n';
    expect(decodeFileContent(encodeFileContent(text))).toBe(text);
  });

  it('round-trips UTF-8 (accents, CJK, emoji)', () => {
    for (const text of ['héllo wörld', '日本語のテキスト', 'emoji: 🎉🚀', 'mix: é中🎉']) {
      expect(decodeFileContent(encodeFileContent(text))).toBe(text);
    }
  });

  it('encodes to the standard base64 the API/worker expect', () => {
    // "hello" — the exact payload the API tests + worker tests use.
    expect(encodeFileContent('hello')).toBe('aGVsbG8=');
    expect(decodeFileContent('aGVsbG8=')).toBe('hello');
  });

  it('round-trips a 64 KiB file (the per-file cap) without stack issues', () => {
    const text = 'x'.repeat(65_536);
    const encoded = encodeFileContent(text);
    expect(decodeFileContent(encoded)).toBe(text);
  });

  it('decodes invalid base64 to the empty string (never throws)', () => {
    expect(decodeFileContent('not-base64!!')).toBe('');
    expect(decodeFileContent('')).toBe('');
  });

  it('replaces invalid UTF-8 bytes instead of throwing', () => {
    // "/w==" is the base64 of the single byte 0xFF — not valid UTF-8, so
    // the display/prefill path must not crash.
    const decoded = decodeFileContent('/w==');
    expect(decoded).toContain('\uFFFD');
  });
});

describe('editor rows → LintSubtaskInput wiring', () => {
  /** Builds the lint input EXACTLY the way StatementForm does: text rows →
   *  base64 FileEntry rows, text fields nulled in files mode. */
  function filesLintInput(
    inputRows: { path: string; content: string }[],
    expectedRows: { path: string; content: string }[]
  ): LintDraftInput {
    const toEntries = (rows: { path: string; content: string }[]): FileEntry[] =>
      rows.map((r) => ({ path: r.path, content_b64: encodeFileContent(r.content) }));
    const subtask = (position: number, is_example: boolean): LintSubtaskInput => ({
      position,
      is_example,
      weight: 1,
      io_mode: null,
      input_text: null,
      input_files: toEntries(inputRows),
      expected_output: null,
      expected_files: toEntries(expectedRows),
      time_target_ms: 100,
      time_limit_ms: 500,
      memory_limit_mb: 256,
      comparison: 'file_diff'
    });
    return {
      statement_md: '# t',
      language: 'python',
      io_mode: 'files',
      reference_solutions: [{ language: 'python', source: 'print(1)' }],
      subtasks: [subtask(0, true), subtask(1, false)]
    };
  }

  it('encoded rows pass the mirror clean (the happy path the form relies on)', () => {
    const findings = lintStatementDraft(
      filesLintInput([{ path: 'in/a.txt', content: 'hello' }], [{ path: 'out/a.txt', content: 'hello' }])
    );
    expect(findings).toEqual([]);
  });

  it('encoded rows with a traversal path are flagged (files_path)', () => {
    const findings = lintStatementDraft(
      filesLintInput([{ path: '../escape.txt', content: 'x' }], [{ path: 'out.txt', content: 'x' }])
    );
    expect(findings.map((f) => f.code)).toContain('files_path');
  });

  it('encoded rows with empty content are flagged (file_content_invalid)', () => {
    const findings = lintStatementDraft(
      filesLintInput([{ path: 'a.txt', content: '' }], [{ path: 'out.txt', content: 'x' }])
    );
    expect(findings.map((f) => f.code)).toContain('file_content_invalid');
  });

  it('more than 16 rows per side are flagged (files_count)', () => {
    const rows = Array.from({ length: 17 }, (_, i) => ({ path: `f${i}.txt`, content: 'x' }));
    const findings = lintStatementDraft(filesLintInput(rows, [{ path: 'out.txt', content: 'x' }]));
    expect(findings.map((f) => f.code)).toContain('files_count');
  });

  it('a side over 256 KiB total is flagged (files_total_too_large)', () => {
    // 5 files × 60 KiB = 300 KiB — each under the 64 KiB per-file cap.
    const chunk = 'x'.repeat(60 * 1024);
    const rows = Array.from({ length: 5 }, (_, i) => ({ path: `f${i}.txt`, content: chunk }));
    const findings = lintStatementDraft(filesLintInput(rows, [{ path: 'out.txt', content: 'x' }]));
    expect(findings.map((f) => f.code)).toContain('files_total_too_large');
  });

  it('UTF-8 content encodes to valid base64 the mirror accepts', () => {
    const findings = lintStatementDraft(
      filesLintInput(
        [{ path: 'in/日本語.txt', content: 'こんにちは' }],
        [{ path: 'out/日本語.txt', content: 'こんにちは' }]
      )
    );
    // The path has non-ASCII characters — the server path rule rejects them
    // (letters/digits/-_.// only), so files_path MUST fire; the CONTENT must
    // not be flagged (valid base64, non-empty, small).
    const codes = findings.map((f) => f.code);
    expect(codes).toContain('files_path');
    expect(codes).not.toContain('file_content_invalid');
    expect(codes).not.toContain('file_too_large');
  });
});