// Bulk-paste parser (Phase 23) — the lightweight form helper that turns a
// pasted block of test cases into subtask rows.
//
// FORMAT (documented — docs/TEST-TOOLING.md §"Bulk paste"):
//
//   * Cases are BLOCKS SEPARATED BY BLANK LINES.
//   * Within a block, a line consisting of exactly `---` (three hyphens,
//     surrounding whitespace allowed) separates the INPUT from the EXPECTED
//     OUTPUT: the lines before it are the input, the lines after it are the
//     expected output. A block WITHOUT a `---` line is input-only (the
//     expected output stays empty for the author to fill — e.g. paired with
//     a reference solution or the generator).
//   * Extra `---` lines after the first belong to the expected output.
//   * CRLF is handled; leading/trailing whitespace per block is trimmed;
//     empty/whitespace-only blocks are skipped.
//
// LIMITATION (documented): a case whose input or expected output contains a
// BLANK LINE cannot be pasted this way — blank lines end blocks. Use the
// generator, the random-case builder, or the per-case editors for those.
//
// Pure function — no DOM, vitest-tested (bulk-paste.test.ts).

export interface ParsedCase {
  input: string;
  expected: string;
}

/** A block separator: exactly `---` (whitespace around it allowed). */
const SEPARATOR = /^---$/;

/**
 * Parse pasted text into (input, expected) cases. Returns an empty array
 * for empty/whitespace-only input. Never throws — a pathological paste
 * yields at most one case per block.
 */
export function parseBulkPaste(text: string): ParsedCase[] {
  const normalized = text.replace(/\r\n?/g, '\n');
  const cases: ParsedCase[] = [];

  // Split into blocks on blank lines (a blank line = empty or whitespace-only).
  let block: string[] = [];
  const blocks: string[][] = [];
  for (const line of normalized.split('\n')) {
    if (line.trim() === '') {
      if (block.length > 0) {
        blocks.push(block);
        block = [];
      }
      continue;
    }
    block.push(line);
  }
  if (block.length > 0) blocks.push(block);

  for (const lines of blocks) {
    // The FIRST `---` line splits input from expected; later ones are part
    // of the expected output.
    const sepIndex = lines.findIndex((l) => SEPARATOR.test(l.trim()));
    let input: string;
    let expected: string;
    if (sepIndex === -1) {
      input = lines.join('\n');
      expected = '';
    } else {
      input = lines.slice(0, sepIndex).join('\n');
      expected = lines.slice(sepIndex + 1).join('\n');
    }
    // Trim the block's outer whitespace; an entirely-empty block yields
    // nothing (skipped).
    input = input.trim();
    expected = expected.trim();
    if (input === '' && expected === '') continue;
    cases.push({ input, expected });
  }

  return cases;
}