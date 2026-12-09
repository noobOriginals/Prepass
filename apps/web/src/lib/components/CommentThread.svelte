<script lang="ts">
  // CommentThread (Phase 24) — the curation request's comment thread, shared
  // by BOTH sides: the curator/admin review page and the author's
  // CurationPanel (the two-way "communicative curation" conversation).
  //
  // FLAT LIST per request (the Phase 24 threading decision — the API's
  // parent_id column is reserved, not exposed). Bodies are MARKDOWN rendered
  // through the Phase 13 sanitized Markdown component — the renderer is the
  // XSS boundary; this component never touches raw HTML (no {@html} of its
  // own). Soft-deleted comments render as a "[deleted]" placeholder (the API
  // retracts the body with the deletion).
  //
  // Badge mechanism (Phase 24, kept simple — no email): the comment COUNT
  // rides the request DTO (comment_count); the "new" state comes from the
  // list endpoint's new_comment_count (comments created after THIS viewer's
  // last thread view, excluding their own). Opening the thread marks it seen
  // (the seen POST fires after the list renders, so the "N new" indicator
  // stays visible for this visit and clears on the next one).
  //
  // Kit + tokens + both themes; mobile-responsive (wrapping rows, full-width
  // post box).
  import { onMount } from 'svelte';
  import { api, ApiError } from '#lib/api';
  import Markdown from '#lib/components/Markdown.svelte';
  import { Alert, Badge, Button, Textarea } from '#lib/components/ui';
  import type { CurationCommentList } from '#lib/types';

  let {
    requestId,
    viewerId,
    canModerate = false,
    onPosted
  }: {
    requestId: string;
    viewerId: string;
    /** Curators/admins may soft-delete any comment in the thread (the API
     *  enforces the rule); everyone else only their own. */
    canModerate?: boolean;
    /** Called after a successful post (the author panel refreshes its
     *  request list so the badge count follows). */
    onPosted?: () => void;
  } = $props();

  const MAX_BODY = 10_000; // the API cap (migration 0011) — mirrored client-side

  let data = $state<CurationCommentList | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let draft = $state('');
  let posting = $state(false);
  let postError = $state<string | null>(null);
  let deletingId = $state<string | null>(null);
  let seenMarked = false;

  const comments = $derived(data?.comments ?? []);
  const newCount = $derived(data?.new_comment_count ?? 0);
  const draftTooLong = $derived(draft.length > MAX_BODY);

  async function load() {
    try {
      data = await api<CurationCommentList>(`/curation/requests/${requestId}/comments`);
      error = null;
      // Mark seen AFTER the list rendered — the "N new" indicator above stays
      // visible for this visit; the seen state is for the next one.
      if (!seenMarked) {
        seenMarked = true;
        try {
          await api(`/curation/requests/${requestId}/comments/seen`, { method: 'POST' });
        } catch {
          // A failed seen-mark only delays the badge clearing — never block
          // the thread on it.
        }
      }
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load comments';
    } finally {
      loading = false;
    }
  }

  onMount(load);

  async function post() {
    if (posting || draft.trim() === '' || draftTooLong) return;
    posting = true;
    postError = null;
    try {
      await api(`/curation/requests/${requestId}/comments`, {
        method: 'POST',
        body: { body: draft }
      });
      draft = '';
      await load();
      onPosted?.();
    } catch (e) {
      postError = e instanceof Error ? e.message : 'Failed to post the comment';
    } finally {
      posting = false;
    }
  }

  function canDelete(authorId: string): boolean {
    return canModerate || authorId === viewerId;
  }

  async function remove(commentId: string) {
    if (!confirm('Delete this comment? It will show as "[deleted]".')) return;
    deletingId = commentId;
    try {
      await api(`/curation/requests/${requestId}/comments/${commentId}`, { method: 'DELETE' });
      await load();
      onPosted?.();
    } catch (e) {
      postError = e instanceof Error ? e.message : 'Failed to delete the comment';
    } finally {
      deletingId = null;
    }
  }

  function formatWhen(iso: string): string {
    return new Date(iso).toLocaleString();
  }
</script>

<!-- Root class for e2e/UI scoping (the Phase 23 panel convention). -->
<div class="comment-thread">
  <div class="thread-head">
    <h2>Comments</h2>
    {#if data}
      <Badge tone="neutral">{comments.length} comment{comments.length === 1 ? '' : 's'}</Badge>
      {#if newCount > 0}
        <Badge tone="info">{newCount} new</Badge>
      {/if}
    {/if}
  </div>

  {#if error}
    <Alert tone="danger">{error}</Alert>
  {/if}

  {#if loading}
    <p class="muted thread-note">Loading comments…</p>
  {:else if comments.length === 0}
    <p class="muted thread-note">
      No comments yet — ask the other side a question, or leave review feedback.
    </p>
  {:else}
    <ul class="thread-list">
      {#each comments as c (c.id)}
        <li class="comment" class:comment--deleted={c.body === null}>
          <div class="comment-head">
            <strong class="comment-author">{c.author_handle}</strong>
            <span class="muted comment-when">{formatWhen(c.created_at)}</span>
            {#if c.body !== null && canDelete(c.author_id)}
              <Button
                variant="ghost"
                size="sm"
                disabled={deletingId === c.id}
                aria-label="Delete the comment by {c.author_handle}"
                onclick={() => remove(c.id)}
              >
                {deletingId === c.id ? 'Deleting…' : 'Delete'}
              </Button>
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
        </li>
      {/each}
    </ul>
  {/if}

  <div class="post-box">
    <Textarea
      bind:value={draft}
      label="Comment (markdown supported)"
      rows={3}
      placeholder="Ask a question or leave feedback…"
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
</div>

<style>
  .comment-thread {
    margin-top: var(--space-3);
  }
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
  .comment-head :global(.pp-button) {
    margin-left: auto;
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
  @media (max-width: 480px) {
    .comment-head {
      gap: var(--space-1);
    }
    .post-actions :global(.pp-button) {
      width: 100%;
    }
  }
</style>