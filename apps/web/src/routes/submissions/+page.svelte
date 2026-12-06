<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { api, getToken } from '#lib/api';
  import type { Page, SubmissionSummary } from '#lib/types';

  let submissions = $state<Page<SubmissionSummary> | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let pageNum = $state(1);
  const perPage = 20;

  const filterSlug = $derived(page.url.searchParams.get('statement_slug'));

  onMount(async () => {
    if (!getToken()) {
      goto('/login');
      return;
    }
    await load();
  });

  async function load() {
    loading = true;
    error = null;
    try {
      const params = new URLSearchParams({ page: String(pageNum), per_page: String(perPage) });
      if (filterSlug) params.set('statement_slug', filterSlug);
      submissions = await api<Page<SubmissionSummary>>(`/submissions?${params}`);
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load submissions';
    } finally {
      loading = false;
    }
  }

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }

  function statusLabel(status: string): string {
    switch (status) {
      case 'queued': return 'Queued';
      case 'compiling': return 'Compiling';
      case 'running': return 'Running';
      case 'scored': return 'Scored';
      case 'failed': return 'Failed';
      default: return status;
    }
  }
</script>

<svelte:head><title>My submissions — Prepass</title></svelte:head>

<div style="display:flex; justify-content: space-between; align-items: baseline; gap: 12px; flex-wrap: wrap;">
  <h1>My submissions</h1>
  {#if filterSlug}
    <a class="muted" href="/submissions">← Show all submissions</a>
  {/if}
</div>

{#if error}
  <div class="error-box">{error}</div>
{/if}

{#if loading}
  <p class="muted">Loading…</p>
{:else if !submissions || submissions.items.length === 0}
  <div class="card">
    <p class="muted">No submissions yet. <a href="/statements">Browse statements</a> and submit code.</p>
  </div>
{:else}
  <div style="overflow-x: auto;">
    <table class="results-table">
      <thead>
        <tr>
          <th>Statement</th>
          <th>Status</th>
          <th>Score</th>
          <th>Date</th>
          <th></th>
        </tr>
      </thead>
      <tbody>
        {#each submissions.items as sub (sub.id)}
          <tr>
            <td>
              <a href={`/statements/${sub.statement_slug}`}>{sub.statement_title}</a>
              <div class="muted" style="font-size: 0.78rem;">{sub.language.toUpperCase()} · <a href={`/statements/${sub.statement_slug}`}>{sub.statement_slug}</a></div>
            </td>
            <td><span class="badge status {sub.status}">{statusLabel(sub.status)}</span></td>
            <td>{sub.aggregate_pct !== null ? `${sub.aggregate_pct.toFixed(1)}%` : '—'}</td>
            <td class="muted" style="font-size: 0.82rem;">{formatDate(sub.created_at)}</td>
            <td class="muted" style="font-size: 0.82rem;"><a href={`/submissions/${sub.id}`}>View</a></td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>

  {#if submissions.total > perPage}
    <div class="pagination">
      <button class="btn secondary btn-sm" type="button" disabled={pageNum <= 1} onclick={() => { pageNum -= 1; load(); }}>← Newer</button>
      <span class="muted">Page {pageNum} of {Math.ceil(submissions.total / perPage)}</span>
      <button class="btn secondary btn-sm" type="button" disabled={pageNum * perPage >= submissions.total} onclick={() => { pageNum += 1; load(); }}>Older →</button>
    </div>
  {/if}
{/if}
