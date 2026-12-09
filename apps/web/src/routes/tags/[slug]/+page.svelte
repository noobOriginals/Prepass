<script lang="ts">
  // Tag page (Phase 28) — the statements carrying a tag, at its
  // `/tags/{slug}` route key (the slug is the tag's identity; names are
  // display-only).
  //
  // Documented decisions (the Phase 28 handoff):
  //   * CARD PATTERN: the browse STRETCHED-LINK card, reused (the
  //     documented recommendation) — the tag page is a browse surface,
  //     its cards must never drift from the browse cards' shape.
  //   * NO PAGINATION: the list fetches the API's max page (per_page=100);
  //     a truncation note renders when the tag carries more (a tag with
  //     >100 published statements is far beyond this project's scale —
  //     pagination here would be dead machinery; the browse page owns
  //     pagination for the general case).
  //   * 404 SHAPE: an unknown slug renders the repo's client-side
  //     not-found card (the statements/[slug] + curation pages' pattern —
  //     the API 404s the tag endpoint; the SPA has no server route to
  //     404 on).
  //   * The statement list follows the BROWSE VISIBILITY RULE (the API's
  //     ?tag= filter): published + open only.
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { api, ApiError } from '#lib/api';
  import { Badge, Button, Card, EmptyState, Skeleton } from '#lib/components/ui';
  import type { Page, StatementSummary, Tag } from '#lib/types';

  let slug = $derived(page.params.slug as string);

  let tag = $state<Tag | null>(null);
  let pageData = $state<Page<StatementSummary> | null>(null);
  let loading = $state(true);
  let notFound = $state(false);
  let error = $state<string | null>(null);

  // The API's max page size (pagination.rs MAX_PER_PAGE) — the single
  // fetch's ceiling; the truncation note covers the overflow.
  const PER_PAGE = 100;

  onMount(async () => {
    loading = true;
    try {
      // The tag itself first — its 404 decides the page's state (the
      // statement list is pointless for a tag that does not exist).
      tag = await api<Tag>(`/tags/${slug}`);
      pageData = await api<Page<StatementSummary>>(
        `/statements?tag=${encodeURIComponent(slug)}&per_page=${PER_PAGE}`
      );
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        notFound = true;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load the tag';
      }
    }
    loading = false;
  });

  const truncated = $derived(
    pageData !== null && pageData.total > pageData.items.length
  );

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }
</script>

<svelte:head>
  <title>{tag ? `${tag.name} — Prepass` : 'Tag — Prepass'}</title>
</svelte:head>

{#if loading}
  <p class="muted" role="status">Loading…</p>
  <div class="card-list" aria-hidden="true">
    {#each [0, 1, 2] as i (i)}
      <div class="skel-card">
        <Skeleton width="55%" height="18px" />
        <Skeleton width="85%" height="12px" />
        <Skeleton width="40%" height="12px" />
      </div>
    {/each}
  </div>
{:else if error}
  <Card>
    <h1>Something went wrong</h1>
    <p class="muted">{error}</p>
    <p><a href="/statements">Browse all statements</a>.</p>
  </Card>
{:else if notFound || !tag}
  <!-- The repo's client-side not-found pattern (the statements/[slug] +
       curation pages): the API 404'd the tag slug. -->
  <Card>
    <h1>Tag not found</h1>
    <p class="muted">
      This tag doesn't exist — it may never have been used, or its name
      changed. <a href="/statements">Browse all statements</a>.
    </p>
  </Card>
{:else}
  <p class="back-link"><a href="/statements" class="muted">← Browse</a></p>

  <div class="tag-head">
    <h1>{tag.name}</h1>
    <Badge tone="accent">{tag.statement_count} statement{tag.statement_count === 1 ? '' : 's'}</Badge>
  </div>

  {#if !pageData || pageData.items.length === 0}
    <EmptyState
      title="No published statements with this tag yet"
      message="The tag exists but no published, open statement carries it — drafts and closed statements never surface here."
    >
      <Button href="/statements" variant="secondary">Browse statements</Button>
    </EmptyState>
  {:else}
    <div class="card-list">
      {#each pageData.items as stmt (stmt.slug)}
        <!-- The browse STRETCHED-LINK card, reused (the documented
             decision) — same shape, same badge split (difficulty + up to
             3 tags + "+N more"; the full set lives on the statement
             page). -->
        <div class="card-item">
          <Card>
            <div class="stmt-head">
              <h3>
                <a class="card-link" href={`/statements/${stmt.slug}`}>
                  {stmt.title}
                </a>
              </h3>
              <Badge tone={stmt.category === 'curated' ? 'success' : 'warning'}>
                {stmt.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}
              </Badge>
            </div>
            <p class="muted stmt-meta">
              {stmt.language.toUpperCase()} · {stmt.io_mode} I/O · by
              <a class="author-link" href={`/u/${stmt.author_handle}`}>{stmt.author_handle}</a>
              · {formatDate(stmt.created_at)}
            </p>
            {#if stmt.difficulty !== null || stmt.tags.length > 0}
              <div class="stmt-badges">
                {#if stmt.difficulty !== null}
                  <Badge tone="info">Difficulty {stmt.difficulty}/5</Badge>
                {/if}
                {#each stmt.tags.slice(0, 3) as tagRef (tagRef.slug)}
                  <a class="tag-link" href={`/tags/${tagRef.slug}`}>
                    <Badge tone="accent">{tagRef.name}</Badge>
                  </a>
                {/each}
                {#if stmt.tags.length > 3}
                  <span class="muted more-tags">+{stmt.tags.length - 3} more</span>
                {/if}
              </div>
            {/if}
          </Card>
        </div>
      {/each}
    </div>

    {#if truncated}
      <p class="muted truncated-note">
        Showing the first {pageData.items.length} of {pageData.total} statements —
        use the <a href="/statements">browse</a> tag filter for the full list.
      </p>
    {/if}
  {/if}
{/if}

<style>
  /* The browse page's card CSS, reused (the stretched-link pattern +
     the badge row) — the tag page IS a browse surface, so its cards
     never drift from the browse cards. */
  .back-link {
    margin: 0 0 var(--space-2);
  }
  .tag-head {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    flex-wrap: wrap;
    margin-bottom: var(--space-4);
  }
  .tag-head h1 {
    margin: 0;
  }
  .card-list {
    display: grid;
    gap: var(--space-3);
  }
  .skel-card {
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-4) var(--space-5);
    display: grid;
    gap: var(--space-2);
    justify-items: start;
  }
  .stmt-head {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .stmt-head h3 {
    margin: 0;
  }
  .stmt-meta {
    margin: var(--space-2) 0 0;
    font-size: 0.88rem;
  }
  .stmt-badges {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    margin-top: var(--space-2);
  }
  .more-tags {
    font-size: var(--text-2xs);
  }
  .card-item {
    position: relative;
  }
  .card-item a.card-link::after {
    content: '';
    position: absolute;
    inset: 0;
    z-index: 1;
  }
  .author-link {
    position: relative;
    z-index: 2;
  }
  .tag-link {
    position: relative;
    z-index: 2;
    text-decoration: none;
  }
  .truncated-note {
    margin-top: var(--space-3);
    font-size: var(--text-sm);
  }
</style>