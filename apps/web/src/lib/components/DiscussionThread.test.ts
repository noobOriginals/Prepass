// Phase 27 — DiscussionThread renders comment bodies through the Phase 13
// SANITIZED markdown renderer (the XSS boundary). These tests mount the
// component under jsdom with a stubbed fetch and pin the contract:
//
//   * a <script> in a comment body never reaches the DOM (and never runs);
//   * event-handler attributes (onerror=...) are stripped;
//   * javascript: URLs are stripped;
//   * legitimate markdown (bold/links) still renders;
//   * soft-deleted comments render the "[deleted]" placeholder;
//   * replies render NESTED under their parent (two-level threading);
//   * the report affordance opens the reason modal;
//   * the kit Pagination renders when the thread spans multiple pages.
//
// The component itself has NO {@html} of its own — every body goes through
// <Markdown> (renderMarkdown: marked + DOMPurify); this test proves the
// wiring, not just the renderer (markdown.test.ts pins the renderer).
import { mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import DiscussionThread from './DiscussionThread.svelte';

const SLUG = 'two-sums';
const STMT_ID = '11111111-1111-4111-8111-111111111111';
const TOP_ID = '22222222-2222-4222-8222-222222222222';
const REPLY_ID = '33333333-3333-4333-8333-333333333333';
const DELETED_REPLY_ID = '44444444-4444-4444-8444-444444444444';
const ME = '55555555-5555-4555-8555-555555555555';
const OTHER = '66666666-6666-4666-8666-666666666666';

const MALICIOUS_BODY =
  '<script>window.__pwned = 1<\/script>\n\n# Safe heading\n\n**bold** text and [a link](javascript:alert(1)) plus <img src=x onerror="window.__pwned = 2">';

function threadPayload() {
  return {
    items: [
      {
        comment: {
          id: TOP_ID,
          statement_id: STMT_ID,
          parent_id: null,
          author_id: OTHER,
          author_handle: 'other_user',
          body: MALICIOUS_BODY,
          created_at: '2026-12-09T12:00:00Z',
          deleted_at: null,
          deleted_by_handle: null
        },
        replies: [
          {
            id: REPLY_ID,
            statement_id: STMT_ID,
            parent_id: TOP_ID,
            author_id: ME,
            author_handle: 'me',
            body: 'a safe reply',
            created_at: '2026-12-09T12:01:00Z',
            deleted_at: null,
            deleted_by_handle: null
          },
          {
            id: DELETED_REPLY_ID,
            statement_id: STMT_ID,
            parent_id: TOP_ID,
            author_id: OTHER,
            author_handle: 'other_user',
            body: null, // soft-deleted — the API retracted the content
            created_at: '2026-12-09T12:02:00Z',
            deleted_at: '2026-12-09T12:03:00Z',
            deleted_by_handle: 'mod_user'
          }
        ]
      }
    ],
    page: 1,
    per_page: 20,
    // total > per_page so the kit Pagination renders (3 pages).
    total: 45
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

let mounted: unknown = null;
let fetchCalls: { url: string; method: string }[] = [];

async function mountThread(): Promise<HTMLElement> {
  fetchCalls = [];
  vi.stubGlobal('fetch', async (url: string, init?: RequestInit) => {
    fetchCalls.push({ url: String(url), method: init?.method ?? 'GET' });
    return jsonResponse(threadPayload());
  });

  const target = document.createElement('div');
  document.body.append(target);
  mounted = mount(DiscussionThread, {
    target,
    // The viewer is `me`; the top-level comment is OTHER's (so Report shows
    // and Delete does not), the first reply is the viewer's own (so Delete
    // shows and Report does not). canPost = true (the post box renders).
    props: { slug: SLUG, viewerId: ME, canModerate: false, canPost: true }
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

describe('DiscussionThread sanitized rendering (Phase 27)', () => {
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
    // The deleted reply keeps the conversation's shape (top + 2 replies).
    expect(target.querySelectorAll('.comment')).toHaveLength(3);
    expect(target.textContent).toContain('by mod_user');
  });

  it('renders replies nested under their parent (two-level threading)', async () => {
    const target = await mountThread();
    // One top-level thread item with a nested reply list.
    const threadItems = target.querySelectorAll('.thread-item');
    expect(threadItems).toHaveLength(1);
    const replyList = threadItems[0].querySelector('.reply-list');
    expect(replyList).not.toBe(null);
    expect(replyList?.querySelectorAll('.comment')).toHaveLength(2);
    expect(target.textContent).toContain('a safe reply');
  });

  it('renders the kit Pagination when the thread spans multiple pages', async () => {
    const target = await mountThread();
    // total=45, per_page=20 → 3 pages → the Pagination nav renders.
    expect(target.querySelector('.pp-pagination')).not.toBe(null);
    // The thread fetched the first page of the statement's comments.
    expect(fetchCalls.some((c) => c.url.includes(`/statements/${SLUG}/comments`))).toBe(true);
  });

  it('opens the report modal from a comment\'s Report affordance', async () => {
    const target = await mountThread();
    // The top-level comment is OTHER's (viewer is `me`) → a Report button.
    const buttons = Array.from(target.querySelectorAll('button'));
    const report = buttons.find((b) => b.textContent?.trim() === 'Report');
    expect(report, 'the Report affordance renders for a non-own comment').not.toBeUndefined();
    report?.click();
    await vi.waitFor(() => {
      expect(target.querySelector('[role="dialog"]')).not.toBe(null);
    });
    const dialog = target.querySelector('[role="dialog"]');
    expect(dialog?.textContent).toContain('Report comment');
    // The reason textarea is present (required).
    expect(dialog?.querySelector('textarea')).not.toBe(null);
  });

  it('offers the post box to a signed-in caller (canPost)', async () => {
    const target = await mountThread();
    expect(target.textContent).toContain('Comment (markdown supported)');
    const postButton = Array.from(target.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('Post comment')
    );
    expect(postButton).not.toBeUndefined();
  });

  it('renders NO post box when the thread 404s (the statement is no longer visible)', async () => {
    // The reviewer's round-1 finding 2: a draft-owner (or a stale page whose
    // statement was unpublished) must never see a post box that 404s on
    // submit. When the thread GET 404s, the section degrades to the graceful
    // note with NO post box.
    fetchCalls = [];
    vi.stubGlobal('fetch', async (url: string, init?: RequestInit) => {
      fetchCalls.push({ url: String(url), method: init?.method ?? 'GET' });
      return {
        ok: false,
        status: 404,
        text: async () =>
          JSON.stringify({ error: { code: 'not_found', message: 'statement not found' } })
      };
    });

    const target = document.createElement('div');
    document.body.append(target);
    mounted = mount(DiscussionThread, {
      target,
      // canPost = true — the gate must STILL suppress the post box when the
      // thread 404s (the visibility changed under the viewer).
      props: { slug: SLUG, viewerId: ME, canModerate: false, canPost: true }
    });
    await vi.waitFor(() => {
      expect(target.textContent).toContain('no longer available');
    });
    // The graceful note renders ...
    expect(target.textContent).toContain('This discussion is no longer available.');
    // ...and there is NO post box (no textarea, no Post comment button).
    expect(target.textContent).not.toContain('Comment (markdown supported)');
    const postButton = Array.from(target.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('Post comment')
    );
    expect(postButton).toBeUndefined();
    expect(target.querySelector('textarea')).toBe(null);
  });
});