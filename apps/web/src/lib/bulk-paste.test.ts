// Phase 23 gate: the bulk-paste parser (#lib/bulk-paste.ts) — the format
// contract (blank-line-separated blocks, the `---` input/expected separator,
// input-only blocks) pinned case by case.
import { describe, expect, it } from 'vitest';
import { parseBulkPaste } from '#lib/bulk-paste';

describe('parseBulkPaste — the documented format', () => {
  it('parses blank-line-separated blocks with --- separators', () => {
    const text = [
      '1 2',
      '---',
      '3',
      '',
      '10 20',
      '---',
      '30',
      ''
    ].join('\n');
    expect(parseBulkPaste(text)).toEqual([
      { input: '1 2', expected: '3' },
      { input: '10 20', expected: '30' }
    ]);
  });

  it('treats a block without --- as input-only (empty expected)', () => {
    const text = ['hello world', '', 'foo bar'].join('\n');
    expect(parseBulkPaste(text)).toEqual([
      { input: 'hello world', expected: '' },
      { input: 'foo bar', expected: '' }
    ]);
  });

  it('keeps multi-line inputs and expected outputs', () => {
    const text = ['line a', 'line b', '---', 'out 1', 'out 2'].join('\n');
    expect(parseBulkPaste(text)).toEqual([
      { input: 'line a\nline b', expected: 'out 1\nout 2' }
    ]);
  });

  it('splits on the FIRST --- only; later --- lines belong to the expected', () => {
    const text = ['in', '---', 'mid', '---', 'tail'].join('\n');
    expect(parseBulkPaste(text)).toEqual([{ input: 'in', expected: 'mid\n---\ntail' }]);
  });

  it('allows whitespace around the separator and trims blocks', () => {
    const text = '  in  \n  ---  \n  out  ';
    expect(parseBulkPaste(text)).toEqual([{ input: 'in', expected: 'out' }]);
  });

  it('handles CRLF input', () => {
    const text = '1 2\r\n---\r\n3\r\n\r\n4 5\r\n---\r\n9\r\n';
    expect(parseBulkPaste(text)).toEqual([
      { input: '1 2', expected: '3' },
      { input: '4 5', expected: '9' }
    ]);
  });

  it('skips empty and whitespace-only blocks', () => {
    const text = ['', '   ', '1', '', '\t', '2'].join('\n');
    expect(parseBulkPaste(text)).toEqual([
      { input: '1', expected: '' },
      { input: '2', expected: '' }
    ]);
  });

  it('returns an empty array for empty/whitespace-only text', () => {
    expect(parseBulkPaste('')).toEqual([]);
    expect(parseBulkPaste('   \n\n  ')).toEqual([]);
  });

  it('keeps an expected-only block (empty input, author fills the input)', () => {
    const text = ['---', 'expected answer'].join('\n');
    expect(parseBulkPaste(text)).toEqual([{ input: '', expected: 'expected answer' }]);
  });

  it('a bare --- block with nothing else yields nothing', () => {
    expect(parseBulkPaste('---')).toEqual([]);
  });
});
