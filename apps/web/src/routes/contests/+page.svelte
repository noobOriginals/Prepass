<script lang="ts">
  // Contests list (Phase 31 — roadmap 5: competitive programming features,
  // final category).
  //
  // The public surface: public contests for everyone, the caller's own
  // (including private ones) + admins see all — the API's list is
  // visibility-filtered (GET /api/contests). Kit cards + the EmptyState for
  // none; "Create contest" (authenticated) opens the create modal. Route
  // convention: onMount fetch (no load functions — the repo's pattern; the
  // page re-fetches per navigation like every other page).
  //
  // The card carries the public data only (status/window/problem-count —
  // the API never sends hidden data on this surface). Status badges + the
  // window text are computed client-side from the row's status + window
  // (the server's authoritative `window_state` rides the DETAIL DTO).
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { api, ApiError } from '#lib/api';
  import { getToken, me } from '#lib/auth';
  import type {
    AuthUser,
    ContestSummary,
    ContestVisibility,
    CreateContestRequest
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

  let contests = $state<ContestSummary[] | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let currentUser = $state<AuthUser | null>(null);
  const authed = $derived(!!currentUser);

  // The create modal.
  let createOpen = $state(false);
  let newTitle = $state('');
  let newSlug = $state('');
  let newDescription = $state('');
  let newStartsAt = $state('');
  let newEndsAt = $state('');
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
      contests = await api<ContestSummary[]>('/contests');
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load contests';
    } finally {
      loading = false;
    }
  }

  onMount(load);

  /** The status badge (label + tone) for a listing row — computed from the
   *  status + the window (the server's window_state rides the detail; the
   *  card's badge is a client-side read of the same data). */
  function statusBadge(c: ContestSummary): { label: string; tone: 'neutral' | 'accent' | 'success' | 'danger' } {
    const now = Date.now();
    const starts = new Date(c.starts_at).getTime();
    const ends = new Date(c.ends_at).getTime();
    switch (c.status) {
      case 'draft':
        return { label: 'Draft', tone: 'neutral' };
      case 'published':
        if (now < starts) return { label: 'Scheduled', tone: 'accent' };
        if (now <= ends) return { label: 'Live', tone: 'success' };
        return { label: 'Ended', tone: 'neutral' };
      case 'finished':
        return { label: 'Finished', tone: 'neutral' };
      case 'cancelled':
        return { label: 'Cancelled', tone: 'danger' };
    }
  }

  /** The window text for a card — "MMM d, HH:mm – HH:mm" (same-day) or the
   *  full pair across days. Locale-driven (the visitor's clock). */
  function formatWindow(startsAt: string, endsAt: string): string {
    const starts = new Date(startsAt);
    const ends = new Date(endsAt);
    const dateOpts: Intl.DateTimeFormatOptions = { month: 'short', day: 'numeric' };
    const timeOpts: Intl.DateTimeFormatOptions = { hour: '2-digit', minute: '2-digit' };
    const sameDay = starts.toDateString() === ends.toDateString();
    const startText = `${starts.toLocaleDateString(undefined, dateOpts)}, ${starts.toLocaleTimeString(undefined, timeOpts)}`;
    const endText = sameDay
      ? ends.toLocaleTimeString(undefined, timeOpts)
      : `${ends.toLocaleDateString(undefined, dateOpts)}, ${ends.toLocaleTimeString(undefined, timeOpts)}`;
    return `${startText} – ${endText}`;
  }

  function openCreate(): void {
    newTitle = '';
    newSlug = '';
    newDescription = '';
    // Sensible defaults: the window starts one hour from now and runs for
    // three (the visitor's local clock — datetime-local is local by
    // design; the API stores UTC instants).
    const start = new Date(Date.now() + 60 * 60 * 1000);
    const end = new Date(Date.now() + 4 * 60 * 60 * 1000);
    newStartsAt = toLocalInputValue(start);
    newEndsAt = toLocalInputValue(end);
    newVisibility = 'public';
    createError = null;
    createOpen = true;
  }

  /** A Date → the `datetime-local` input's value (local time, no seconds). */
  function toLocalInputValue(d: Date): string {
    const pad = (n: number) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
  }

  async function createContest(): Promise<void> {
    const title = newTitle.trim();
    if (!title) {
      createError = 'Give the contest a title';
      return;
    }
    if (!newStartsAt || !newEndsAt) {
      createError = 'Set the contest window (start + end)';
      return;
    }
    const starts = new Date(newStartsAt);
    const ends = new Date(newEndsAt);
    if (Number.isNaN(starts.getTime()) || Number.isNaN(ends.getTime())) {
      createError = 'The window is not a valid date/time';
      return;
    }
    if (ends <= starts) {
      createError = 'The end must be after the start';
      return;
    }
    createBusy = true;
    createError = null;
    try {
      const body: CreateContestRequest = {
        title,
        // datetime-local values are local instants — Date.toISOString()
        // converts them to the UTC RFC 3339 the API expects.
        starts_at: starts.toISOString(),
        ends_at: ends.toISOString(),
        visibility: newVisibility as ContestVisibility
      };
      const slug = newSlug.trim();
      if (slug) body.slug = slug;
      const description = newDescription.trim();
      if (description) body.description_md = description;
      const created = await api<ContestSummary>('/contests', { method: 'POST', body });
      // The new contest leads into its detail page (the management surface
      // lives there — schedule, problems, publish).
      goto(`/contests/${created.slug}`);
    } catch (e) {
      createError =
        e instanceof ApiError && e.status === 409
          ? 'That slug is already in use'
          : e instanceof Error
            ? e.message
            : 'Failed to create the contest';
    } finally {
      createBusy = false;
    }
  }
</script>

<svelte:head><title>Contests — Prepass</title></svelte:head>

<div class="page-head">
  <div>
    <h1>Contests</h1>
    <p class="muted">
      Scheduled programming contests — public contests for everyone, plus your
      own when you're signed in.
    </p>
  </div>
  {#if authed}
    <Button onclick={openCreate}>Create contest</Button>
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
{:else if !contests || contests.length === 0}
  <EmptyState
    title="No contests yet"
    message={authed
      ? 'Create your first contest — schedule a window, add the problems, publish, and let everyone compete.'
      : 'Public contests will appear here. Sign in to create your own.'}
  >
    {#if authed}
      <Button onclick={openCreate}>Create contest</Button>
    {:else}
      <Button href="/login" variant="secondary">Sign in</Button>
    {/if}
  </EmptyState>
{:else}
  <div class="card-list">
    {#each contests as c (c.slug)}
      <div class="contest-card">
        <Card>
          <div class="contest-head">
            <h2 class="contest-title">
              <a href={`/contests/${c.slug}`}>{c.title}</a>
            </h2>
            <div class="contest-badges">
              <Badge tone={statusBadge(c).tone}>{statusBadge(c).label}</Badge>
              {#if c.visibility === 'private'}
                <Badge tone="neutral">Private</Badge>
              {/if}
              {#if c.is_manager}
                <Badge tone="accent">You manage this</Badge>
              {/if}
            </div>
          </div>
          <p class="muted contest-meta">
            {formatWindow(c.starts_at, c.ends_at)} ·
            {c.problem_count} problem{c.problem_count === 1 ? '' : 's'} ·
            by {c.creator_handle}
          </p>
        </Card>
      </div>
    {/each}
  </div>
{/if}

<Modal bind:open={createOpen} title="Create contest">
  <div class="create-form">
    <Input
      bind:value={newTitle}
      label="Title"
      placeholder="e.g. December Warmup"
      maxlength={120}
    />
    <Input
      bind:value={newSlug}
      label="Slug (optional)"
      placeholder="auto-generated from the title if empty"
      maxlength={64}
    />
    <Textarea
      bind:value={newDescription}
      label="Description (optional, markdown)"
      placeholder="Rules, format, anything competitors should know…"
      rows={3}
      maxlength={2000}
    />
    <div class="window-row">
      <Input
        bind:value={newStartsAt}
        label="Starts at"
        type="datetime-local"
        required
      />
      <Input
        bind:value={newEndsAt}
        label="Ends at"
        type="datetime-local"
        required
      />
    </div>
    <Select options={VISIBILITY_OPTIONS} bind:value={newVisibility} label="Visibility" />
    {#if createError}
      <Alert tone="danger">{createError}</Alert>
    {:else}
      <p class="muted create-note">
        The contest starts as a DRAFT — add the problems, then publish when
        the schedule is set. You can edit everything while it's a draft; the
        window + problems lock once it's published.
      </p>
    {/if}
    <div class="create-actions">
      <Button onclick={() => void createContest()} disabled={createBusy}>
        {createBusy ? 'Creating…' : 'Create contest'}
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
  .contest-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
    margin: 0 0 var(--space-2);
  }
  .contest-title {
    margin: 0;
    font-size: var(--text-lg);
    overflow-wrap: anywhere;
  }
  .contest-badges {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .contest-meta {
    margin: 0;
    font-size: 0.85rem;
  }
  .create-form {
    display: grid;
    gap: var(--space-3);
  }
  .window-row {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-3);
  }
  .create-note {
    margin: 0;
    font-size: 0.85rem;
  }
  .create-actions {
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  /* 375px: the window inputs stack instead of squashing. */
  @media (max-width: 480px) {
    .window-row {
      grid-template-columns: 1fr;
    }
  }
</style>
