<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { api } from '#lib/api';
  import { getToken } from '#lib/auth';
  import StatementForm from '#lib/components/StatementForm.svelte';
  import CurationPanel from '#lib/components/CurationPanel.svelte';
  import { Alert, Badge, Button } from '#lib/components/ui';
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
  <p class="muted" role="status">Loading…</p>
{:else if error && !stmt}
  <Alert tone="danger">{error}</Alert>
  <div class="back-row">
    <Button variant="secondary" href="/author/statements">← My statements</Button>
  </div>
{:else if stmt}
  <div class="edit-head">
    <div>
      <h1 class="edit-title">{stmt.title}</h1>
      <p class="edit-badges">
        <Badge tone={stmt.status === 'published' ? 'success' : 'neutral'}>{stmt.status}</Badge>
        <Badge tone={stmt.category === 'curated' ? 'success' : 'warning'}>
          {stmt.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}
        </Badge>
      </p>
    </div>
    {#if stmt.status === 'draft'}
      <div class="edit-actions">
        <Button disabled={busy} onclick={publish}>Publish</Button>
        <Button variant="danger" disabled={busy} onclick={remove}>Delete</Button>
      </div>
    {:else}
      <Button variant="secondary" href={`/statements/${stmt.slug}`}>View published</Button>
    {/if}
  </div>

  {#if error}
    <Alert tone="danger">{error}</Alert>
  {/if}

  <div class="edit-stack">
    <CurationPanel statement={stmt} />
    <StatementForm mode="edit" statement={stmt} />
  </div>
{/if}

<style>
  .back-row {
    margin-top: var(--space-3);
  }
  .edit-head {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .edit-title {
    margin-bottom: 2px;
  }
  .edit-badges {
    margin: 0;
    display: flex;
    gap: var(--space-2);
    align-items: center;
    flex-wrap: wrap;
  }
  .edit-actions {
    display: flex;
    gap: var(--space-2);
  }
  .edit-stack {
    display: grid;
    gap: var(--space-3);
    margin-top: var(--space-3);
  }
</style>