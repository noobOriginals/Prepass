// Phase 24 — CommentThread renders comment bodies through the Phase 13
// SANITIZED markdown renderer (the XSS boundary). These tests mount the
// component under jsdom with a stubbed fetch and pin the contract:
//
//   * a <script> in a comment body never reaches the DOM (and never runs);
//   * event-handler attributes (onerror=...) are stripped;
//   * javascript: URLs are stripped;
//   * legitimate markdown (bold/links) still renders;
//   * soft-deleted comments render the "[deleted]" placeholder;
//   * the badge mechanism fires the seen-mark POST after the list loads.
//
// The component itself has NO {@html} of its own — every body goes through
// <Markdown> (renderMarkdown: marked + DOMPurify); this test proves the
// wiring, not just the renderer (markdown.test.ts pins the renderer).
import { mount, tick, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import CommentThread from './CommentThread.svelte';

const REQUEST_ID = '11111111-1111-4111-8111-111111111111';
const COMMENT_ID = '22222222-2222-4222-8222-222222222222';

let mounted: unknown = null;
let fetchCalls: { url: string; method: string }[] = [];

const MALICIOUS_BODY =
  '<script>window.__pwned = 1<\/script>\n\n# Safe heading\n\n**bold** text and [a link](javascript:alert(1)) plus <img src=x onerror="window.__pwned = 2">';

function commentsPayload() {
  return {
    comments: [
      {
        id: COMMENT_ID,
        request_id: REQUEST_ID,
        author_id: '33333333-3333-4333-8333-333333333333',
        author_handle: 'curator_one',
        body: MALICIOUS_BODY,
        created_at: '2026-12-09T12:00:00Z',
        deleted_at: null,
        deleted_by_handle: null
      },
      {
        id: '44444444-4444-4444-8444-444444444444',
        request_id: REQUEST_ID,
        author_id: '33333333-3333-4333-8333-333333333333',
        author_handle: 'curator_one',
        body: null, // soft-deleted — the API retracts the content
        created_at: '2026-12-09T12:01:00Z',
        deleted_at: '2026-12-09T12:02:00Z',
        deleted_by_handle: 'curator_one'
      }
    ],
    new_comment_count: 1
  };
}

/** A Response-like stub — the api client reads ok/status/text() only. */
function jsonResponse(body: unknown) {
  const text = JSON.stringify(body);
  return {
    ok: true,
    status: 200,
    text: async () => text
  };
}

async function mountThread(): Promise<HTMLElement> {
  fetchCalls = [];
  vi.stubGlobal('fetch', async (url: string, init?: RequestInit) => {
    fetchCalls.push({ url: String(url), method: init?.method ?? 'GET' });
    return jsonResponse(commentsPayload());
  });

  const target = document.createElement('div');
  document.body.append(target);
  mounted = mount(CommentThread, {
    target,
    props: { requestId: REQUEST_ID, viewerId: 'me', canModerate: false }
  });
  // The load is async (fetch → text → parse → state → render); wait for the
  // first comment to actually land rather than counting ticks.
  await vi.waitFor(() => {
    expect(target.querySelector('.comment')).not.toBe(null);
  });
  return target;
}

afterEach(() => {
  if (mounted !== null) {
    unmount(mounted as Parameters<typeof unmount>[0]);
    mounted = null;
  }
  vi.unstubAllGlobals();
  document.body.innerHTML = '';
  delete (window as unknown as Record<string, unknown>).__pwned;
});

describe('CommentThread sanitized rendering (Phase 24)', () => {
  it('never puts a comment body\'s script into the DOM (or runs it)', async () => {
    const target = await mountThread();
    expect(target.querySelector('script')).toBe(null);
    expect((window as unknown as Record<string, unknown>).__pwned).toBeUndefined();
  });

  it('strips event-handler attributes and javascript: URLs, keeps safe markdown', async () => {
    const target = await mountThread();
    // The onerror vector is stripped (no img with the handler survives).
    const img = target.querySelector('img[onerror]');
    expect(img).toBe(null);
    // javascript: links are stripped/neutralized by the renderer.
    const jsLink = target.querySelector('a[href^="javascript:"]');
    expect(jsLink).toBe(null);
    // Legitimate markdown still renders through the sanitized pipeline.
    expect(target.querySelector('.markdown strong')?.textContent).toContain('bold');
    expect(target.querySelector('.markdown h1')?.textContent).toContain('Safe heading');
  });

  it('renders soft-deleted comments as a "[deleted]" placeholder', async () => {
    const target = await mountThread();
    expect(target.textContent).toContain('[deleted]');
    // The deleted row keeps the conversation's shape (two comments listed).
    expect(target.querySelectorAll('.comment')).toHaveLength(2);
  });

  it('shows the badge count + the viewer\'s "new" state, and marks the thread seen', async () => {
    const target = await mountThread();
    expect(target.textContent).toContain('2 comments');
    expect(target.textContent).toContain('1 new');
    // The badge mechanism: the seen-mark POST fires after the list loads.
    expect(
      fetchCalls.some(
        (c) => c.url.endsWith('/comments/seen') && c.method === 'POST'
      )
    ).toBe(true);
  });
});