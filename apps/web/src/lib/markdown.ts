// Markdown rendering + sanitization (Phase 13 shared infrastructure).
//
// Pipeline: `marked` (markdown → HTML) → DOMPurify (HTML → safe HTML).
// The result of `renderMarkdown` is the ONLY thing that may be injected via
// {@html} (see components/Markdown.svelte) — never render marked output
// directly.
//
// Safety contract (what the DOMPurify configuration guarantees):
//  - <script>, <style>, <iframe>, <object>, <embed>, <form> and form
//    controls are stripped (FORBID_TAGS; DOMPurify's html profile already
//    excludes most of them — the list is explicit belt-and-braces).
//  - ALL on* event-handler attributes are stripped: DOMPurify's default
//    allow-list excludes them, and the uponSanitizeAttribute hook removes
//    anything starting with "on" as a second line of defense.
//  - javascript:, vbscript: and data: URLs are neutralized (the href/src
//    attribute is removed) by the same hook — marked passes raw HTML
//    through, so `[x](javascript:alert(1))` must be caught here.
//  - Links get rel="noopener noreferrer"; links whose href is absolute
//    (http(s):// or protocol-relative) additionally get target="_blank"
//    (external links open in a new tab; in-app/relative links stay in the
//    current one).
//  - No eval / new Function anywhere: marked and DOMPurify are pure
//    parsers/serializers, bundled into the app's own chunks — CSP-safe
//    under script-src 'self' + per-script hashes (Phase 10).
//
// DOMPurify instance: the package's default export self-initializes against
// the global `window` at import time. This app is a pure SPA (adapter-static
// fallback, no SSR/prerender) and the vitest suite runs under jsdom, so
// a window always exists when this module is imported.

import DOMPurify from 'dompurify';
import { marked } from 'marked';
import type { Config as DOMPurifyConfig } from 'dompurify';

// GFM on (tables, strikethrough, fenced code); no line-break collapsing.
// `async: false` keeps marked.parse synchronous (typed as string).
const MARKED_OPTIONS = { gfm: true, breaks: false, async: false } as const;

const PURIFY_CONFIG: DOMPurifyConfig = {
  USE_PROFILES: { html: true },
  FORBID_TAGS: [
    'script',
    'style',
    'iframe',
    'object',
    'embed',
    'form',
    'input',
    'button',
    'select',
    'textarea',
    'meta',
    'link',
    'base'
  ],
  // Needed so the afterSanitizeAttributes hook can add target="_blank".
  ADD_ATTR: ['target']
};

// URIs that must never survive sanitization (checked on URL-bearing
// attributes by the hook below).
const UNSAFE_URI = /^(?:javascript|vbscript|data):/i;
// Attributes that carry navigable/fetchable URLs.
const URI_ATTRS = new Set([
  'href',
  'src',
  'action',
  'formaction',
  'poster',
  'cite',
  'longdesc',
  'background',
  'xlink:href'
]);
// External-link test for the target="_blank" decision.
const ABSOLUTE_URI = /^(?:https?:)?\/\//i;

DOMPurify.addHook('uponSanitizeAttribute', (_node, hookEvent) => {
  // Strip every event-handler attribute (on*) — default behaviour already
  // excludes them; this makes the guarantee explicit and complete.
  if (/^on/i.test(hookEvent.attrName)) {
    hookEvent.keepAttr = false;
    return;
  }
  // Neutralize script-capable URL schemes (javascript:/vbscript:/data:) on
  // URL-bearing attributes only — e.g. title="data: x" stays harmless.
  if (URI_ATTRS.has(hookEvent.attrName) && UNSAFE_URI.test(hookEvent.attrValue)) {
    hookEvent.keepAttr = false;
  }
});

DOMPurify.addHook('afterSanitizeAttributes', (node) => {
  if (node.tagName !== 'A') return;
  node.setAttribute('rel', 'noopener noreferrer');
  const href = node.getAttribute('href') ?? '';
  if (ABSOLUTE_URI.test(href)) {
    node.setAttribute('target', '_blank');
  }
});

/**
 * Render markdown source to sanitized HTML, safe for {@html} injection.
 * See the module docs for the full safety contract.
 */
export function renderMarkdown(source: string): string {
  const rawHtml = marked.parse(source, MARKED_OPTIONS);
  return DOMPurify.sanitize(rawHtml, PURIFY_CONFIG);
}