// Phase 13 review — ADVERSARIAL sanitizer suite (added by the reviewer).
//
// Goes beyond markdown.test.ts: every vector below is asserted on the FINAL
// sanitized output, re-parsed as a document (not just "no exception thrown").
// The assertions mirror what a browser would actually execute:
//   - forbidden elements must not exist anywhere (incl. <template> content);
//   - no on* event-handler attribute may survive on any element;
//   - no URL-bearing attribute may carry a javascript:/vbscript:/data: URL
//     after applying the browser's URL-normalization rules (browsers strip
//     leading/trailing C0 controls + space and remove ALL tab/newline
//     characters before scheme resolution — so entity-obfuscated
//     `jav&#x09;ascript:` must be treated as `javascript:` here).
import { describe, expect, it } from 'vitest';
import { renderMarkdown } from '#lib/markdown';

const FORBIDDEN_TAGS = new Set([
  'SCRIPT', 'STYLE', 'IFRAME', 'OBJECT', 'EMBED', 'FORM', 'INPUT', 'BUTTON',
  'SELECT', 'TEXTAREA', 'META', 'LINK', 'BASE'
]);

// URL-bearing attributes a browser may navigate to / fetch / script.
const URI_ATTRS = new Set([
  'href', 'src', 'action', 'formaction', 'poster', 'cite', 'longdesc',
  'background', 'xlink:href', 'srcdoc', 'data', 'ping', 'srcset', 'manifest',
  'codebase', 'archive', 'classid', 'usemap', 'folder', 'navigatesubtree'
]);

/** Browser URL-spec normalization: strip all tab/LF/CR anywhere, then trim
 *  leading/trailing C0 controls + space ( WHATWG URL parser steps ). */
function normalizeUrlValue(value: string): string {
  return value
    .replace(/[\t\n\r]/g, '')
    .replace(/^[\u0000-\u0020]+/, '')
    .replace(/[\u0000-\u0020]+$/, '');
}

function collectElements(root: ParentNode): Element[] {
  const out: Element[] = [];
  const walk = (node: ParentNode) => {
    node.querySelectorAll('*').forEach((el) => {
      out.push(el);
      // <template> content lives in a separate fragment — querySelectorAll
      // does not descend into it, but browsers can activate it (and
      // mXSS payloads hide there).
      if (el instanceof HTMLTemplateElement) walk(el.content);
    });
  };
  walk(root);
  return out;
}

function assertNeutralized(html: string): void {
  // Raw-string belt-and-braces (these substrings must never appear at all).
  expect(html, 'raw <script markup survived').not.toMatch(/<\s*script/i);
  expect(html.toLowerCase(), 'raw javascript: survived').not.toContain('javascript:');

  const doc = new DOMParser().parseFromString(html, 'text/html');
  for (const el of collectElements(doc)) {
    expect(
      FORBIDDEN_TAGS.has(el.tagName.toUpperCase()),
      `forbidden element <${el.tagName.toLowerCase()}> survived`
    ).toBe(false);
    for (const attr of Array.from(el.attributes)) {
      expect(
        /^on/i.test(attr.name),
        `event-handler attribute ${attr.name}=… survived on <${el.tagName.toLowerCase()}>`
      ).toBe(false);
      if (URI_ATTRS.has(attr.name.toLowerCase())) {
        const norm = normalizeUrlValue(attr.value).toLowerCase();
        expect(norm.startsWith('javascript:'), `javascript: URL survived in ${attr.name}`).toBe(false);
        expect(norm.startsWith('vbscript:'), `vbscript: URL survived in ${attr.name}`).toBe(false);
        expect(norm.startsWith('data:'), `data: URL survived in ${attr.name}`).toBe(false);
      }
    }
  }
}

describe('adversarial vectors — script & event handlers', () => {
  it('<img src=x onerror=alert(1)> — handler stripped, img text-safe', () => {
    const html = renderMarkdown('<img src=x onerror=alert(1)>');
    assertNeutralized(html);
    expect(html).toContain('<img'); // the element itself may remain, inert
  });

  it('<svg><script>alert(1)</script></svg> — no script inside foreign content', () => {
    const html = renderMarkdown('<svg><script>alert(1)</script></svg>');
    assertNeutralized(html);
  });

  it('<body onload=alert(1)> — body/handler gone', () => {
    const html = renderMarkdown('<body onload=alert(1)>hello</body>');
    assertNeutralized(html);
  });

  it('<form><button formaction="javascript:alert(1)"> — form + control gone', () => {
    const html = renderMarkdown('<form><button formaction="javascript:alert(1)">go</button></form>');
    assertNeutralized(html);
  });

  it('<template><script>alert(1)</script></template> — template content sanitized', () => {
    const html = renderMarkdown('<template><script>alert(1)</script></template>');
    assertNeutralized(html);
  });

  it('<iframe srcdoc="…<script>…"> — iframe + srcdoc gone', () => {
    const html = renderMarkdown('<iframe srcdoc="&lt;script&gt;alert(1)&lt;/script&gt;"></iframe>');
    assertNeutralized(html);
    expect(html).not.toContain('srcdoc');
  });

  it('<object data=…> and <embed> — gone', () => {
    const html = renderMarkdown(
      '<object data="javascript:alert(1)"></object><embed src="javascript:alert(1)">'
    );
    assertNeutralized(html);
  });

  it('<meta http-equiv=refresh> and <base href=javascript:> — gone', () => {
    const html = renderMarkdown(
      '<meta http-equiv="refresh" content="0;url=javascript:alert(1)">' +
        '<base href="javascript:alert(1)">'
    );
    assertNeutralized(html);
  });

  it('<style> block with javascript: url() — gone', () => {
    const html = renderMarkdown('<style>body { background: url("javascript:alert(1)") }</style>');
    assertNeutralized(html);
  });

  it('mXSS-ish breakout: <math><mtext><table><mglyph><style><!--</style><img onerror…>', () => {
    const html = renderMarkdown(
      '<math><mtext><table><mglyph><style><!--</style><img src=x onerror=alert(1)>'
    );
    assertNeutralized(html);
  });

  it('nested breakout: <div><svg><foreignObject><script>alert(1)</script>', () => {
    const html = renderMarkdown('<div><svg><foreignObject><script>alert(1)</script></foreignObject></svg></div>');
    assertNeutralized(html);
  });

  it('recursive nesting: <div><div onclick=…><span onmouseover=…>deep</span></div></div>', () => {
    const html = renderMarkdown(
      '<div onclick="alert(1)"><div onmouseover="alert(2)"><span onfocus="alert(3)">deep</span></div></div>'
    );
    assertNeutralized(html);
  });

  it('duplicate/nested handler attributes: onerror twice + onerror inside svg animate', () => {
    const html = renderMarkdown(
      '<img src=x onerror="alert(1)" onerror="alert(2)">' +
        '<svg><animate onbegin="alert(3)" attributeName="x" dur="1s"></animate></svg>'
    );
    assertNeutralized(html);
  });

  it('legacy tags: <isindex action=javascript:…>, <frameset><frame src=javascript:…>', () => {
    const html = renderMarkdown(
      '<isindex action="javascript:alert(1)" type=image>' +
        '<frameset><frame src="javascript:alert(1)"></frameset>'
    );
    assertNeutralized(html);
  });
});

describe('adversarial vectors — URL schemes', () => {
  it('<a href="JaVaScRiPt:alert(1)"> — case-mangled scheme stripped', () => {
    const html = renderMarkdown('<a href="JaVaScRiPt:alert(1)">x</a>');
    assertNeutralized(html);
  });

  it('<a href="jav&#x09;ascript:alert(1)"> — tab-entity obfuscation stripped', () => {
    const html = renderMarkdown('<a href="jav&#x09;ascript:alert(1)">x</a>');
    assertNeutralized(html);
  });

  it('<a href="jav&#x0A;ascript:alert(1)"> — newline-entity obfuscation stripped', () => {
    const html = renderMarkdown('<a href="jav&#x0A;ascript:alert(1)">x</a>');
    assertNeutralized(html);
  });

  it('<a href=" java&#x09;script:alert(1)"> — leading space + tab entity', () => {
    const html = renderMarkdown('<a href=" java&#x09;script:alert(1)">x</a>');
    assertNeutralized(html);
  });

  it('<a href="java\nscript:alert(1)"> — literal newline inside the attribute', () => {
    const html = renderMarkdown('<a href="java\nscript:alert(1)">x</a>');
    assertNeutralized(html);
  });

  it('<a href="&#106;avascript:alert(1)"> — fully entity-encoded scheme char', () => {
    const html = renderMarkdown('<a href="&#106;avascript:alert(1)">x</a>');
    assertNeutralized(html);
  });

  it('<a href="javascript&colon;alert(1)"> — entity-encoded colon', () => {
    const html = renderMarkdown('<a href="javascript&colon;alert(1)">x</a>');
    assertNeutralized(html);
  });

  it('<a href="vbscript:msgbox(1)"> — vbscript: stripped', () => {
    const html = renderMarkdown('<a href="vbscript:msgbox(1)">x</a>');
    assertNeutralized(html);
  });

  it('data: URLs blocked on every vector — including data:image (deliberate)', () => {
    const a = renderMarkdown('<a href="data:text/html,<script>alert(1)</script>">x</a>');
    const img = renderMarkdown('<img src="data:image/png;base64,iVBORw0KGgo=">');
    const video = renderMarkdown('<video poster="data:text/html,<script>alert(1)</script>"></video>');
    assertNeutralized(a);
    assertNeutralized(img);
    assertNeutralized(video);
    expect(img).not.toContain('data:');
  });

  it('markdown link syntax with javascript: URL (marked passes href through)', () => {
    const html = renderMarkdown('[click](javascript:alert(1))');
    assertNeutralized(html);
  });

  it('markdown image syntax with data: URL', () => {
    const html = renderMarkdown('![img](data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==)');
    assertNeutralized(html);
  });

  it('<img srcset="javascript:…"> — srcset neutralized too', () => {
    const html = renderMarkdown('<img srcset="javascript:alert(1) 1x" src="ok.png">');
    assertNeutralized(html);
  });
});

describe('adversarial vectors — mixed markdown + raw HTML (marked passthrough)', () => {
  it('full payload soup in one statement body — every vector neutralized', () => {
    const source = [
      '# Title',
      '',
      'Normal **text** then:',
      '',
      '<img src=x onerror=alert(1)>',
      '<a href="JaVaScRiPt:alert(1)">click</a>',
      '<a href="jav&#x09;ascript:alert(2)">click2</a>',
      '<svg><script>alert(3)</script></svg>',
      '<template><script>alert(4)</script></template>',
      '<math><mtext><table><mglyph><style><!--</style><img src=x onerror=alert(5)>',
      '[bad](javascript:alert(6))',
      '![bad](data:text/html,<script>alert(7)</script>)',
      '',
      'Tail paragraph.'
    ].join('\n');
    const html = renderMarkdown(source);
    assertNeutralized(html);
    // Legitimate content BEFORE the pathological raw-HTML run survives.
    expect(html).toContain('<h1>Title</h1>');
    expect(html).toContain('<strong>text</strong>');
  });

  it('unclosed foreign-content markup drops trailing content — fail-safe, documented', () => {
    // Known behavior (verified during the Phase 13 review): with an UNCLOSED
    // `<math><mtext><table><mglyph><style>` payload, the HTML parser nests
    // all following markup inside the MathML root; DOMPurify then removes
    // that root WITH its children, so content after the payload in the same
    // block is silently dropped. This is fail-safe (content disappears,
    // nothing executes) and only triggers on pathological unclosed foreign
    // content — closed <svg>/<math> embeds keep following content intact
    // (see positive controls). Marked's raw-HTML-block passthrough is what
    // lets the payload span lines; standard CommonMark renderers behave the
    // same. Phase 14/15: no action needed beyond awareness.
    const html = renderMarkdown(
      '<math><mtext><table><mglyph><style><!--</style><img src=x onerror=alert(1)>\n\nTail paragraph.\n'
    );
    assertNeutralized(html);
    expect(html).not.toContain('Tail paragraph.'); // dropped, never rendered
    expect(html).not.toContain('<math');
    expect(html).not.toContain('onerror');
  });

  it('table cells carry raw HTML payloads (GFM passthrough)', () => {
    const source = '| a | b |\n|---|---|\n| <img src=x onerror=alert(1)> | [x](javascript:alert(2)) |';
    const html = renderMarkdown(source);
    assertNeutralized(html);
    expect(html).toContain('<table>');
  });
});

describe('positive controls — legitimate content must survive', () => {
  it('https images keep their src; https links keep href + rel + target', () => {
    const html = renderMarkdown('![logo](https://example.com/a.png) [site](https://example.com)');
    expect(html).toContain('src="https://example.com/a.png"');
    expect(html).toContain('href="https://example.com"');
    expect(html).toContain('rel="noopener noreferrer"');
    expect(html).toContain('target="_blank"');
  });

  it('mailto: links survive (not script-capable)', () => {
    const html = renderMarkdown('[mail](mailto:hi@example.com)');
    expect(html).toContain('mailto:hi@example.com');
  });

  it('protocol-relative URLs survive (navigable, not scriptable)', () => {
    const html = renderMarkdown('[cdn](//cdn.example.com/lib.js)');
    expect(html).toContain('href="//cdn.example.com/lib.js"');
  });

  it('fenced code keeps its text verbatim (incl. innocuous <script>-looking text)', () => {
    const html = renderMarkdown('```\nconst s = "<script>";\n```');
    expect(html).toContain('&lt;script&gt;');
    expect(html).not.toMatch(/<\s*script/i);
  });

  it('closed inline SVG/MathML embeds are removed but do NOT swallow following content', () => {
    const html = renderMarkdown(
      '<svg width="10" height="10"><circle cx="5" cy="5" r="4"/></svg>\n\nAfter text.\n'
    );
    assertNeutralized(html);
    expect(html).toContain('After text.');
  });
});