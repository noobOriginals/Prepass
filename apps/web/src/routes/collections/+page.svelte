<script lang="ts">
  // Collections list (Phase 26 — roadmap 4: problem organisation).
  //
  // The public surface: public + official collections for everyone, the
  // caller's own (including private ones) when authenticated — the API's
  // list is visibility-filtered (GET /api/collections). Kit cards + the
  // EmptyState for none; "New collection" (authenticated) opens the create
  // modal. Route convention: onMount fetch (no load functions — the repo's
  // pattern; the page re-fetches per navigation like every other page).
  import { onMount } from 'svelte';
  import { api } from '#lib/api';
  import { getToken, me } from '#lib/auth';
  import type {
    AuthUser,
    CollectionSummary,
    CollectionVisibility,
    CreateCollectionRequest
  } from '#lib/types';
  import {
    Alert,
    Badge,
    Button,
    Card,
    EmptyState,
    Input,
    Modal,
    Select,
    Skeleton,
    Textarea,
    type SelectOption
  } from '#lib/components/ui';

  let collections = $state<CollectionSummary[] | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let currentUser = $state<AuthUser | null>(null);
  const authed = $derived(!!currentUser);

  // The create modal.
  let createOpen = $state(false);
  let newTitle = $state('');
  let newDescription = $state('');
  let newVisibility = $state('public');
  let createBusy = $state(false);
  let createError = $state<string | null>(null);

  const VISIBILITY_OPTIONS: SelectOption[] = [
    { value: 'public', label: 'Public — visible to everyone' },
    { value: 'private', label: 'Private — only me' }
  ];

  async function load() {
    loading = true;
    error = null;
    try {
      if (getToken()) {
        try {
          currentUser = await me();
        } catch {
          currentUser = null;
        }
      } else {
        currentUser = null;
      }
      collections = await api<CollectionSummary[]>('/collections');
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load collections';
    } finally {
      loading = false;
    }
  }

  onMount(load);

  function openCreate(): void {
    newTitle = '';
    newDescription = '';
    newVisibility = 'public';
    createError = null;
    createOpen = true;
  }

  async function createCollection(): Promise<void> {
    const title = newTitle.trim();
    if (!title) {
      createError = 'Give the collection a title';
      return;
    }
    createBusy = true;
    createError = null;
    try {
      // The Select's bind:value is a string until submitted — the visibility
      // options are exactly the API's enum labels, so the cast is safe.
      const body: CreateCollectionRequest = {
        title,
        visibility: newVisibility as CollectionVisibility
      };
      const description = newDescription.trim();
      if (description) body.description = description;
      const created = await api<CollectionSummary>('/collections', {
        method: 'POST',
        body
      });
      createOpen = false;
      // The new collection leads the list (the API orders official-first,
      // then newest — a fresh public collection lands on top of the rest).
      collections = [created, ...(collections ?? []).filter((c) => c.slug !== created.slug)];
    } catch (e) {
      createError = e instanceof Error ? e.message : 'Failed to create the collection';
    } finally {
      createBusy = false;
    }
  }

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }
</script>

<svelte:head><title>Collections — Prepass</title></svelte:head>

<div class="page-head">
  <div>
    <h1>Collections</h1>
    <p class="muted">
      Ordered problem sets — public and official collections for everyone,
      plus your own when you're signed in.
    </p>
  </div>
  {#if authed}
    <Button onclick={openCreate}>New collection</Button>
  {/if}
</div>

{#if loading}
  <p class="sr-only" role="status">Loading…</p>
  <div class="card-list" aria-hidden="true">
    {#each [0, 1] as i (i)}
      <div class="skel-card">
        <Skeleton width="45%" height="18px" />
        <Skeleton width="80%" height="12px" />
        <Skeleton width="35%" height="12px" />
      </div>
    {/each}
  </div>
{:else if error}
  <Alert tone="danger">{error}</Alert>
{:else if !collections || collections.length === 0}
  <EmptyState
    title="No collections yet"
    message={authed
      ? 'Create your first collection to organise statements into ordered problem sets.'
      : 'Public and official collections will appear here. Sign in to create your own.'}
  >
    {#if authed}
      <Button onclick={openCreate}>New collection</Button>
    {:else}
      <Button href="/login" variant="secondary">Sign in</Button>
    {/if}
  </EmptyState>
{:else}
  <div class="card-list">
    {#each collections as coll (coll.slug)}
      <div class="coll-card">
      <Card>
        <div class="coll-head">
          <h2 class="coll-title">
            <a href={`/collections/${coll.slug}`}>{coll.title}</a>
          </h2>
          <div class="coll-badges">
            {#if coll.is_official}
              <Badge tone="success">Official</Badge>
            {/if}
            {#if coll.visibility === 'private'}
              <Badge tone="neutral">Private</Badge>
            {/if}
            {#if coll.is_owner}
              <Badge tone="accent">Yours</Badge>
            {/if}
          </div>
        </div>
        {#if coll.description}
          <p class="muted coll-desc">{coll.description}</p>
        {/if}
        <p class="muted coll-meta">
          {#if coll.is_owner}
            You ·
          {:else}
            by {coll.owner_handle} ·
          {/if}
          {coll.item_count} statement{coll.item_count === 1 ? '' : 's'} ·
          created {formatDate(coll.created_at)}
        </p>
      </Card>
      </div>
    {/each}
  </div>
{/if}

<Modal bind:open={createOpen} title="New collection">
  <div class="create-form">
    <Input
      bind:value={newTitle}
      label="Title"
      placeholder="e.g. Dynamic programming essentials"
      maxlength={120}
    />
    <Textarea
      bind:value={newDescription}
      label="Description (optional)"
      placeholder="What is this collection for?"
      rows={3}
      maxlength={2000}
    />
    <Select options={VISIBILITY_OPTIONS} bind:value={newVisibility} label="Visibility" />
    {#if createError}
      <Alert tone="danger">{createError}</Alert>
    {/if}
    <div class="create-actions">
      <Button onclick={() => void createCollection()} disabled={createBusy}>
        {createBusy ? 'Creating…' : 'Create collection'}
      </Button>
      <Button variant="ghost" onclick={() => { createOpen = false; }}>Cancel</Button>
    </div>
  </div>
</Modal>

<style>
  .page-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .page-head p {
    margin: 0;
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
  /* The card wrapper carries the page-scoped class (a class passed to the
     Card component itself would not match the page's scoped styles); the
     inner blocks space themselves with explicit margins. */
  .coll-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
    margin: 0 0 var(--space-2);
  }
  .coll-title {
    margin: 0;
    font-size: var(--text-lg);
    overflow-wrap: anywhere;
  }
  .coll-badges {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .coll-desc {
    margin: 0 0 var(--space-2);
    font-size: 0.9rem;
    overflow-wrap: anywhere;
  }
  .coll-meta {
    margin: 0;
    font-size: 0.82rem;
  }
  .create-form {
    display: grid;
    gap: var(--space-3);
  }
  .create-actions {
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
</style>