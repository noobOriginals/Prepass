<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { api } from '#lib/api';
  import { getToken } from '#lib/auth';
  import StatementForm from '#lib/components/StatementForm.svelte';
  import CurationPanel from '#lib/components/CurationPanel.svelte';
  import type { AuthorStatement } from '#lib/types';

  let slug = $derived(page.params.slug as string);
  let stmt = $state<AuthorStatement | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let busy = $state(false);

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
      stmt = await api<AuthorStatement>(`/author/statements/${slug}`);
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load statement';
    } finally {
      loading = false;
    }
  }

  async function publish() {
    busy = true;
    error = null;
    try {
      stmt = await api<AuthorStatement>(`/author/statements/${slug}/publish`, { method: 'POST' });
    } catch (e) {
      error = e instanceof Error ? e.message : 'Publish failed';
    } finally {
      busy = false;
    }
  }

  async function remove() {
    if (!confirm('Delete this draft? This cannot be undone.')) return;
    busy = true;
    error = null;
    try {
      await api(`/author/statements/${slug}`, { method: 'DELETE' });
      goto('/author/statements');
    } catch (e) {
      error = e instanceof Error ? e.message : 'Delete failed';
      busy = false;
    }
  }
</script>

<svelte:head><title>Edit {stmt?.title ?? 'statement'} — Prepass</title></svelte:head>

{#if loading}
  <p class="muted">Loading…</p>
{:else if error && !stmt}
  <div class="error-box">{error}</div>
  <a class="btn secondary" href="/author/statements">← My statements</a>
{:else if stmt}
  <div style="display:flex; justify-content: space-between; align-items: flex-start; gap: 12px; flex-wrap: wrap;">
    <div>
      <h1 style="margin-bottom: 2px;">{stmt.title}</h1>
      <p style="margin: 0; display:flex; gap: 8px; align-items: center; flex-wrap: wrap;">
        <span class="badge status {stmt.status}">{stmt.status}</span>
        <span class="badge {stmt.category}">{stmt.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}</span>
      </p>
    </div>
    {#if stmt.status === 'draft'}
      <div style="display:flex; gap: 8px;">
        <button class="btn" type="button" disabled={busy} onclick={publish}>Publish</button>
        <button class="btn danger" type="button" disabled={busy} onclick={remove}>Delete</button>
      </div>
    {:else}
      <a class="btn secondary" href={`/statements/${stmt.slug}`}>View published</a>
    {/if}
  </div>

  {#if error}
    <div class="error-box">{error}</div>
  {/if}

  <CurationPanel statement={stmt} />

  <StatementForm mode="edit" statement={stmt} />
{/if}
