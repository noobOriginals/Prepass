<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '#lib/api';
  import type { Page, StatementCategory, StatementSummary } from '#lib/types';

  const TABS: { value: StatementCategory; label: string }[] = [
    { value: 'curated', label: 'Curated' },
    { value: 'user_uploaded', label: 'User-created' }
  ];

  let category = $state<StatementCategory>('curated');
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

  function setTab(c: StatementCategory) {
    category = c;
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

<div class="tabs">
  {#each TABS as tab (tab.value)}
    <button class:active={category === tab.value} type="button" onclick={() => setTab(tab.value)}>
      {tab.label}
    </button>
  {/each}
</div>

{#if loading}
  <p class="muted">Loading…</p>
{:else if error}
  <div class="error-box">{error}</div>
{:else if !pageData || pageData.items.length === 0}
  <div class="card">
    <h3>No statements in this tab yet</h3>
    <p class="muted">
      {category === 'curated'
        ? 'Curated statements are reviewed by a curator before publishing.'
        : 'No user-created statements have been published yet. Be the first — authors can create their own under the Statements page.'}
    </p>
    <a class="btn secondary" href="/statements/new">New statement</a>
  </div>
{:else}
  <div class="cards">
    {#each pageData.items as stmt (stmt.slug)}
      <a class="card" href={`/statements/${stmt.slug}`} style="display:block; text-decoration:none; color:inherit;">
        <div style="display:flex; justify-content: space-between; align-items:flex-start; gap: 12px;">
          <h3 style="margin:0;">{stmt.title}</h3>
          <span class="badge {stmt.category}">
            {stmt.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}
          </span>
        </div>
        <p class="muted" style="margin: 8px 0 0; font-size: 0.88rem;">
          {stmt.language.toUpperCase()} · {stmt.io_mode} I/O · by {stmt.author_handle}
          · {formatDate(stmt.created_at)}
        </p>
        <p class="muted" style="margin: 4px 0 0; font-size: 0.82rem;">
          1 example subtask (visible) · {stmt.hidden_subtask_count} hidden subtask{stmt.hidden_subtask_count === 1 ? '' : 's'}
        </p>
      </a>
    {/each}
  </div>

  {#if totalPages > 1}
    <div class="pagination">
      <button class="btn secondary btn-sm" onclick={() => goToPage(pageNum - 1)} disabled={pageNum <= 1}>Previous</button>
      <span class="muted">Page {pageData.page} of {totalPages}</span>
      <button class="btn secondary btn-sm" onclick={() => goToPage(pageNum + 1)} disabled={pageNum >= totalPages}>Next</button>
    </div>
  {/if}
{/if}
