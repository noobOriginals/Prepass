<script lang="ts">
  // Practice hub (Phase 30) — the session surface for authenticated users:
  //
  //   * the ACTIVE session (when one exists): the shared
  //     PracticeSessionCard (problems, elapsed-vs-budget progress, End /
  //     Abandon) — the canonical active view also lives at
  //     /practice/sessions/{id};
  //   * the START form (when none): the time budget (minutes, 5..=480) +
  //     the problem picker (the documented lean UX — a search over the
  //     public statement list, "pick problems (browse/collection)"; the
  //     collection prefill rides ?collection={slug} from the collection
  //     pages' "Practice these problems" button);
  //   * the HISTORY (always): the caller's sessions, newest first,
  //     paginated — each row links to its detail (the summary view).
  //
  // Route convention: onMount fetch (no load functions — the repo's
  // pattern). Auth gate: /login?next= (the account page's shape — the
  // collection prefill survives the sign-in round-trip).
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { api, ApiError, getToken } from '#lib/api';
  import PracticeSessionCard from '#lib/components/PracticeSessionCard.svelte';
  import type {
    CollectionDetail,
    Page,
    PracticeSessionDetail,
    PracticeSessionHistoryItem,
    StatementSummary
  } from '#lib/types';
  import {
    Alert,
    Badge,
    Button,
    Card,
    EmptyState,
    Input,
    Pagination,
    Skeleton,
    Table,
    type TableColumn
  } from '#lib/components/ui';

  // The documented bounds (mirrors the API's — the server is authoritative).
  const MIN_BUDGET = 5;
  const MAX_BUDGET = 480;
  const MAX_PICKS = 20;
  /** The picker's result page size (the browse list is paginated too). */
  const PICKER_PER_PAGE = 10;

  let current = $state<PracticeSessionDetail | null>(null);
  let currentLoading = $state(true);
  let history = $state<Page<PracticeSessionHistoryItem> | null>(null);
  let historyLoading = $state(true);
  let historyPage = $state(1);
  const historyPerPage = 10;

  // ---- the start form ----
  let budget = $state('60');
  let picked = $state<StatementSummary[]>([]);
  let startError = $state<string | null>(null);
  let starting = $state(false);

  // ---- the picker ----
  let searchQuery = $state('');
  let searchResults = $state<StatementSummary[]>([]);
  let searchLoading = $state(false);
  let searchError = $state<string | null>(null);
  let searchDone = $state(false);

  let actionError = $state<string | null>(null);
  let actionBusy = $state(false);

  onMount(async () => {
    if (!getToken()) {
      const { pathname, search } = window.location;
      goto(`/login?next=${encodeURIComponent(pathname + search)}`);
      return;
    }
    await Promise.all([loadCurrent(), loadHistory()]);
    // The collection prefill (?collection={slug} — the collection pages'
    // "Practice these problems" button): seed the picker with the
    // collection's visible statements. A failed fetch (private/missing)
    // degrades to the empty picker (the error surfaces below).
    const collectionSlug = page.url.searchParams.get('collection');
    if (collectionSlug && !current) {
      await prefillFromCollection(collectionSlug);
    }
    // The picker's initial results (the newest statements) — only when the
    // start form is actually on screen (no active session).
    if (!current) {
      await searchStatements('');
    }
  });

  async function loadCurrent(): Promise<void> {
    currentLoading = true;
    try {
      current = await api<PracticeSessionDetail | null>('/practice/sessions/current');
    } catch {
      current = null;
    } finally {
      currentLoading = false;
    }
  }

  async function loadHistory(): Promise<void> {
    historyLoading = true;
    try {
      history = await api<Page<PracticeSessionHistoryItem>>(
        `/practice/sessions?page=${historyPage}&per_page=${historyPerPage}`
      );
    } catch {
      history = null;
    } finally {
      historyLoading = false;
    }
  }

  async function prefillFromCollection(slug: string): Promise<void> {
    try {
      const collection = await api<CollectionDetail>(
        `/collections/${encodeURIComponent(slug)}`
      );
      const known = new Set(picked.map((s) => s.slug));
      for (const item of collection.items) {
        if (!known.has(item.statement.slug)) {
          picked = [...picked, item.statement];
          known.add(item.statement.slug);
        }
      }
      if (picked.length > MAX_PICKS) {
        picked = picked.slice(0, MAX_PICKS);
      }
    } catch (e) {
      startError =
        e instanceof ApiError && e.status === 404
          ? `The collection "${slug}" was not found (or is private).`
          : e instanceof Error
            ? e.message
            : 'Failed to load the collection';
    }
  }

  // ---- the picker ----

  async function searchStatements(query: string): Promise<void> {
    searchLoading = true;
    searchError = null;
    try {
      const data = await api<Page<StatementSummary>>(
        `/statements?q=${encodeURIComponent(query)}&per_page=${PICKER_PER_PAGE}`
      );
      searchResults = data.items;
      searchDone = true;
    } catch (e) {
      searchError = e instanceof Error ? e.message : 'Failed to search statements';
      searchResults = [];
      searchDone = true;
    } finally {
      searchLoading = false;
    }
  }

  function onSearchSubmit(event: Event): void {
    event.preventDefault();
    void searchStatements(searchQuery.trim());
  }

  function addPick(statement: StatementSummary): void {
    startError = null;
    if (picked.length >= MAX_PICKS) {
      startError = `A session holds at most ${MAX_PICKS} problems`;
      return;
    }
    if (picked.some((s) => s.slug === statement.slug)) return;
    picked = [...picked, statement];
  }

  function removePick(slug: string): void {
    picked = picked.filter((s) => s.slug !== slug);
  }

  const budgetNumber = $derived(Number(budget));
  const budgetValid = $derived(
    Number.isInteger(budgetNumber) &&
      budgetNumber >= MIN_BUDGET &&
      budgetNumber <= MAX_BUDGET
  );
  const canStart = $derived(budgetValid && picked.length > 0 && !starting);

  async function startSession(): Promise<void> {
    if (!canStart) return;
    starting = true;
    startError = null;
    try {
      const created = await api<PracticeSessionDetail>('/practice/sessions', {
        method: 'POST',
        body: {
          time_budget_minutes: budgetNumber,
          statement_slugs: picked.map((s) => s.slug)
        }
      });
      goto(`/practice/sessions/${created.id}`);
    } catch (e) {
      startError = e instanceof Error ? e.message : 'Failed to start the session';
      // A 409 means the one-active rule fired (a session appeared/ended
      // elsewhere) — resync the hub rather than leaving a stale form.
      if (e instanceof ApiError && e.status === 409) {
        await loadCurrent();
        await loadHistory();
      }
      starting = false;
    }
  }

  // ---- the active session actions ----

  async function endSession(): Promise<void> {
    if (!current || actionBusy) return;
    actionBusy = true;
    actionError = null;
    try {
      await api(`/practice/sessions/${current.id}/end`, { method: 'POST' });
      await loadCurrent();
      await loadHistory();
    } catch (e) {
      actionError = e instanceof Error ? e.message : 'Failed to end the session';
    } finally {
      actionBusy = false;
    }
  }

  async function abandonSession(): Promise<void> {
    if (!current || actionBusy) return;
    actionBusy = true;
    actionError = null;
    try {
      await api(`/practice/sessions/${current.id}/abandon`, { method: 'POST' });
      await loadCurrent();
      await loadHistory();
    } catch (e) {
      actionError = e instanceof Error ? e.message : 'Failed to abandon the session';
    } finally {
      actionBusy = false;
    }
  }

  function goToHistoryPage(next: number): void {
    historyPage = next;
    void loadHistory();
  }

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }

  function statusTone(status: string): 'info' | 'success' | 'warning' {
    switch (status) {
      case 'active':
        return 'info';
      case 'summary':
        return 'success';
      default:
        return 'warning';
    }
  }

  const HISTORY_COLUMNS: TableColumn[] = [
    { key: 'status', label: 'Status' },
    { key: 'started', label: 'Started' },
    { key: 'budget', label: 'Budget', align: 'right' },
    { key: 'problems', label: 'Problems', align: 'right' },
    { key: 'result', label: 'Result', align: 'right' },
    { key: 'view', label: '' }
  ];

  const historyPages = $derived(
    history ? Math.max(1, Math.ceil(history.total / historyPerPage)) : 1
  );
</script>

<svelte:head><title>Practice — Prepass</title></svelte:head>

<h1>Practice</h1>
<p class="muted practice-intro">
  Timed practice sessions: pick problems, set a time budget, solve at your own
  pace. Submissions you make during a session count toward its summary —
  per-problem bests, elapsed time and scores.
</p>

{#if currentLoading}
  <Card><Skeleton /></Card>
{:else if current}
  {#if actionError}
    <Alert tone="danger">{actionError}</Alert>
  {/if}
  <PracticeSessionCard
    session={current}
    busy={actionBusy}
    onEnd={endSession}
    onAbandon={abandonSession}
  />
{:else}
  <!-- The start form (no active session — the one-active-per-user rule). -->
  <div class="start-card">
  <Card>
    <h2>Start a practice session</h2>

    <div class="budget-row">
      <div class="budget-field">
        <Input
          bind:value={budget}
          type="number"
          label="Time budget (minutes)"
          min={MIN_BUDGET}
          max={MAX_BUDGET}
          step={5}
        />
      </div>
      <div class="budget-presets" role="group" aria-label="Budget presets">
        {#each [30, 60, 90, 120] as preset}
          <Button
            size="sm"
            variant={String(budgetNumber) === String(preset) ? 'primary' : 'secondary'}
            onclick={() => { budget = String(preset); }}
          >
            {preset}m
          </Button>
        {/each}
      </div>
    </div>
    {#if !budgetValid}
      <p class="muted budget-hint">
        The budget is a whole number of minutes between {MIN_BUDGET} and {MAX_BUDGET}.
      </p>
    {/if}

    <h3 class="picker-title">Pick problems ({picked.length}/{MAX_PICKS})</h3>
    <form class="picker-search" onsubmit={onSearchSubmit}>
      <Input
        bind:value={searchQuery}
        type="search"
        label="Search statements"
        placeholder="Search by title…"
        aria-label="Search statements"
      />
      <Button type="submit" disabled={searchLoading}>
        {searchLoading ? 'Searching…' : 'Search'}
      </Button>
    </form>

    {#if searchError}
      <Alert tone="danger">{searchError}</Alert>
    {:else if searchLoading}
      <p class="muted" role="status">Searching…</p>
    {:else if searchDone && searchResults.length === 0}
      <p class="muted">No statements match “{searchQuery}”.</p>
    {:else}
      <ul class="picker-results">
        {#each searchResults as stmt (stmt.slug)}
          {@const alreadyPicked = picked.some((s) => s.slug === stmt.slug)}
          <li class="picker-row">
            <div class="picker-info">
              <a href={`/statements/${stmt.slug}`}>{stmt.title}</a>
              <span class="muted picker-meta">
                {stmt.language.toUpperCase()} · {stmt.io_mode} I/O
              </span>
            </div>
            <Button
              size="sm"
              variant={alreadyPicked ? 'secondary' : 'primary'}
              disabled={alreadyPicked || (picked.length >= MAX_PICKS && !alreadyPicked)}
              onclick={() => addPick(stmt)}
            >
              {alreadyPicked ? 'Added' : 'Add'}
            </Button>
          </li>
        {/each}
      </ul>
    {/if}

    {#if picked.length > 0}
      <h3 class="picker-title">In this session</h3>
      <ul class="picked-list">
        {#each picked as stmt, i (stmt.slug)}
          <li class="picked-row">
            <span class="muted picked-pos" aria-hidden="true">{i + 1}</span>
            <a class="picked-title" href={`/statements/${stmt.slug}`}>{stmt.title}</a>
            <Button
              size="sm"
              variant="ghost"
              aria-label={`Remove "${stmt.title}" from the session`}
              onclick={() => removePick(stmt.slug)}
            >Remove</Button>
          </li>
        {/each}
      </ul>
    {/if}

    {#if startError}
      <Alert tone="danger">{startError}</Alert>
    {/if}

    <div class="start-row">
      <Button onclick={startSession} disabled={!canStart}>
        {starting ? 'Starting…' : 'Start session'}
      </Button>
      <span class="muted start-note">
        The problems are fixed at start — you can end or abandon the session,
        but not change its list.
      </span>
    </div>
  </Card>
  </div>
{/if}

<h2 class="history-title">Session history</h2>
{#if historyLoading}
  <Card><Skeleton /></Card>
{:else if !history || history.items.length === 0}
  <EmptyState
    title="No practice sessions yet"
    message="Start one above — pick problems, set a budget, and solve at your own pace."
  />
{:else}
  <div class="history-scroll">
    <Table
      columns={HISTORY_COLUMNS}
      rows={history.items}
      rowKey={(row) => row.id}
    >
      {#snippet cell(row)}
        <td><Badge tone={statusTone(row.status)}>{row.status}</Badge></td>
        <td>{formatDate(row.started_at)}</td>
        <td class="pp-table__right">{row.time_budget_minutes}m</td>
        <td class="pp-table__right">{row.item_count}</td>
        <td class="pp-table__right">
          {#if row.summary}
            {row.summary.total_score.toFixed(1)}%
          {:else}
            <span class="muted">—</span>
          {/if}
        </td>
        <td><a href={`/practice/sessions/${row.id}`}>View</a></td>
      {/snippet}
    </Table>
  </div>
  {#if historyPages > 1}
    <Pagination
      bind:page={historyPage}
      pageCount={historyPages}
      onchange={goToHistoryPage}
      label="Practice session pages"
    />
  {/if}
{/if}

<style>
  .practice-intro {
    margin-top: 0;
  }
  .start-card {
    margin-top: var(--space-4);
  }
  .budget-row {
    display: flex;
    align-items: flex-end;
    gap: var(--space-3);
    flex-wrap: wrap;
    margin-top: var(--space-3);
  }
  .budget-field {
    flex: 0 1 220px;
  }
  .budget-presets {
    display: flex;
    gap: var(--space-1);
    flex-wrap: wrap;
    padding-bottom: 2px;
  }
  .budget-hint {
    margin: var(--space-2) 0 0;
    font-size: 0.82rem;
  }
  .picker-title {
    margin: var(--space-5) 0 var(--space-2);
    font-size: var(--text-base);
  }
  .picker-search {
    display: flex;
    align-items: flex-end;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .picker-search > :global(.pp-field) {
    flex: 1 1 220px;
  }
  .picker-results,
  .picked-list {
    list-style: none;
    margin: var(--space-3) 0 0;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .picker-row,
  .picked-row {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    background: var(--color-surface-sunken);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-2) var(--space-3);
  }
  .picker-info {
    display: grid;
    gap: 2px;
    min-width: 0;
    flex: 1;
  }
  .picker-meta {
    font-size: 0.82rem;
  }
  .picked-pos {
    font-size: 0.85rem;
    min-width: 1.4em;
    text-align: right;
    flex-shrink: 0;
  }
  .picked-title {
    font-weight: 600;
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .start-row {
    margin-top: var(--space-4);
    display: flex;
    align-items: center;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .start-note {
    font-size: 0.82rem;
  }
  .history-title {
    margin: var(--space-8) 0 var(--space-3);
  }
  .history-scroll {
    overflow-x: auto;
  }
  /* 375px: the picker rows wrap (the Add/Remove button drops below). */
  @media (max-width: 480px) {
    .picker-row,
    .picked-row {
      flex-wrap: wrap;
    }
  }
</style>
