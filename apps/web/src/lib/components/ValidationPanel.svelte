<script lang="ts">
  // Validation panel (Phase 20): the author's "Validate" action — enqueues
  // an on-demand validation (reference solutions vs ALL subtasks, the
  // example included; the same pipeline the curation auto-check runs,
  // without a curation request), polls the latest validation status, and
  // renders the outcome:
  //
  //   * passed/failed — per-subtask REFERENCE TIMINGS table (kit Table;
  //     timing vs time_target — a reference that exceeds a subtask's time
  //     target is flagged even when the check passes) + the failure detail
  //     (which subtask, which solution, why);
  //   * error — the check could not complete (detail.reason).
  //
  // Kit + tokens + both themes (scoped styles consume the --color-* /
  // --space-* pairs like every Phase 13/14 component). Owner-gated data —
  // the panel only ever renders on the author's edit page.
  import { onDestroy, onMount } from 'svelte';
  import { api, ApiError } from '#lib/api';
  import { Alert, Badge, Button, Card, Table, type TableColumn } from '#lib/components/ui';
  import type { AuthorStatement, StatementValidation } from '#lib/types';

  let { statement }: { statement: AuthorStatement } = $props();

  let latest = $state<StatementValidation | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let pollTimer: ReturnType<typeof setTimeout> | null = null;
  let pollAttempts = 0;
  let disposed = false;

  // Validation runs the reference solutions — without one there is nothing
  // to check (the API answers 400 then; disable the button instead).
  const noSolutions = $derived(statement.reference_solutions.length === 0);
  const running = $derived(latest?.status === 'running');

  // Polling: while a validation is running, re-fetch every 1.5 s — bounded
  // (~5 min) so a stranded row (worker down) stops the polling instead of
  // spinning forever; the row reaches a terminal state via the worker's
  // recovery/reaper paths (Phase 11/20), and the author can reload.
  const POLL_INTERVAL_MS = 1500;
  const POLL_MAX_ATTEMPTS = 200;

  // ---- flattened timing rows (per subtask × solution) ---------------------

  interface TimingRow {
    key: string;
    position: number;
    isExample: boolean;
    solutionIndex: number;
    language: string;
    verdict: string;
    timeMs: number | null;
    targetMs: number | null;
    exceeds: boolean;
  }

  function buildTimingRows(results: StatementValidation['per_subtask']): TimingRow[] {
    if (!results) return [];
    const rows: TimingRow[] = [];
    for (const st of results) {
      // The target comes from the validation record itself (recorded at
      // validation time — correct even if the statement was edited after).
      for (const r of st.results) {
        rows.push({
          key: `${st.position}-${r.solution_index}`,
          position: st.position,
          isExample: st.is_example,
          solutionIndex: r.solution_index,
          language: r.language,
          verdict: r.verdict,
          timeMs: r.time_ms,
          targetMs: st.time_target_ms,
          exceeds: r.exceeds_time_target
        });
      }
    }
    return rows;
  }

  const timingRows = $derived<TimingRow[]>(buildTimingRows(latest?.per_subtask ?? null));

  const overTargetCount = $derived(timingRows.filter((r) => r.exceeds).length);

  const TABLE_COLUMNS: TableColumn[] = [
    { key: 'subtask', label: 'Subtask' },
    { key: 'solution', label: 'Solution' },
    { key: 'verdict', label: 'Verdict' },
    { key: 'time', label: 'Time (ms)', align: 'right' },
    { key: 'target', label: 'Target (ms)', align: 'right' },
    { key: 'status', label: 'Status' }
  ];

  // ---- API flow ------------------------------------------------------------

  async function loadLatest(): Promise<boolean> {
    // Returns true when the loaded validation is still running (keep
    // polling). A 404 means "never validated" — not an error.
    try {
      latest = await api<StatementValidation>(`/author/statements/${statement.slug}/validation`);
      return latest.status === 'running';
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        latest = null;
        return false;
      }
      error = e instanceof Error ? e.message : 'Failed to load validation status';
      return false;
    }
  }

  function schedulePoll() {
    if (disposed) return;
    if (pollTimer !== null) clearTimeout(pollTimer);
    pollTimer = setTimeout(async () => {
      pollTimer = null;
      if (disposed) return;
      if (!running || pollAttempts >= POLL_MAX_ATTEMPTS) return;
      pollAttempts += 1;
      const keepPolling = await loadLatest();
      if (keepPolling && !disposed) schedulePoll();
    }, POLL_INTERVAL_MS);
  }

  onMount(async () => {
    const keepPolling = await loadLatest();
    loading = false;
    if (disposed) return;
    if (keepPolling) {
      pollAttempts = 1;
      schedulePoll();
    }
  });

  onDestroy(() => {
    disposed = true;
    if (pollTimer !== null) clearTimeout(pollTimer);
  });

  async function validate() {
    if (busy || running || noSolutions) return;
    busy = true;
    error = null;
    try {
      latest = await api<StatementValidation>(`/author/statements/${statement.slug}/validate`, {
        method: 'POST'
      });
      pollAttempts = 0;
      schedulePoll();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Validation failed to start';
    } finally {
      busy = false;
    }
  }

  function verdictLabel(verdict: string): string {
    return verdict.replaceAll('_', ' ');
  }
</script>

<Card class="validation-panel">
  <h2>Validation</h2>
  <p class="muted panel-note">
    Run your reference solutions against every subtask (the example included) in the
    sandbox — the same check the curation auto-check runs, without a curation
    request. Results show per-subtask reference timings.
  </p>

  <div class="val-actions">
    <Button
      onclick={validate}
      disabled={busy || running || noSolutions}
      title={noSolutions ? 'Add a reference solution first — validation runs them against every subtask' : undefined}
    >
      {busy ? 'Starting…' : running ? 'Validating…' : 'Validate'}
    </Button>
    {#if running}
      <span class="muted val-running-note" role="status">
        Validation running — this usually takes a moment…
      </span>
    {/if}
  </div>

  {#if error}
    <Alert tone="danger">{error}</Alert>
  {/if}

  {#if loading}
    <p class="muted panel-note">Loading validation status…</p>
  {:else if latest}
    <p class="val-status">
      <Badge
        tone={latest.status === 'passed'
          ? 'success'
          : latest.status === 'running'
            ? 'info'
            : 'danger'}
      >
        {latest.status}
      </Badge>
      <span class="muted val-when">
        {new Date(latest.created_at).toLocaleString()}
      </span>
    </p>

    {#if latest.status === 'passed'}
      <Alert tone="success" title="Validation passed">
        Every reference solution passed every subtask.
        {#if overTargetCount > 0}
          <strong>
            {overTargetCount} reference run(s) exceeded a subtask's time target — the check
            passes (the time curve is a score curve), but a slower reference may score below
            1.0 for solvers. Consider raising the target or tightening the solution.
          </strong>
        {/if}
      </Alert>
    {:else if latest.status === 'failed'}
      <Alert tone="danger" title="Validation failed">
        At least one reference solution failed a subtask — fix the statement and validate again.
      </Alert>
    {:else if latest.status === 'error'}
      <Alert tone="danger" title="Validation could not complete">
        {latest.detail?.reason ?? 'The validation job failed or was lost — try again.'}
      </Alert>
    {/if}

    {#if latest.detail && latest.detail.failures.length > 0}
      <div class="val-failures">
        <h3>Failures</h3>
        <ul>
          {#each latest.detail.failures as f, i (i)}
            <li>
              subtask {f.position} ({f.is_example ? 'example' : `hidden #${f.position}`}) —
              reference solution #{f.solution_index + 1} ({f.language}):
              <strong>{verdictLabel(f.verdict)}</strong>
              {#if f.reason}
                <span class="muted"> — {f.reason}</span>
              {/if}
            </li>
          {/each}
        </ul>
      </div>
    {/if}

    {#if timingRows.length > 0}
      <h3>Reference timings</h3>
      <Table
        columns={TABLE_COLUMNS}
        rows={timingRows}
        rowKey={(row) => row.key}
      >
        {#snippet cell(row)}
          <td>
            {row.position}
            <Badge tone={row.isExample ? 'success' : 'neutral'}>
              {row.isExample ? 'example' : 'hidden'}
            </Badge>
          </td>
          <td>#{row.solutionIndex + 1} ({row.language})</td>
          <td>{verdictLabel(row.verdict)}</td>
          <td class="pp-table__right">{row.timeMs ?? '—'}</td>
          <td class="pp-table__right">{row.targetMs ?? '—'}</td>
          <td>
            {#if row.exceeds}
              <Badge tone="warning">over target</Badge>
            {:else if row.verdict === 'correct'}
              <Badge tone="success">ok</Badge>
            {:else}
              <Badge tone="danger">failed</Badge>
            {/if}
          </td>
        {/snippet}
      </Table>
    {/if}
  {:else}
    <p class="muted panel-note">
      No validation has run for this statement yet.
      {#if noSolutions}
        Add a reference solution first — validation runs them against every subtask.
      {/if}
    </p>
  {/if}
</Card>

<style>
  .panel-note {
    font-size: 0.85rem;
    margin: 6px 0 0;
  }
  .val-actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-top: var(--space-3);
    flex-wrap: wrap;
  }
  .val-running-note {
    font-size: 0.85rem;
  }
  .val-status {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin: var(--space-3) 0 0;
  }
  .val-when {
    font-size: 0.8rem;
  }
  .val-failures {
    margin-top: var(--space-3);
  }
  .val-failures h3,
  h3 {
    margin: var(--space-3) 0 var(--space-2);
    font-size: 0.95rem;
  }
  .val-failures ul {
    margin: 0;
    padding-left: 18px;
    font-size: 0.87rem;
    display: grid;
    gap: 4px;
  }
</style>
