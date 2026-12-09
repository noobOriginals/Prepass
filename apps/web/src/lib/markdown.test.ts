// Phase 13 gate: markdown sanitization must strip scripts, event handlers,
// and script-capable URLs while keeping legitimate markdown rendering.
// These tests are the acceptance proof for "sanitizer tests prove
// script/event/javascript: stripping" (AGENTS.md §4 Phase 13).
import { describe, expect, it } from 'vitest';
import { renderMarkdown } from '#lib/markdown';

describe('renderMarkdown — sanitization', () => {
  it('strips <script> tags (marked passes raw HTML through; DOMPurify removes it)', () => {
    const html = renderMarkdown('# Hello\n\n<script>alert("xss")</script>');
    expect(html).not.toContain('<script');
    expect(html).not.toContain('alert');
    expect(html).toContain('<h1>Hello</h1>');
  });

  it('strips on* event-handler attributes', () => {
    const img = renderMarkdown('<img src="x" onerror="alert(1)">');
    expect(img).not.toContain('onerror');
    expect(img).not.toContain('alert');

    const anchor = renderMarkdown('<a href="#" onclick="steal()">click</a>');
    expect(anchor).not.toContain('onclick');
    expect(anchor).toContain('click');
  });

  it('neutralizes javascript: URLs (href removed, link text kept)', () => {
    const html = renderMarkdown('[click](javascript:alert(1))');
    expect(html).not.toContain('javascript:');
    expect(html).not.toContain('href');
    expect(html).toContain('click');
  });

  it('neutralizes data: URLs (including data:text/html script payloads)', () => {
    const html = renderMarkdown(
      '<a href="data:text/html,<script>alert(1)</script>">x</a>'
    );
    expect(html).not.toContain('data:text/html');
    expect(html).not.toContain('<script');
  });

  it('strips iframe/object/embed/form and form controls', () => {
    const html = renderMarkdown(
      '<iframe src="https://evil.example"></iframe>' +
        '<object data="x"></object><embed><form><input name="a"></form>'
    );
    expect(html).not.toContain('<iframe');
    expect(html).not.toContain('<object');
    expect(html).not.toContain('<embed');
    expect(html).not.toContain('<form');
    expect(html).not.toContain('<input');
  });

  it('does not let non-URL attributes with data:-looking values break anything', () => {
    // The URI deny-list applies to URL-bearing attributes only; a title with
    // "data:" in it is harmless text and must survive sanitization intact.
    const html = renderMarkdown('<span title="data: notes">ok</span>');
    expect(html).toContain('data: notes');
  });
});

describe('renderMarkdown — allowed markdown renders', () => {
  const source = [
    '# Title',
    '',
    'Some **bold** text.',
    '',
    '- one',
    '- two',
    '',
    '```js',
    'const x = 1;',
    '```',
    '',
    '[Prepass](https://prepass.example)',
    '',
    '> a quote'
  ].join('\n');

  it('renders headings, emphasis, lists, fenced code, links, blockquotes', () => {
    const html = renderMarkdown(source);
    expect(html).toContain('<h1>Title</h1>');
    expect(html).toContain('<strong>bold</strong>');
    expect(html).toContain('<ul>');
    expect(html).toContain('<li>one</li>');
    expect(html).toContain('<li>two</li>');
    expect(html).toContain('<pre>');
    expect(html).toContain('<code');
    expect(html).toContain('const x = 1;');
    expect(html).toContain('<a href="https://prepass.example"');
    expect(html).toContain('<blockquote>');
  });

  it('renders GFM tables', () => {
    const html = renderMarkdown('| a | b |\n|---|---|\n| 1 | 2 |');
    expect(html).toContain('<table>');
    expect(html).toContain('<td>1</td>');
  });

  it('hardens links: rel="noopener noreferrer" on every link, target="_blank" only for external ones', () => {
    const html = renderMarkdown('[ext](https://example.com) and [rel](/statements)');
    const relCount = (html.match(/rel="noopener noreferrer"/g) ?? []).length;
    expect(relCount).toBe(2);
    // Exactly one target attribute — the external link; the relative one
    // stays same-tab.
    const targetCount = (html.match(/target="/g) ?? []).length;
    expect(targetCount).toBe(1);
    expect(html).toContain('target="_blank"');
  });

  it('does not add target to in-app links even when the href is a bare path', () => {
    const html = renderMarkdown('[home](/)');
    expect(html).not.toContain('target=');
    expect(html).toContain('href="/"');
  });
});