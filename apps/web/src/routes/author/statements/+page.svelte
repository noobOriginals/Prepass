<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { api } from '#lib/api';
  import { getToken } from '#lib/auth';
  import type { Page, StatementSummary } from '#lib/types';
  import {
    Alert,
    Badge,
    Button,
    Card,
    EmptyState,
    Skeleton,
    type Tone
  } from '#lib/components/ui';

  let statements = $state<Page<StatementSummary> | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let busyId = $state<string | null>(null);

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
      statements = await api<Page<StatementSummary>>('/author/statements');
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load your statements';
    } finally {
      loading = false;
    }
  }

  async function publish(slug: string) {
    busyId = slug;
    try {
      await api(`/author/statements/${slug}/publish`, { method: 'POST' });
      await load();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Publish failed';
    } finally {
      busyId = null;
    }
  }

  // Phase 18: the author's takedown lever — published → draft. Curation is
  // untouched (a pending review stays pending; the API 409s the curator's
  // approve until the statement is republished).
  async function unpublish(slug: string) {
    if (
      !confirm(
        'Unpublish this statement?\n\nIt leaves the browse until you republish it. Curation is not affected — a pending review stays pending.'
      )
    ) {
      return;
    }
    busyId = slug;
    error = null;
    try {
      await api(`/author/statements/${slug}/unpublish`, { method: 'POST' });
      await load();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Unpublish failed';
    } finally {
      busyId = null;
    }
  }

  async function remove(slug: string) {
    if (!confirm('Delete this draft? This cannot be undone.')) return;
    busyId = slug;
    try {
      await api(`/author/statements/${slug}`, { method: 'DELETE' });
      await load();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Delete failed';
    } finally {
      busyId = null;
    }
  }

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }

  const curationLabel = (status: string): string =>
    status === 'pending' ? 'Pending review' : status === 'approved' ? 'Curated' : status === 'rejected' ? 'Rejected' : '';

  const curationTone = (status: string): Tone =>
    status === 'pending' ? 'info' : status === 'approved' ? 'success' : 'danger';
</script>

<svelte:head><title>My statements — Prepass</title></svelte:head>

<div class="page-head">
  <h1>My statements</h1>
  <Button href="/statements/new">New statement</Button>
</div>

{#if error}
  <Alert tone="danger">{error}</Alert>
{/if}

{#if loading}
  <p class="sr-only" role="status">Loading…</p>
  <div class="card-list" aria-hidden="true">
    {#each [0, 1] as i (i)}
      <div class="skel-card">
        <Skeleton width="45%" height="18px" />
        <Skeleton width="75%" height="12px" />
      </div>
    {/each}
  </div>
{:else if !statements || statements.items.length === 0}
  <EmptyState title="No statements yet" message="Author your first problem — it stays a draft until you publish it.">
    <Button href="/statements/new">Create your first one</Button>
  </EmptyState>
{:else}
  <div class="card-list">
    {#each statements.items as stmt (stmt.slug)}
      <Card>
        <div class="stmt-head">
          <div>
            <h3><a href={`/author/statements/${stmt.slug}/edit`}>{stmt.title}</a></h3>
            <p class="muted stmt-meta">
              {stmt.language.toUpperCase()} · {stmt.io_mode} I/O · {formatDate(stmt.created_at)}
              · hidden subtasks: {stmt.hidden_subtask_count}
            </p>
          </div>
          <span class="stmt-badges">
            {#if stmt.closed_at}
              <Badge tone="warning">Closed</Badge>
            {:else}
              <Badge tone={stmt.status === 'published' ? 'success' : 'neutral'}>{stmt.status}</Badge>
            {/if}
            {#if curationLabel(stmt.curation_status)}
              <Badge tone={curationTone(stmt.curation_status)}>{curationLabel(stmt.curation_status)}</Badge>
            {/if}
          </span>
        </div>
        <div class="stmt-actions">
          <Button variant="secondary" size="sm" href={`/author/statements/${stmt.slug}/edit`}>Edit</Button>
          {#if stmt.status === 'draft' && !stmt.closed_at}
            <Button size="sm" disabled={busyId === stmt.slug} onclick={() => publish(stmt.slug)}>
              Publish
            </Button>
            <Button variant="danger" size="sm" disabled={busyId === stmt.slug} onclick={() => remove(stmt.slug)}>
              Delete
            </Button>
          {/if}
          {#if stmt.status === 'published'}
            <Button variant="ghost" size="sm" href={`/statements/${stmt.slug}`}>View</Button>
            {#if !stmt.closed_at}
              <Button
                variant="secondary"
                size="sm"
                disabled={busyId === stmt.slug}
                onclick={() => unpublish(stmt.slug)}
              >
                Unpublish
              </Button>
            {/if}
          {/if}
          {#if stmt.closed_at}
            <span class="muted closed-note">
              Closed by a moderator — only a reopen brings it back (you cannot unpublish or republish a closed statement).
            </span>
          {/if}
        </div>
      </Card>
    {/each}
  </div>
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
    margin: 6px 0 0;
    font-size: 0.85rem;
  }
  .stmt-badges {
    display: flex;
    flex-direction: column;
    gap: 6px;
    align-items: flex-end;
  }
  .stmt-actions {
    margin-top: var(--space-3);
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
    align-items: center;
  }
  .closed-note {
    font-size: 0.8rem;
  }
</style>