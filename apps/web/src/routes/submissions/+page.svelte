<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { api, getToken } from '#lib/api';
  import type { Page, SubmissionSummary } from '#lib/types';
  import {
    Alert,
    Badge,
    Button,
    Card,
    EmptyState,
    Pagination,
    Skeleton,
    Table,
    type TableColumn,
    type Tone
  } from '#lib/components/ui';

  let submissions = $state<Page<SubmissionSummary> | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let pageNum = $state(1);
  const perPage = 20;

  const filterSlug = $derived(page.url.searchParams.get('statement_slug'));

  const COLUMNS: TableColumn[] = [
    { key: 'statement', label: 'Statement' },
    { key: 'status', label: 'Status' },
    { key: 'score', label: 'Score', align: 'right' },
    { key: 'date', label: 'Date' },
    { key: 'view', label: '' }
  ];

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

  function onPageChange(): void {
    load();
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

  function statusTone(status: string): Tone {
    if (status === 'scored') return 'success';
    if (status === 'failed') return 'danger';
    return 'info';
  }
</script>

<svelte:head><title>My submissions — Prepass</title></svelte:head>

<div class="page-head">
  <h1>My submissions</h1>
  {#if filterSlug}
    <a class="muted" href="/submissions">← Show all submissions</a>
  {/if}
</div>

{#if error}
  <Alert tone="danger">{error}</Alert>
{/if}

{#if loading}
  <p class="sr-only" role="status">Loading…</p>
  <div class="skel-card" aria-hidden="true">
    <Skeleton width="100%" height="16px" />
    <Skeleton width="100%" height="16px" />
    <Skeleton width="60%" height="16px" />
  </div>
{:else if !submissions || submissions.items.length === 0}
  <EmptyState title="No submissions yet" message="Find a problem and upload your first single-file program.">
    <Button href="/statements">Browse statements</Button>
  </EmptyState>
{:else}
  <Card>
    <div class="table-scroll">
      <Table columns={COLUMNS} rows={submissions.items} rowKey={(s) => s.id}>
        {#snippet cell(sub)}
          <td>
            <a href={`/statements/${sub.statement_slug}`}>{sub.statement_title}</a>
            <div class="muted sub-meta">{sub.language.toUpperCase()} · <a href={`/statements/${sub.statement_slug}`}>{sub.statement_slug}</a></div>
          </td>
          <td><Badge tone={statusTone(sub.status)}>{statusLabel(sub.status)}</Badge></td>
          <td class="score-cell">{sub.aggregate_pct !== null ? `${sub.aggregate_pct.toFixed(1)}%` : '—'}</td>
          <td class="muted date-cell">{formatDate(sub.created_at)}</td>
          <td class="muted date-cell"><a href={`/submissions/${sub.id}`}>View</a></td>
        {/snippet}
      </Table>
    </div>
  </Card>

  <Pagination
    bind:page={pageNum}
    pageCount={Math.ceil(submissions.total / perPage)}
    onchange={onPageChange}
    label="Submission pages"
  />
{/if}

<style>
  .page-head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .skel-card {
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-4) var(--space-5);
    display: grid;
    gap: var(--space-3);
  }
  .sub-meta {
    font-size: 0.78rem;
  }
  .date-cell {
    font-size: 0.82rem;
    white-space: nowrap;
  }
  .score-cell {
    text-align: right;
  }
</style>