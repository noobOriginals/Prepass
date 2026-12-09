<script lang="ts">
  // DiscussionThread (Phase 27) — the per-statement discussion section on the
  // statement page. A NEW component (the Phase 27 decision — documented): the
  // Phase 24 CommentThread is request-scoped, flat, and badge-driven; the
  // discussion is statement-scoped, TWO-LEVEL threaded, paginated, and has
  // the report/flag flow — different enough that generalizing CommentThread
  // would entangle two contracts. The markdown/soft-delete PATTERNS are
  // reused (same kit, tokens, themes, "[deleted]" placeholder).
  //
  // TWO-LEVEL threading: top-level comments + their replies (a reply never
  // carries replies — the API enforces the depth rule; the UI simply offers
  // "Reply" on top-level comments only). Bodies are MARKDOWN rendered through
  // the Phase 13 sanitized Markdown component — the renderer is the XSS
  // boundary; this component never touches raw HTML (no {@html} of its own).
  // Soft-deleted comments render as a "[deleted]" placeholder (the API
  // retracts the body with the deletion) — they stay in the thread (the
  // conversation's shape), including replies under a deleted top-level.
  //
  // Visibility (the API enforces; the page gates): the discussion renders
  // wherever the statement is visible (published+open → everyone; closed →
  // owner only). Anonymous callers READ (public surface) and get the sign-in
  // prompt; a closed statement's owner sees it read-only (the API 409s new
  // posts). `canPost` is the page's decision (signed in + statement open).
  //
  // Reporting: every live comment carries a "Report" affordance (not the
  // author's own — the API 400s self-reports) opening the reason modal; the
  // reports land in the moderator/admin queue (/admin → Comment reports).
  //
  // Pagination: the kit Pagination over the TOP-LEVEL comments (chronological
  // — page 1 is the start of the conversation); replies ride their parent.
  // After posting, the view jumps to the last page (the new comment lands at
  // the end of the thread) so the author sees it.
  //
  // Kit + tokens + both themes; mobile-responsive (wrapping rows, indented
  // replies, full-width boxes).
  import { untrack } from 'svelte';
  import { api, ApiError } from '#lib/api';
  import Markdown from '#lib/components/Markdown.svelte';
  import { Alert, Badge, Button, Modal, Pagination, Textarea } from '#lib/components/ui';
  import type { DiscussionComment, DiscussionThreadItem, Page } from '#lib/types';

  let {
    slug,
    viewerId = null,
    canModerate = false,
    canPost = false
  }: {
    /** The statement slug (the thread is statement-scoped). */
    slug: string;
    /** The viewer's user id (null = anonymous — read-only + sign-in prompt). */
    viewerId?: string | null;
    /** Moderators/admins may soft-delete any comment (the API enforces the
     *  rule); everyone else only their own. */
    canModerate?: boolean;
    /** Whether the viewer may post (signed in + the statement is open). */
    canPost?: boolean;
  } = $props();

  const MAX_BODY = 10_000; // the API cap (migration 0014) — mirrored client-side
  const MAX_REASON = 2_000; // the report-reason cap (migration 0014)

  let data = $state<Page<DiscussionThreadItem> | null>(null);
  let page = $state(1);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let notice = $state<string | null>(null);
  let actionError = $state<string | null>(null);
  /** The statement's visibility changed under us (e.g. a takedown between
   *  the page load and the thread load) — a graceful note, not a red error. */
  let unavailable = $state(false);

  // Top-level post box.
  let draft = $state('');
  let posting = $state(false);
  let postError = $state<string | null>(null);

  // Reply box — one at a time (the id of the top-level comment being replied
  // to; null = none open).
  let replyTarget = $state<string | null>(null);
  let replyDraft = $state('');
  let replyPosting = $state(false);
  let replyError = $state<string | null>(null);

  // Soft-delete (per comment).
  let deletingId = $state<string | null>(null);

  // Report modal.
  let reportOpen = $state(false);
  let reportTarget = $state<DiscussionComment | null>(null);
  let reportReason = $state('');
  let reportBusy = $state(false);
  let reportError = $state<string | null>(null);

  const items = $derived(data?.items ?? []);
  const total = $derived(data?.total ?? 0);
  const perPage = $derived(data?.per_page ?? 20);
  const pageCount = $derived(Math.max(1, Math.ceil(total / perPage)));
  const draftTooLong = $derived(draft.length > MAX_BODY);
  const replyTooLong = $derived(replyDraft.length > MAX_BODY);
  const reasonTooLong = $derived(reportReason.length > MAX_REASON);

  async function load() {
    loading = true;
    notice = null;
    try {
      data = await api<Page<DiscussionThreadItem>>(
        `/statements/${slug}/comments?page=${page}`
      );
      error = null;
      unavailable = false;
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        // The statement is no longer visible to this caller (a takedown or
        // unpublish raced the page load) — degrade gracefully.
        data = null;
        error = null;
        unavailable = true;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load the discussion';
      }
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    // (Re)load when the statement changes (and once on mount). `page` is
    // reset explicitly and load() runs UNTRACKED so pagination changes do
    // not re-run this effect (onPageChange calls load() itself).
    void slug;
    page = 1;
    replyTarget = null;
    untrack(() => {
      void load();
    });
  });

  function onPageChange() {
    void load();
  }

  function canDelete(c: DiscussionComment): boolean {
    return canModerate || (viewerId !== null && c.author_id === viewerId);
  }

  async function post() {
    if (posting || draft.trim() === '' || draftTooLong) return;
    posting = true;
    postError = null;
    try {
      await api(`/statements/${slug}/comments`, {
        method: 'POST',
        body: { body: draft }
      });
      draft = '';
      // The new comment lands at the END of the chronological thread — jump
      // to the last page so the author sees it.
      page = Math.max(1, Math.ceil((total + 1) / perPage));
      await load();
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        // The statement's visibility changed under the viewer (e.g. an
        // unpublish raced the page load) — reload the thread, which flips the
        // section to the unavailable state (no post box that 404s on submit —
        // the reviewer's round-1 finding 2). The draft goes with the post box
        // (the discussion is no longer available to this caller).
        draft = '';
        await load();
      } else {
        postError = e instanceof Error ? e.message : 'Failed to post the comment';
      }
    } finally {
      posting = false;
    }
  }

  function startReply(c: DiscussionComment) {
    replyTarget = c.id;
    replyDraft = '';
    replyError = null;
  }

  function cancelReply() {
    replyTarget = null;
    replyDraft = '';
    replyError = null;
  }

  async function postReply() {
    if (!replyTarget || replyPosting || replyDraft.trim() === '' || replyTooLong) return;
    replyPosting = true;
    replyError = null;
    try {
      await api(`/statements/${slug}/comments`, {
        method: 'POST',
        body: { body: replyDraft, parent_id: replyTarget }
      });
      cancelReply();
      // Stay on the current page — the reply lands under its (visible) parent.
      await load();
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        // The statement's visibility changed under the viewer — reload the
        // thread (→ the unavailable state; no post box that 404s on submit —
        // the reviewer's round-1 finding 2).
        cancelReply();
        await load();
      } else {
        replyError = e instanceof Error ? e.message : 'Failed to post the reply';
      }
    } finally {
      replyPosting = false;
    }
  }

  async function remove(c: DiscussionComment) {
    if (!confirm('Delete this comment? It will show as "[deleted]".')) return;
    deletingId = c.id;
    actionError = null;
    try {
      await api(`/statements/${slug}/comments/${c.id}`, { method: 'DELETE' });
      await load();
    } catch (e) {
      actionError = e instanceof Error ? e.message : 'Failed to delete the comment';
    } finally {
      deletingId = null;
    }
  }

  function openReport(c: DiscussionComment) {
    reportTarget = c;
    reportReason = '';
    reportError = null;
    reportOpen = true;
  }

  async function submitReport() {
    if (!reportTarget || reportBusy || reportReason.trim() === '' || reasonTooLong) return;
    reportBusy = true;
    reportError = null;
    try {
      await api(`/statements/${slug}/comments/${reportTarget.id}/report`, {
        method: 'POST',
        body: { reason: reportReason }
      });
      reportOpen = false;
      notice = 'Report submitted — a moderator will review it.';
    } catch (e) {
      reportError = e instanceof Error ? e.message : 'Failed to submit the report';
    } finally {
      reportBusy = false;
    }
  }

  function formatWhen(iso: string): string {
    return new Date(iso).toLocaleString();
  }
</script>

<!-- Root class for e2e/UI scoping (the Phase 23/24 convention). -->
<div class="discussion-thread">
  <div class="thread-head">
    <h2>Discussion</h2>
    {#if data}
      <Badge tone="neutral">{total} comment{total === 1 ? '' : 's'}</Badge>
    {/if}
  </div>

  {#if notice}
    <Alert tone="success">{notice}</Alert>
  {/if}
  {#if error}
    <Alert tone="danger">{error}</Alert>
  {/if}
  {#if actionError}
    <Alert tone="danger">{actionError}</Alert>
  {/if}

  {#if loading}
    <p class="muted thread-note" role="status">Loading discussion…</p>
  {:else if unavailable}
    <p class="muted thread-note">This discussion is no longer available.</p>
  {:else}
    {#if items.length === 0}
      <p class="muted thread-note">No comments yet — start the discussion.</p>
    {:else}
      {#snippet commentCard(c: DiscussionComment, isReply: boolean)}
        <div class="comment" class:comment--deleted={c.body === null}>
          <div class="comment-head">
            <strong class="comment-author">{c.author_handle}</strong>
            <span class="muted comment-when">{formatWhen(c.created_at)}</span>
            {#if c.body !== null}
              <span class="comment-actions">
                {#if !isReply && canPost}
                  <Button
                    variant="ghost"
                    size="sm"
                    onclick={() => startReply(c)}
                  >
                    Reply
                  </Button>
                {/if}
                {#if viewerId !== null && c.author_id !== viewerId}
                  <Button
                    variant="ghost"
                    size="sm"
                    onclick={() => openReport(c)}
                  >
                    Report
                  </Button>
                {/if}
                {#if canDelete(c)}
                  <Button
                    variant="ghost"
                    size="sm"
                    disabled={deletingId === c.id}
                    aria-label="Delete the comment by {c.author_handle}"
                    onclick={() => remove(c)}
                  >
                    {deletingId === c.id ? 'Deleting…' : 'Delete'}
                  </Button>
                {/if}
              </span>
            {/if}
          </div>
          {#if c.body === null}
            <!-- Soft-deleted: the API retracted the body; the placeholder
                 keeps the conversation's shape. -->
            <p class="muted deleted-note">
              [deleted]{c.deleted_by_handle ? ` by ${c.deleted_by_handle}` : ''}
            </p>
          {:else}
            <!-- SAFETY: markdown through the Phase 13 sanitized renderer —
                 the XSS boundary. No raw-HTML path in this component. -->
            <Markdown source={c.body} />
          {/if}
          {#if !isReply && replyTarget === c.id}
            <div class="reply-box">
              <Textarea
                bind:value={replyDraft}
                label="Reply (markdown supported)"
                rows={2}
                placeholder="Write a reply…"
                disabled={replyPosting}
              />
              {#if replyTooLong}
                <p class="muted post-hint post-hint--over">
                  {replyDraft.length.toLocaleString()} / {MAX_BODY.toLocaleString()} characters — too long.
                </p>
              {:else if replyDraft.length > MAX_BODY - 500}
                <p class="muted post-hint">
                  {replyDraft.length.toLocaleString()} / {MAX_BODY.toLocaleString()} characters
                </p>
              {/if}
              {#if replyError}
                <Alert tone="danger">{replyError}</Alert>
              {/if}
              <div class="reply-actions">
                <Button variant="secondary" size="sm" disabled={replyPosting} onclick={cancelReply}>
                  Cancel
                </Button>
                <Button
                  size="sm"
                  disabled={replyPosting || replyDraft.trim() === '' || replyTooLong}
                  onclick={postReply}
                >
                  {replyPosting ? 'Posting…' : 'Post reply'}
                </Button>
              </div>
            </div>
          {/if}
        </div>
      {/snippet}

      <ul class="thread-list">
        {#each items as item (item.comment.id)}
          <li class="thread-item">
            {@render commentCard(item.comment, false)}
            {#if item.replies.length > 0}
              <ul class="reply-list">
                {#each item.replies as r (r.id)}
                  <li>{@render commentCard(r, true)}</li>
                {/each}
              </ul>
            {/if}
          </li>
        {/each}
      </ul>

      {#if pageCount > 1}
        <Pagination bind:page pageCount={pageCount} onchange={onPageChange} label="Discussion pages" />
      {/if}
    {/if}
  {/if}

  {#if unavailable}
    <!-- No post box when the thread 404'd: the statement's visibility
         changed under the viewer (e.g. an unpublish/takedown raced the page
         load), so the note above is the whole story — a post box here would
         404 on submit (the reviewer's round-1 finding 2). -->
  {:else if canPost}
    <div class="post-box">
      <Textarea
        bind:value={draft}
        label="Comment (markdown supported)"
        rows={3}
        placeholder="Join the discussion…"
        disabled={posting}
      />
      {#if draftTooLong}
        <p class="muted post-hint post-hint--over">
          {draft.length.toLocaleString()} / {MAX_BODY.toLocaleString()} characters — too long.
        </p>
      {:else if draft.length > MAX_BODY - 500}
        <p class="muted post-hint">
          {draft.length.toLocaleString()} / {MAX_BODY.toLocaleString()} characters
        </p>
      {/if}
      {#if postError}
        <Alert tone="danger">{postError}</Alert>
      {/if}
      <div class="post-actions">
        <Button
          disabled={posting || draft.trim() === '' || draftTooLong}
          onclick={post}
        >
          {posting ? 'Posting…' : 'Post comment'}
        </Button>
      </div>
    </div>
  {:else if viewerId === null}
    <p class="muted thread-note">
      <a href="/login?mode=login">Sign in</a> to join the discussion.
    </p>
  {:else}
    <p class="muted thread-note">This statement is closed — the discussion is read-only.</p>
  {/if}
</div>

<Modal bind:open={reportOpen} title="Report comment">
  {#if reportTarget}
    <p class="muted modal-intro">
      Tell the moderators why this comment by <strong>{reportTarget.author_handle}</strong>
      should be reviewed. Reports go to the moderation queue — a moderator will
      resolve (remove the comment) or dismiss (keep it) them.
    </p>
    <Textarea
      bind:value={reportReason}
      label="Reason (required)"
      rows={3}
      placeholder="e.g. spam, abuse, off-topic…"
      disabled={reportBusy}
    />
    {#if reasonTooLong}
      <p class="muted post-hint post-hint--over">
        {reportReason.length.toLocaleString()} / {MAX_REASON.toLocaleString()} characters — too long.
      </p>
    {/if}
    {#if reportError}
      <Alert tone="danger">{reportError}</Alert>
    {/if}
    <div class="modal-actions">
      <Button variant="secondary" disabled={reportBusy} onclick={() => { reportOpen = false; }}>
        Cancel
      </Button>
      <Button
        variant="danger"
        disabled={reportBusy || reportReason.trim() === '' || reasonTooLong}
        onclick={submitReport}
      >
        {reportBusy ? 'Submitting…' : 'Submit report'}
      </Button>
    </div>
  {/if}
</Modal>

<style>
  /* The root carries no styles of its own: the component renders inside the
     statement page's Card (the .stmt-card wrapper provides the vertical
     rhythm — the h2 sits at the Card's top edge like every other section). */
  .thread-head {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .thread-head h2 {
    margin: 0;
  }
  .thread-note {
    margin: var(--space-2) 0 0;
    font-size: 0.87rem;
  }
  .thread-list {
    list-style: none;
    margin: var(--space-3) 0 0;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .thread-item {
    display: grid;
    gap: var(--space-2);
  }
  /* Two-level threading: replies are indented under their parent (the depth
     is fixed — a reply never carries replies). */
  .reply-list {
    list-style: none;
    margin: 0 0 0 var(--space-4);
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .comment {
    border: 1px solid var(--color-border);
    border-radius: var(--radius-lg);
    background: var(--color-surface-sunken);
    padding: var(--space-2) var(--space-3);
  }
  .comment--deleted {
    opacity: 0.75;
  }
  .comment-head {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .comment-author {
    font-size: var(--text-sm);
  }
  .comment-when {
    font-size: var(--text-2xs);
  }
  .comment-actions {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: var(--space-1);
    flex-wrap: wrap;
  }
  .deleted-note {
    margin: var(--space-1) 0 0;
    font-size: var(--text-sm);
    font-style: italic;
  }
  .comment :global(.markdown) {
    font-size: var(--text-sm);
    margin-top: var(--space-1);
  }
  .reply-box {
    margin-top: var(--space-2);
    border-top: 1px solid var(--color-border);
    padding-top: var(--space-2);
  }
  .reply-actions {
    margin-top: var(--space-2);
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  .post-box {
    margin-top: var(--space-3);
  }
  .post-hint {
    margin: 4px 0 0;
    font-size: var(--text-2xs);
  }
  .post-hint--over {
    color: var(--color-danger-text);
  }
  .post-actions {
    margin-top: var(--space-2);
    display: flex;
    justify-content: flex-end;
  }
  .modal-intro {
    margin: 0 0 var(--space-3);
    font-size: var(--text-sm);
  }
  .modal-actions {
    margin-top: var(--space-3);
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  @media (max-width: 480px) {
    .comment-head {
      gap: var(--space-1);
    }
    .comment-actions {
      margin-left: 0;
      width: 100%;
    }
    .reply-list {
      margin-left: var(--space-2);
    }
    .post-actions :global(.pp-button),
    .reply-actions :global(.pp-button) {
      width: 100%;
    }
    .modal-actions {
      flex-direction: column-reverse;
    }
    .modal-actions :global(.pp-button) {
      width: 100%;
    }
  }
</style>