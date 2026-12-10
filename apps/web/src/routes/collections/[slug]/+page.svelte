<script lang="ts">
  // Collection detail (Phase 26) — the collection's ordered items + the
  // owner controls (add / remove / reorder / edit / delete).
  //
  // Visibility is the API's job: private collections 404 for non-owners
  // (the documented 404-vs-403 choice) — this page renders the 404 as the
  // not-found card. Items whose statements left the public surface
  // (unpublished/closed) never arrive (the API filters them).
  //
  // Owner controls (the `is_owner` flag rides the DTO — no me() needed):
  //   * ADD is the lean slug form (resolve the slug → the statement UUID
  //     via the public detail — which 404s drafts/closed, matching the
  //     items' visibility rule — then POST the item). The statement page's
  //     "Add to collection" modal is the primary UX; this is the owner's
  //     direct path (documented).
  //   * REORDER is up/down buttons → PUT the full visible list (the API
  //     renumbers it 0..n-1); a failed reorder resyncs from the server.
  //   * EDIT (title/description/visibility) via the kit modal → PATCH.
  //   * DELETE with a confirm → the statements themselves are untouched.
  //
  // Route convention: onMount fetch (no load functions — the repo's
  // pattern; the page re-fetches per navigation like every other page).
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { api, ApiError } from '#lib/api';
  import type {
    CollectionDetail,
    CollectionItem,
    CollectionVisibility,
    StatementDetail,
    UpdateCollectionRequest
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

  let slug = $derived(page.params.slug as string);
  let detail = $state<CollectionDetail | null>(null);
  let loading = $state(true);
  let notFound = $state(false);
  let error = $state<string | null>(null);
  /** Owner-action errors (add/remove/reorder/edit/delete) — surfaced as an
   * Alert above the controls; the page state itself resyncs on reorder
   * failure. */
  let actionError = $state<string | null>(null);

  const isOwner = $derived(!!detail?.is_owner);

  // Add-statement-by-slug form (the lean owner add path).
  let addSlug = $state('');
  let addBusy = $state(false);

  // Reorder in flight (the up/down buttons disable while a PUT runs).
  let reorderBusy = $state(false);

  // Edit modal.
  let editOpen = $state(false);
  let editTitle = $state('');
  let editDescription = $state('');
  let editVisibility = $state('public');
  let editBusy = $state(false);
  let editError = $state<string | null>(null);

  const VISIBILITY_OPTIONS: SelectOption[] = [
    { value: 'public', label: 'Public — visible to everyone' },
    { value: 'private', label: 'Private — only me' }
  ];

  async function load() {
    loading = true;
    error = null;
    try {
      detail = await api<CollectionDetail>(`/collections/${encodeURIComponent(slug)}`);
      notFound = false;
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        notFound = true;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load the collection';
      }
    } finally {
      loading = false;
    }
  }

  onMount(load);

  // ---- owner actions -----------------------------------------------------

  async function addItem(): Promise<void> {
    const target = addSlug.trim();
    if (!target || !detail || addBusy) return;
    addBusy = true;
    actionError = null;
    try {
      // Resolve the slug → the statement UUID via the public detail —
      // which 404s drafts/closed statements, so the resolved id always
      // satisfies the items' visibility rule.
      const stmt = await api<StatementDetail>(`/statements/${encodeURIComponent(target)}`);
      detail = await api<CollectionDetail>(`/collections/${detail.slug}/items`, {
        method: 'POST',
        body: { statement_id: stmt.id }
      });
      addSlug = '';
    } catch (e) {
      actionError =
        e instanceof ApiError && e.status === 404
          ? `No published statement found for "${target}"`
          : e instanceof Error
            ? e.message
            : 'Failed to add the statement';
    } finally {
      addBusy = false;
    }
  }

  async function removeItem(item: CollectionItem): Promise<void> {
    if (!detail) return;
    actionError = null;
    try {
      await api(`/collections/${detail.slug}/items/${item.statement_id}`, { method: 'DELETE' });
      detail = {
        ...detail,
        items: detail.items.filter((i) => i.statement_id !== item.statement_id),
        item_count: Math.max(0, detail.item_count - 1)
      };
    } catch (e) {
      actionError = e instanceof Error ? e.message : 'Failed to remove the statement';
    }
  }

  /** Up/down reorder: swap locally, PUT the full visible list (the API
   * renumbers it), replace the page state from the authoritative response.
   * A failure resyncs from the server (never leaves a lie on screen). */
  async function moveItem(index: number, dir: -1 | 1): Promise<void> {
    if (!detail || reorderBusy) return;
    const target = index + dir;
    if (target < 0 || target >= detail.items.length) return;
    const ids = detail.items.map((i) => i.statement_id);
    [ids[index], ids[target]] = [ids[target], ids[index]];
    reorderBusy = true;
    actionError = null;
    try {
      detail = await api<CollectionDetail>(`/collections/${detail.slug}/items/order`, {
        method: 'PUT',
        body: { statement_ids: ids }
      });
    } catch (e) {
      actionError = e instanceof Error ? e.message : 'Failed to reorder the collection';
      await load();
    } finally {
      reorderBusy = false;
    }
  }

  function openEdit(): void {
    if (!detail) return;
    editTitle = detail.title;
    editDescription = detail.description;
    editVisibility = detail.visibility;
    editError = null;
    editOpen = true;
  }

  async function saveEdit(): Promise<void> {
    if (!detail) return;
    const title = editTitle.trim();
    if (!title) {
      editError = 'Give the collection a title';
      return;
    }
    editBusy = true;
    editError = null;
    try {
      const body: UpdateCollectionRequest = {
        title,
        description: editDescription.trim(),
        // The Select's bind:value is a string until submitted — the options
        // are exactly the API's enum labels, so the cast is safe.
        visibility: editVisibility as CollectionVisibility
      };
      detail = await api<CollectionDetail>(`/collections/${detail.slug}`, {
        method: 'PATCH',
        body
      });
      editOpen = false;
    } catch (e) {
      editError = e instanceof Error ? e.message : 'Failed to update the collection';
    } finally {
      editBusy = false;
    }
  }

  async function deleteCollection(): Promise<void> {
    if (!detail) return;
    if (
      !confirm(
        `Delete the collection "${detail.title}"?\n\nThe statements themselves are not affected — only this ordering.`
      )
    ) {
      return;
    }
    actionError = null;
    try {
      await api(`/collections/${detail.slug}`, { method: 'DELETE' });
      goto('/collections');
    } catch (e) {
      actionError = e instanceof Error ? e.message : 'Failed to delete the collection';
    }
  }

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }
</script>

<svelte:head>
  <title>{detail ? `${detail.title} — Prepass` : 'Collection — Prepass'}</title>
</svelte:head>

{#if loading}
  <p class="muted" role="status">Loading…</p>
{:else if error}
  <Alert tone="danger">{error}</Alert>
{:else if notFound || !detail}
  <Card>
    <h1>Not found</h1>
    <p class="muted">
      This collection doesn't exist, is private, or you don't have access to
      it. <a href="/collections">Browse collections</a>.
    </p>
  </Card>
{:else}
  <p class="back-link"><a href="/collections" class="muted">← Collections</a></p>

  <div class="coll-head">
    <div>
      <h1>{detail.title}</h1>
      <div class="coll-badges">
        {#if detail.is_official}
          <Badge tone="success">Official</Badge>
        {/if}
        {#if detail.visibility === 'private'}
          <Badge tone="neutral">Private</Badge>
        {/if}
        {#if isOwner}
          <Badge tone="accent">Yours</Badge>
        {/if}
      </div>
    </div>
    <div class="coll-head-actions">
      <!-- Phase 30: the practice entry point — the problems of the
           collection prefill the /practice start form (the session itself
           is private to the caller; anonymous visitors land on the login
           round-trip via the hub's auth gate). -->
      {#if detail.items.length > 0}
        <Button
          variant="secondary"
          size="sm"
          href={`/practice?collection=${encodeURIComponent(detail.slug)}`}
        >
          Practice these problems
        </Button>
      {/if}
      {#if isOwner}
        <div class="owner-actions">
          <Button variant="secondary" size="sm" onclick={openEdit}>Edit</Button>
          <Button variant="danger" size="sm" onclick={() => void deleteCollection()}>Delete</Button>
        </div>
      {/if}
    </div>
  </div>

  {#if detail.description}
    <p class="muted coll-desc">{detail.description}</p>
  {/if}

  <p class="muted coll-meta">
    {#if isOwner}You{:else}by <a href={`/u/${detail.owner_handle}`}>{detail.owner_handle}</a>{/if}
    · {detail.item_count} statement{detail.item_count === 1 ? '' : 's'} ·
    created {formatDate(detail.created_at)}
    {#if detail.updated_at !== detail.created_at}
      · updated {formatDate(detail.updated_at)}
    {/if}
  </p>

  {#if actionError}
    <Alert tone="danger">{actionError}</Alert>
  {/if}

  {#if isOwner}
    <div class="add-card">
    <Card>
      <h2>Add a statement</h2>
      <p class="muted add-note">
        Paste the statement's slug (the part after <code>/statements/</code>).
        Only published statements can join a collection.
      </p>
      <form
        class="add-form"
        onsubmit={(event) => {
          event.preventDefault();
          void addItem();
        }}
      >
        <Input
          bind:value={addSlug}
          label="Statement slug"
          placeholder="e.g. two-sum"
          aria-label="Statement slug"
        />
        <Button type="submit" disabled={addBusy || !addSlug.trim()}>
          {addBusy ? 'Adding…' : 'Add statement'}
        </Button>
      </form>
    </Card>
    </div>
  {/if}

  <h2>Statements</h2>
  {#if detail.items.length === 0}
    <EmptyState
      title="No statements in this collection yet"
      message={isOwner
        ? 'Add a statement by slug above — or use "Add to collection" on any statement page.'
        : 'This collection is empty.'}
    />
  {:else}
    <ul class="item-list">
      {#each detail.items as item, i (item.statement_id)}
        <li class="item-row">
          <span class="item-pos muted" aria-hidden="true">{i + 1}</span>
          <div class="item-info">
            <a class="item-title" href={`/statements/${item.statement.slug}`}>
              {item.statement.title}
            </a>
            <span class="muted item-meta">
              {item.statement.language.toUpperCase()} · {item.statement.io_mode} I/O · by
              <a href={`/u/${item.statement.author_handle}`}>{item.statement.author_handle}</a>
              · {item.statement.hidden_subtask_count} hidden subtask{item.statement.hidden_subtask_count === 1 ? '' : 's'}
            </span>
          </div>
          {#if isOwner}
            <div class="item-actions">
              <Button
                size="sm"
                variant="ghost"
                aria-label={`Move "${item.statement.title}" up`}
                title="Move up"
                disabled={i === 0 || reorderBusy}
                onclick={() => void moveItem(i, -1)}
              >↑</Button>
              <Button
                size="sm"
                variant="ghost"
                aria-label={`Move "${item.statement.title}" down`}
                title="Move down"
                disabled={i === detail.items.length - 1 || reorderBusy}
                onclick={() => void moveItem(i, 1)}
              >↓</Button>
              <Button
                size="sm"
                variant="secondary"
                onclick={() => void removeItem(item)}
              >Remove</Button>
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}

  {#if isOwner}
    <p class="muted order-note">
      Use the arrows to reorder — the order is saved automatically.
    </p>
  {/if}
{/if}

<Modal bind:open={editOpen} title="Edit collection">
  <div class="edit-form">
    <Input bind:value={editTitle} label="Title" maxlength={120} />
    <Textarea bind:value={editDescription} label="Description" rows={3} maxlength={2000} />
    <Select options={VISIBILITY_OPTIONS} bind:value={editVisibility} label="Visibility" />
    {#if editError}
      <Alert tone="danger">{editError}</Alert>
    {/if}
    <div class="edit-actions">
      <Button onclick={() => void saveEdit()} disabled={editBusy}>
        {editBusy ? 'Saving…' : 'Save changes'}
      </Button>
      <Button variant="ghost" onclick={() => { editOpen = false; }}>Cancel</Button>
    </div>
  </div>
</Modal>

<style>
  .back-link {
    margin: 0 0 4px;
  }
  .coll-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .coll-head h1 {
    margin: 0 0 var(--space-2);
    overflow-wrap: anywhere;
  }
  .coll-badges {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .owner-actions {
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .coll-head-actions {
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
    align-items: center;
  }
  .coll-desc {
    margin: var(--space-3) 0 0;
    overflow-wrap: anywhere;
  }
  .coll-meta {
    margin: var(--space-2) 0 0;
    font-size: 0.85rem;
  }
  .add-card {
    margin-top: var(--space-4);
  }
  .add-card h2 {
    margin: 0 0 var(--space-2);
    font-size: var(--text-lg);
  }
  .add-note {
    margin: 0 0 var(--space-3);
    font-size: 0.85rem;
  }
  .add-form {
    display: flex;
    align-items: flex-end;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .add-form > :global(.pp-field) {
    flex: 1 1 220px;
  }
  h2 {
    margin: var(--space-5) 0 var(--space-3);
  }
  .item-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .item-row {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-3) var(--space-4);
  }
  .item-pos {
    font-size: 0.85rem;
    min-width: 1.4em;
    text-align: right;
    flex-shrink: 0;
  }
  .item-info {
    display: grid;
    gap: 2px;
    min-width: 0;
    flex: 1;
  }
  .item-title {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .item-meta {
    font-size: 0.82rem;
  }
  .item-actions {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    flex-shrink: 0;
    flex-wrap: wrap;
    justify-content: flex-end;
  }
  .order-note {
    margin-top: var(--space-3);
    font-size: 0.82rem;
  }
  .edit-form {
    display: grid;
    gap: var(--space-3);
  }
  .edit-actions {
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  /* 375px: the action cluster wraps below the title rather than squashing
     it (flex-wrap on the row + min-width:0 on the info column). */
  @media (max-width: 480px) {
    .item-row {
      flex-wrap: wrap;
    }
    .item-actions {
      width: 100%;
      justify-content: flex-start;
    }
  }
</style>