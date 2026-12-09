<script lang="ts">
  // RevisionHistory (Phase 19). The author's "Revision history" view on the
  // statement edit page: the revision list (number, date, author, change
  // headline) with an expandable detail view — the server-computed change
  // summary rendered by RevisionDiffView (structured markdown diff +
  // subtask field-level changes + reference-solution diffs).
  //
  // The list endpoint is a plain array (revision counts are small — no
  // pagination). Detail fetches lazily on expand and is cached per revision.
  // `refresh` (a number) re-loads the list — the edit page bumps it after a
  // save so a new revision shows up immediately.
  import { api } from '#lib/api';
  import { Card, Skeleton, Alert } from '#lib/components/ui';
  import RevisionDiffView from '#lib/components/RevisionDiffView.svelte';
  import type { RevisionDetail, RevisionListItem } from '#lib/types';

  let { slug, refresh = 0 }: { slug: string; refresh?: number } = $props();

  let revisions = $state<RevisionListItem[] | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let expanded = $state<number | null>(null);
  let details = $state<Record<number, RevisionDetail>>({});
  let detailLoading = $state<number | null>(null);
  let detailError = $state<string | null>(null);

  async function load() {
    loading = true;
    error = null;
    try {
      revisions = await api<RevisionListItem[]>(`/author/statements/${slug}/revisions`);
      // A collapsed/loaded state survives refreshes; drop cached details
      // (the list changed under them).
      details = {};
      expanded = null;
      detailError = null;
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load revision history';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    // Re-run when `refresh` bumps (and once on mount).
    void refresh;
    void load();
  });

  async function toggle(n: number) {
    detailError = null;
    if (expanded === n) {
      expanded = null;
      return;
    }
    expanded = n;
    if (details[n]) return;
    detailLoading = n;
    try {
      const detail = await api<RevisionDetail>(`/author/statements/${slug}/revisions/${n}`);
      details[n] = detail;
    } catch (e) {
      detailError = e instanceof Error ? e.message : 'Failed to load the revision diff';
    } finally {
      detailLoading = null;
    }
  }

  function formatDateTime(iso: string): string {
    return new Date(iso).toLocaleString();
  }
</script>

<Card>
  <h2>Revision history</h2>
  <p class="muted history-note">
    Every save records a revision — the first save after creation diffs against the initial
    version. Authors and reviewing curators only.
  </p>

  {#if error}
    <Alert tone="danger">{error}</Alert>
  {:else if loading}
    <div class="skel-stack" aria-hidden="true">
      <Skeleton width="60%" height="14px" />
      <Skeleton width="45%" height="14px" />
    </div>
  {:else if revisions && revisions.length > 0}
    <ul class="revision-list">
      {#each revisions as rev (rev.revision_no)}
        <li class="revision-item">
          <button
            type="button"
            class="revision-row"
            aria-expanded={expanded === rev.revision_no}
            onclick={() => toggle(rev.revision_no)}
          >
            <span class="revision-no">Revision {rev.revision_no}</span>
            <span class="muted revision-meta">
              {formatDateTime(rev.created_at)} · by {rev.author_handle}
            </span>
            <span class="revision-headline">
              {rev.change_headline ?? 'Initial version'}
            </span>
            <span class="revision-caret" aria-hidden="true">
              {expanded === rev.revision_no ? '▾' : '▸'}
            </span>
          </button>
          {#if expanded === rev.revision_no}
            <div class="revision-detail">
              {#if detailLoading === rev.revision_no}
                <p class="muted" role="status">Loading diff…</p>
              {:else if detailError}
                <Alert tone="danger">{detailError}</Alert>
              {:else if details[rev.revision_no]}
                <RevisionDiffView summary={details[rev.revision_no].change_summary} />
              {/if}
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="muted history-note">No revisions recorded yet.</p>
  {/if}
</Card>

<style>
  .history-note {
    margin: 0 0 var(--space-3);
    font-size: var(--text-sm);
  }
  .skel-stack {
    display: grid;
    gap: var(--space-2);
  }
  .revision-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .revision-item {
    border: 1px solid var(--color-border);
    border-radius: var(--radius-lg);
    background: var(--color-surface-sunken);
    overflow: hidden;
  }
  .revision-row {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    flex-wrap: wrap;
    width: 100%;
    text-align: left;
    background: transparent;
    border: none;
    font: inherit;
    color: inherit;
    cursor: pointer;
    padding: var(--space-2) var(--space-3);
  }
  .revision-row:hover {
    background: var(--color-accent-soft);
  }
  .revision-row:focus-visible {
    outline: var(--focus-ring-width) solid var(--color-focus);
    outline-offset: calc(-1 * var(--focus-ring-width));
  }
  .revision-no {
    font-weight: 600;
    font-size: var(--text-sm);
  }
  .revision-meta {
    font-size: var(--text-2xs);
  }
  .revision-headline {
    font-size: var(--text-sm);
    color: var(--color-text-muted);
    flex: 1;
    min-width: 120px;
  }
  .revision-caret {
    color: var(--color-text-muted);
    font-size: var(--text-xs);
  }
  .revision-detail {
    border-top: 1px solid var(--color-border);
    padding: var(--space-3);
    background: var(--color-surface);
  }
</style>