<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '#lib/api';
  import type { Page, StatementCategory, StatementSummary } from '#lib/types';
  import {
    Alert,
    Badge,
    Button,
    Card,
    EmptyState,
    Pagination,
    Skeleton,
    Tabs,
    type TabItem
  } from '#lib/components/ui';

  const TABS: TabItem[] = [
    { id: 'curated', label: 'Curated' },
    { id: 'user_uploaded', label: 'User-created' }
  ];

  // Tabs binds a plain string; `category` is the narrowed view the API call
  // uses. Mount-time default selection does NOT fire onchange (Phase 13
  // fix), so the initial load below stays the single fetch.
  let tab = $state('curated');
  const category = $derived(tab as StatementCategory);

  let pageData = $state<Page<StatementSummary> | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let pageNum = $state(1);
  const perPage = 20;

  async function load() {
    loading = true;
    error = null;
    try {
      pageData = await api<Page<StatementSummary>>(
        `/statements?category=${category}&page=${pageNum}&per_page=${perPage}`
      );
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load statements';
    } finally {
      loading = false;
    }
  }

  function onTabChange(): void {
    pageNum = 1;
    load();
  }

  onMount(load);

  function goToPage(n: number) {
    pageNum = n;
    load();
  }

  const totalPages = $derived(pageData ? Math.max(1, Math.ceil(pageData.total / pageData.per_page)) : 1);

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }
</script>

<svelte:head><title>Browse — Prepass</title></svelte:head>

<h1>Browse statements</h1>
<p class="muted">Everything below is published and safe to read. The example subtask is visible; hidden subtasks never leave the server.</p>

<Tabs tabs={TABS} bind:value={tab} onchange={onTabChange} ariaLabel="Statement categories" />

{#if loading}
  <p class="sr-only" role="status">Loading…</p>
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
  <Alert tone="danger">{error}</Alert>
{:else if !pageData || pageData.items.length === 0}
  <EmptyState
    title="No statements in this tab yet"
    message={category === 'curated'
      ? 'Curated statements are reviewed by a curator before publishing.'
      : 'No user-created statements have been published yet. Be the first — authors can create their own under the Statements page.'}
  >
    <Button href="/statements/new" variant="secondary">New statement</Button>
  </EmptyState>
{:else}
  <div class="card-list">
    {#each pageData.items as stmt (stmt.slug)}
      <a class="card-link" href={`/statements/${stmt.slug}`}>
        <Card>
          <div class="stmt-head">
            <h3>{stmt.title}</h3>
            <Badge tone={stmt.category === 'curated' ? 'success' : 'warning'}>
              {stmt.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}
            </Badge>
          </div>
          <p class="muted stmt-meta">
            {stmt.language.toUpperCase()} · {stmt.io_mode} I/O · by {stmt.author_handle}
            · {formatDate(stmt.created_at)}
          </p>
          <p class="muted stmt-subs">
            1 example subtask (visible) · {stmt.hidden_subtask_count} hidden subtask{stmt.hidden_subtask_count === 1 ? '' : 's'}
          </p>
        </Card>
      </a>
    {/each}
  </div>

  <Pagination bind:page={pageNum} pageCount={totalPages} onchange={goToPage} label="Statements pages" />
{/if}

<style>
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
  .stmt-subs {
    margin: 4px 0 0;
    font-size: 0.82rem;
  }
</style>