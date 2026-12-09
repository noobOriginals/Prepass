<script lang="ts">
  // AddToCollectionModal (Phase 26) — the "Add to collection" affordance on
  // statement pages: lists the CALLER'S collections (the only ones they can
  // add to — collection items are owner-only) with the current statement's
  // membership, plus a "create new" inline form.
  //
  // Data flow (documented): on open the modal fetches GET /api/collections
  // (authenticated → includes the caller's own private collections), keeps
  // the rows with is_owner, then fetches each one's detail to learn its
  // items — an N+1 on open, acceptable for personal collection counts and
  // the only shape the current API offers (no membership-by-statement
  // endpoint; a future phase can add one if collections grow). Membership
  // keys on the statement SLUG (the collection items carry the public
  // summary); add/remove/reorder key on the statement UUID — the items
  // endpoints are statement_id-keyed (the spec's shape), so the page passes
  // the detail DTO's `id` in as `statementId`.
  //
  // Mutations (add/remove) go through the items endpoints and refresh the
  // affected row in place from the authoritative response; "create new"
  // POSTs the collection and then adds the current statement to it in one
  // flow (the natural one-tap continuation).
  import { api } from '#lib/api';
  import type { CollectionDetail, CollectionSummary } from '#lib/types';
  import {
    Alert,
    Badge,
    Button,
    Input,
    Modal,
    Select,
    Skeleton,
    type SelectOption
  } from '#lib/components/ui';

  let {
    open = $bindable(false),
    /** The statement's UUID (the items endpoints are statement_id-keyed). */
    statementId,
    /** The statement's slug (the membership key). */
    slug,
    /** The statement's title (the modal header). */
    title,
    class: className = ''
  }: {
    open?: boolean;
    statementId: string;
    slug: string;
    title: string;
    class?: string;
  } = $props();

  const VISIBILITY_OPTIONS: SelectOption[] = [
    { value: 'public', label: 'Public — visible to everyone' },
    { value: 'private', label: 'Private — only me' }
  ];

  let loading = $state(false);
  let error = $state<string | null>(null);
  /** The caller's collections (is_owner rows), in the API's order. */
  let collections = $state<CollectionSummary[]>([]);
  /** collection slug → the set of statement slugs it contains. */
  let membership = $state<Record<string, Set<string>>>({});

  // "Create new" inline form.
  let creating = $state(false);
  let newTitle = $state('');
  let newVisibility = $state('public');
  let createError = $state<string | null>(null);
  let createBusy = $state(false);

  /** Fetch the caller's collections + their membership of this statement. */
  async function load(): Promise<void> {
    loading = true;
    error = null;
    try {
      const list = await api<CollectionSummary[]>('/collections');
      const mine = list.filter((c) => c.is_owner);
      collections = mine;
      const details = await Promise.all(
        mine.map((c) => api<CollectionDetail>(`/collections/${encodeURIComponent(c.slug)}`))
      );
      const next: Record<string, Set<string>> = {};
      for (const detail of details) {
        next[detail.slug] = new Set(detail.items.map((item) => item.statement.slug));
      }
      membership = next;
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load your collections';
    } finally {
      loading = false;
    }
  }

  // Reset + load on every open (the membership may have changed elsewhere).
  $effect(() => {
    if (open) {
      newTitle = '';
      newVisibility = 'public';
      createError = null;
      creating = false;
      void load();
    }
  });

  function contains(collSlug: string): boolean {
    return membership[collSlug]?.has(slug) ?? false;
  }

  async function toggleMembership(coll: CollectionSummary): Promise<void> {
    const wasIn = contains(coll.slug);
    error = null;
    try {
      if (wasIn) {
        await api(`/collections/${encodeURIComponent(coll.slug)}/items/${statementId}`, {
          method: 'DELETE'
        });
        membership[coll.slug]?.delete(slug);
        membership = { ...membership };
        collections = collections.map((c) =>
          c.slug === coll.slug ? { ...c, item_count: Math.max(0, c.item_count - 1) } : c
        );
      } else {
        const detail = await api<CollectionDetail>(
          `/collections/${encodeURIComponent(coll.slug)}/items`,
          { method: 'POST', body: { statement_id: statementId } }
        );
        // Refresh the membership + the count from the authoritative response.
        membership[coll.slug] = new Set(detail.items.map((item) => item.statement.slug));
        membership = { ...membership };
        collections = collections.map((c) =>
          c.slug === coll.slug ? { ...c, item_count: detail.item_count } : c
        );
      }
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to update the collection';
    }
  }

  async function createAndAdd(): Promise<void> {
    const trimmed = newTitle.trim();
    if (!trimmed) {
      createError = 'Give the collection a title';
      return;
    }
    createBusy = true;
    createError = null;
    try {
      const created = await api<CollectionDetail>('/collections', {
        method: 'POST',
        body: { title: trimmed, visibility: newVisibility }
      });
      // The natural flow: the new collection starts with THIS statement.
      const detail = await api<CollectionDetail>(
        `/collections/${encodeURIComponent(created.slug)}/items`,
        { method: 'POST', body: { statement_id: statementId } }
      );
      collections = [
        { ...created, item_count: detail.item_count },
        ...collections.filter((c) => c.slug !== created.slug)
      ];
      membership[created.slug] = new Set(detail.items.map((item) => item.statement.slug));
      membership = { ...membership };
      newTitle = '';
      newVisibility = 'public';
      creating = false;
    } catch (e) {
      createError = e instanceof Error ? e.message : 'Failed to create the collection';
    } finally {
      createBusy = false;
    }
  }
</script>

<Modal bind:open title="Add to collection" class={className}>
  <p class="muted modal-sub">Organise “{title}” into one of your collections.</p>

  {#if error}
    <Alert tone="danger">{error}</Alert>
  {/if}

  {#if loading}
    <div class="coll-list" aria-hidden="true">
      <Skeleton width="70%" height="16px" />
      <Skeleton width="55%" height="16px" />
    </div>
  {:else if collections.length === 0 && !creating}
    <p class="muted empty-note">You don't have any collections yet — create your first one below.</p>
    <Button variant="secondary" onclick={() => { creating = true; }}>New collection</Button>
  {:else}
    <ul class="coll-list">
      {#each collections as coll (coll.slug)}
        <li class="coll-row">
          <div class="coll-info">
            <a class="coll-title" href={`/collections/${coll.slug}`}>{coll.title}</a>
            <span class="muted coll-meta">
              {coll.item_count} item{coll.item_count === 1 ? '' : 's'}
              {#if coll.visibility === 'private'}
                {' · '}<Badge tone="neutral">Private</Badge>
              {/if}
            </span>
          </div>
          <Button
            size="sm"
            variant={contains(coll.slug) ? 'secondary' : 'primary'}
            onclick={() => void toggleMembership(coll)}
          >
            {contains(coll.slug) ? 'Remove' : 'Add'}
          </Button>
        </li>
      {/each}
    </ul>
  {/if}

  {#if creating}
    <div class="create-form">
      <Input
        bind:value={newTitle}
        label="Collection title"
        placeholder="e.g. Dynamic programming"
        maxlength={120}
      />
      <Select options={VISIBILITY_OPTIONS} bind:value={newVisibility} label="Visibility" />
      {#if createError}
        <Alert tone="danger">{createError}</Alert>
      {/if}
      <div class="create-actions">
        <Button onclick={() => void createAndAdd()} disabled={createBusy}>
          {createBusy ? 'Creating…' : 'Create & add'}
        </Button>
        <Button variant="ghost" onclick={() => { creating = false; createError = null; }}>
          Cancel
        </Button>
      </div>
    </div>
  {:else}
    <div class="create-row">
      <Button variant="ghost" onclick={() => { creating = true; createError = null; }}>
        + New collection
      </Button>
    </div>
  {/if}

  <!-- The repo's modal convention: an explicit dismiss action alongside
       Escape/backdrop (the kit Modal has no built-in close button). -->
  <div class="modal-footer">
    <Button variant="secondary" onclick={() => { open = false; }}>Done</Button>
  </div>
</Modal>

<style>
  .modal-sub {
    margin: 0 0 var(--space-3);
    font-size: 0.9rem;
  }
  .coll-list {
    list-style: none;
    margin: 0 0 var(--space-3);
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .coll-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-lg);
    padding: var(--space-2) var(--space-3);
  }
  .coll-info {
    display: grid;
    gap: 2px;
    min-width: 0;
  }
  .coll-title {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .coll-meta {
    font-size: 0.82rem;
  }
  .empty-note {
    margin: 0 0 var(--space-3);
  }
  .create-form {
    display: grid;
    gap: var(--space-3);
    border-top: 1px solid var(--color-border);
    padding-top: var(--space-3);
    margin-top: var(--space-2);
  }
  .create-actions {
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .create-row {
    border-top: 1px solid var(--color-border);
    padding-top: var(--space-3);
    margin-top: var(--space-2);
  }
  .modal-footer {
    display: flex;
    justify-content: flex-end;
    margin-top: var(--space-4);
  }
</style>