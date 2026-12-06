<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { api } from '#lib/api';
  import { getToken } from '#lib/auth';
  import type { Page, StatementSummary } from '#lib/types';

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
</script>

<svelte:head><title>My statements — Prepass</title></svelte:head>

<div style="display:flex; justify-content: space-between; align-items: baseline; gap: 12px;">
  <h1>My statements</h1>
  <a class="btn" href="/statements/new">New statement</a>
</div>

{#if error}
  <div class="error-box">{error}</div>
{/if}

{#if loading}
  <p class="muted">Loading…</p>
{:else if !statements || statements.items.length === 0}
  <div class="card">
    <p class="muted">No statements yet. <a href="/statements/new">Create your first one</a>.</p>
  </div>
{:else}
  <div class="cards">
    {#each statements.items as stmt (stmt.slug)}
      <div class="card">
        <div style="display:flex; justify-content: space-between; align-items:flex-start; gap: 12px;">
          <div>
            <h3 style="margin:0;"><a href={`/author/statements/${stmt.slug}/edit`}>{stmt.title}</a></h3>
            <p class="muted" style="margin: 6px 0 0; font-size: 0.85rem;">
              {stmt.language.toUpperCase()} · {stmt.io_mode} I/O · {formatDate(stmt.created_at)}
              · hidden subtasks: {stmt.hidden_subtask_count}
            </p>
          </div>
          <span style="display:flex; flex-direction:column; gap: 6px; align-items:flex-end;">
            <span class="badge status {stmt.status}">{stmt.status}</span>
            {#if curationLabel(stmt.curation_status)}
              <span class="badge {stmt.curation_status}">{curationLabel(stmt.curation_status)}</span>
            {/if}
          </span>
        </div>
        <div style="margin-top: 12px; display:flex; gap: 8px;">
          <a class="btn secondary btn-sm" href={`/author/statements/${stmt.slug}/edit`}>Edit</a>
          {#if stmt.status === 'draft'}
            <button class="btn btn-sm" type="button" disabled={busyId === stmt.slug} onclick={() => publish(stmt.slug)}>
              Publish
            </button>
            <button class="btn danger btn-sm" type="button" disabled={busyId === stmt.slug} onclick={() => remove(stmt.slug)}>
              Delete
            </button>
          {/if}
          {#if stmt.status === 'published'}
            <a class="btn ghost btn-sm" href={`/statements/${stmt.slug}`}>View</a>
          {/if}
        </div>
      </div>
    {/each}
  </div>
{/if}
