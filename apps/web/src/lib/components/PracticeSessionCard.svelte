<script lang="ts">
  // PracticeSessionCard (Phase 30) — the session renderer shared by the
  // /practice hub (active card) and the /practice/sessions/{id} detail
  // (every state): header (status badge, budget, dates), the elapsed-vs-
  // budget progress, the FIXED problem list, and — once summarized — the
  // stored summary (per-problem bests + totals).
  //
  // Elapsed time: the server's `elapsed_seconds` is the baseline; an ACTIVE
  // session ticks locally (+1s per second — no browser/server clock skew).
  // Terminal sessions show the frozen elapsed.
  //
  // End/Abandon render ONLY when the callbacks are given (the hub + the
  // detail both pass them; the history never does). Both confirm first
  // (the repo's confirm() convention) and surface the parent's error.
  //
  // Token-driven, both themes, mobile-safe (the problem rows wrap at 375px).
  import type { PracticeSessionDetail } from '#lib/types';
  import { Badge, Button, Card, Table, type TableColumn } from '#lib/components/ui';

  let {
    session,
    onEnd = undefined,
    onAbandon = undefined,
    busy = false,
    error = null
  }: {
    session: PracticeSessionDetail;
    onEnd?: (() => void) | undefined;
    onAbandon?: (() => void) | undefined;
    busy?: boolean;
    error?: string | null;
  } = $props();

  const isActive = $derived(session.status === 'active');
  const budgetSeconds = $derived(session.time_budget_minutes * 60);

  // ---- the live elapsed tick (active sessions only) ----
  // The server's `elapsed_seconds` is the baseline; the local tick adds the
  // seconds since the fetch (no browser/server clock skew).
  //
  // The effect reads the `session` PROP itself (not just `isActive`): it
  // must re-run on EVERY prop replacement — including a still-active
  // REFETCH (the detail page's error path: a failed end/abandon calls
  // load(), which swaps in a fresh session object) — so `tick` resets
  // against the fresh server baseline instead of stacking on a stale
  // counter (the double-count this pin exists for). The cleanup clears the
  // timer on re-arm and unmount.
  let tick = $state(0);
  $effect(() => {
    const current = session; // read the prop: re-arms on every replacement
    tick = 0;
    if (current.status !== 'active') return;
    const timer = setInterval(() => {
      tick += 1;
    }, 1000);
    return () => clearInterval(timer);
  });
  const elapsedSeconds = $derived(isActive ? session.elapsed_seconds + tick : session.elapsed_seconds);
  const overBudget = $derived(elapsedSeconds > budgetSeconds);
  const progressPct = $derived(
    Math.min(100, Math.round((elapsedSeconds / Math.max(1, budgetSeconds)) * 100))
  );

  function formatDuration(totalSeconds: number): string {
    const s = Math.max(0, Math.floor(totalSeconds));
    const hours = Math.floor(s / 3600);
    const minutes = Math.floor((s % 3600) / 60);
    const seconds = s % 60;
    if (hours > 0) return `${hours}h ${minutes}m`;
    if (minutes > 0) return `${minutes}m ${seconds}s`;
    return `${seconds}s`;
  }

  function formatScore(score: number | null): string {
    return score === null ? '—' : `${score.toFixed(1)}%`;
  }

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleString();
  }

  function statusTone(): 'info' | 'success' | 'warning' {
    switch (session.status) {
      case 'active':
        return 'info';
      case 'summary':
        return 'success';
      case 'abandoned':
        return 'warning';
    }
  }

  function confirmEnd(): void {
    if (
      confirm(
        'End this practice session?\n\nThe summary (per-problem bests, elapsed time, scores) is computed and stored — the session cannot be resumed.'
      )
    ) {
      onEnd?.();
    }
  }

  function confirmAbandon(): void {
    if (
      confirm(
        'Abandon this practice session?\n\nNo summary is computed — the session simply stops. This cannot be undone.'
      )
    ) {
      onAbandon?.();
    }
  }

  const SUMMARY_COLUMNS: TableColumn[] = [
    { key: 'problem', label: 'Problem' },
    { key: 'attempts', label: 'Attempts', align: 'right' },
    { key: 'best', label: 'Best', align: 'right' },
    { key: 'submission', label: 'Best submission' }
  ];
</script>

<Card>
  <div class="ps-head">
    <h2>{isActive ? 'Practice session' : session.status === 'summary' ? 'Session summary' : 'Abandoned session'}</h2>
    <Badge tone={statusTone()}>{session.status}</Badge>
  </div>

  <p class="muted ps-meta">
    Budget {session.time_budget_minutes} min · started {formatDate(session.started_at)}
    {#if session.ended_at}
      · ended {formatDate(session.ended_at)}
    {/if}
  </p>

  <!-- Elapsed vs budget (the progress bar; over-budget turns warning). -->
  <div class="ps-progress-row">
    <span class="ps-elapsed">
      {formatDuration(elapsedSeconds)} elapsed{#if isActive} of {session.time_budget_minutes} min{/if}
    </span>
    {#if isActive && overBudget}
      <Badge tone="warning">Over budget</Badge>
    {/if}
  </div>
  <div
    class="ps-progress"
    role="progressbar"
    aria-valuemin="0"
    aria-valuemax="100"
    aria-valuenow={progressPct}
    aria-label="Session time used"
  >
    <div
      class="ps-progress-fill"
      class:over={overBudget}
      style="width: {progressPct}%"
    ></div>
  </div>

  {#if error}
    <div class="ps-error">
      <p class="error-text" role="alert">{error}</p>
    </div>
  {/if}

  {#if isActive && (onEnd || onAbandon)}
    <div class="ps-actions">
      {#if onEnd}
        <Button onclick={confirmEnd} disabled={busy}>
          {busy ? 'Working…' : 'End session'}
        </Button>
      {/if}
      {#if onAbandon}
        <Button variant="danger" onclick={confirmAbandon} disabled={busy}>Abandon</Button>
      {/if}
    </div>
  {/if}

  <h3 class="ps-section-title">Problems ({session.items.length})</h3>
  <ul class="ps-items">
    {#each session.items as item (item.statement_id)}
      <li class="ps-item">
        <span class="ps-item-pos muted" aria-hidden="true">{item.position + 1}</span>
        <div class="ps-item-info">
          <a class="ps-item-title" href={`/statements/${item.statement.slug}`}>
            {item.statement.title}
          </a>
          <span class="muted ps-item-meta">
            {item.statement.language.toUpperCase()} · {item.statement.io_mode} I/O
          </span>
        </div>
        {#if isActive && !item.statement.closed_at}
          <Button size="sm" variant="secondary" href={`/statements/${item.statement.slug}/submit`}>
            Solve
          </Button>
        {/if}
      </li>
    {/each}
  </ul>

  {#if session.summary}
    {@const summary = session.summary}
    <h3 class="ps-section-title">Summary</h3>
    <p class="muted ps-summary-meta">
      {formatDuration(summary.elapsed_seconds)} elapsed ·
      total {summary.total_score.toFixed(1)}% ·
      average {summary.average_score.toFixed(1)}% ·
      {summary.problems_scored}/{summary.problems.length} problems scored ·
      {summary.attempts} attempt{summary.attempts === 1 ? '' : 's'}
    </p>
    <div class="ps-table-scroll">
      <Table
        columns={SUMMARY_COLUMNS}
        rows={summary.problems}
        rowKey={(row) => row.statement_id}
      >
        {#snippet cell(row)}
          <td>
            <a href={`/statements/${encodeURIComponent(row.statement_slug)}`}>
              {row.statement_title}
            </a>
          </td>
          <td class="pp-table__right">{row.attempts}</td>
          <td class="pp-table__right">{formatScore(row.best_score)}</td>
          <td>
            {#if row.best_submission_id}
              <a href={`/submissions/${row.best_submission_id}`}>
                View
              </a>
            {:else}
              <span class="muted">not scored</span>
            {/if}
          </td>
        {/snippet}
      </Table>
    </div>
  {/if}
</Card>

<style>
  .ps-head {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .ps-head h2 {
    margin: 0;
  }
  .ps-meta {
    margin: var(--space-2) 0 0;
    font-size: 0.85rem;
  }
  .ps-progress-row {
    margin-top: var(--space-3);
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .ps-elapsed {
    font-size: 0.9rem;
    font-weight: 600;
  }
  .ps-progress {
    margin-top: var(--space-2);
    height: 8px;
    border-radius: var(--radius-full);
    background: var(--color-subtle-bg);
    border: 1px solid var(--color-border);
    overflow: hidden;
  }
  .ps-progress-fill {
    height: 100%;
    background: var(--color-accent);
    border-radius: var(--radius-full);
    transition: width 0.4s ease;
  }
  .ps-progress-fill.over {
    background: var(--color-warning);
  }
  @media (prefers-reduced-motion: reduce) {
    .ps-progress-fill {
      transition: none;
    }
  }
  .ps-error {
    margin-top: var(--space-3);
  }
  .error-text {
    margin: 0;
    color: var(--color-danger);
    font-size: 0.9rem;
  }
  .ps-actions {
    margin-top: var(--space-4);
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .ps-section-title {
    margin: var(--space-5) 0 var(--space-2);
    font-size: var(--text-base);
  }
  .ps-items {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .ps-item {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    background: var(--color-surface-sunken);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-2) var(--space-3);
  }
  .ps-item-pos {
    font-size: 0.85rem;
    min-width: 1.4em;
    text-align: right;
    flex-shrink: 0;
  }
  .ps-item-info {
    display: grid;
    gap: 2px;
    min-width: 0;
    flex: 1;
  }
  .ps-item-title {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .ps-item-meta {
    font-size: 0.82rem;
  }
  .ps-summary-meta {
    margin: 0 0 var(--space-3);
    font-size: 0.85rem;
  }
  .ps-table-scroll {
    overflow-x: auto;
  }
  /* 375px: the Solve button wraps below the problem info. */
  @media (max-width: 480px) {
    .ps-item {
      flex-wrap: wrap;
    }
  }
</style>
