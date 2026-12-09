<script lang="ts">
  // Generator panel (Phase 23): the author's test-generator actions —
  //
  //   * "Generate tests" — enqueues a generator run (the generator program
  //     per seed in the sandbox; expected outputs computed through the
  //     reference solutions). Completed runs return CANDIDATE subtasks: the
  //     "Add to form" button hands them to StatementForm as DRAFT rows —
  //     the author reviews/edits them and saves via the existing PUT
  //     (nothing is auto-saved; the generated expected outputs never reach
  //     the public surface — they become author content like any subtask).
  //   * "Stress test" — the same pipeline, then the SELECTED reference
  //     solution is judged (fresh run, exact comparison) against every
  //     generated case: "does my reference solution reliably solve the
  //     generated cases". The per-case report (pass/fail badges + summary)
  //     is the outcome.
  //
  // Polling: bounded 1.5 s polls of the latest-generation endpoint (the
  // Phase 20 pattern; generation fans out over up to 50 seeds, so the bound
  // is roomier — ~7.5 min). The generation state survives navigation: the
  // panel re-loads the latest row on mount and resumes polling while it
  // runs. Kit + tokens + both themes; owner-gated data (edit page only).
  import { onDestroy, onMount } from 'svelte';
  import { api, ApiError } from '#lib/api';
  import {
    Alert,
    Badge,
    Button,
    Card,
    Input,
    Select,
    Table,
    type SelectOption,
    type TableColumn
  } from '#lib/components/ui';
  import type {
    AuthorStatement,
    CandidateSubtask,
    GenerationSeed,
    StatementGeneration
  } from '#lib/types';

  let {
    statement,
    onCandidates
  }: {
    statement: AuthorStatement;
    onCandidates: (candidates: CandidateSubtask[]) => void;
  } = $props();

  let latest = $state<StatementGeneration | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let pollTimer: ReturnType<typeof setTimeout> | null = null;
  let pollAttempts = 0;
  let disposed = false;

  // Gates (mirroring the API's 400s — the buttons explain themselves):
  //   * the generator source must be STORED (the form section saves it —
  //     generation runs the stored program, not the draft);
  //   * >= 1 reference solution (expected outputs run through them);
  //   * stdin I/O mode (the generator produces stdin inputs — files-mode
  //     generation is out of scope, documented).
  const hasGenerator = $derived(!!statement.generator_source && statement.generator_source.trim().length > 0);
  const noSolutions = $derived(statement.reference_solutions.length === 0);
  const filesMode = $derived(statement.io_mode === 'files');
  const running = $derived(latest?.status === 'running');
  const generateBlocked = $derived(busy || running || !hasGenerator || noSolutions || filesMode);

  // Polling: while a generation runs, re-fetch every 1.5 s — bounded so a
  // stranded row (worker down) stops the polling instead of spinning
  // forever; the row reaches a terminal state via the worker's
  // recovery/reaper paths (Phase 11/20), and the author can reload.
  const POLL_INTERVAL_MS = 1500;
  const POLL_MAX_ATTEMPTS = 300;

  const solutionOptions = $derived<SelectOption[]>(
    statement.reference_solutions.map((s, i) => ({
      value: String(i),
      label: `Solution #${i + 1} (${s.language})`
    }))
  );

  // Generate/inputs state (the counts clamp client-side; the API is the
  // authority — 1..=50).
  let generateCount = $state('5');
  let stressCount = $state('5');
  let stressSolution = $state('0');

  // The candidate subtasks of the latest COMPLETED generate run — the
  // "Add to form" payload (input + agreed expected output per ok seed).
  const candidates = $derived<CandidateSubtask[]>(
    latest?.kind === 'generate' && latest.status === 'completed'
      ? (latest.result?.seeds ?? [])
          .filter((s) => s.status === 'ok' && s.input !== null && s.expected_output !== null)
          .map((s) => ({
            seed: s.seed,
            input: s.input as string,
            expected_output: s.expected_output as string
          }))
      : []
  );

  const seedRows = $derived<GenerationSeed[]>(latest?.result?.seeds ?? []);
  const caseRows = $derived(latest?.result?.cases ?? []);
  const summary = $derived(latest?.result?.summary ?? null);

  const SEED_COLUMNS: TableColumn[] = [
    { key: 'seed', label: 'Seed' },
    { key: 'status', label: 'Status' },
    { key: 'input', label: 'Input' },
    { key: 'expected', label: 'Expected output' },
    { key: 'detail', label: 'Detail' }
  ];

  const CASE_COLUMNS: TableColumn[] = [
    { key: 'seed', label: 'Seed' },
    { key: 'status', label: 'Result' },
    { key: 'time', label: 'Time (ms)', align: 'right' },
    { key: 'memory', label: 'Memory (KB)', align: 'right' },
    { key: 'reason', label: 'Detail' }
  ];

  // ---- API flow ------------------------------------------------------------

  async function loadLatest(): Promise<boolean> {
    // Returns true when the loaded generation is still running (keep
    // polling). A 404 means "never generated" — not an error.
    try {
      latest = await api<StatementGeneration>(
        `/author/statements/${statement.slug}/generations/latest`
      );
      return latest.status === 'running';
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        latest = null;
        return false;
      }
      error = e instanceof Error ? e.message : 'Failed to load generation status';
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

  function clampCount(raw: string): number {
    const n = Math.floor(Number(raw));
    if (!Number.isFinite(n) || n < 1) return 5;
    return Math.min(n, 50);
  }

  async function startGenerate() {
    if (generateBlocked) return;
    busy = true;
    error = null;
    try {
      latest = await api<StatementGeneration>(
        `/author/statements/${statement.slug}/generate-tests`,
        { method: 'POST', body: { count: clampCount(generateCount) } }
      );
      pollAttempts = 0;
      schedulePoll();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Generation failed to start';
    } finally {
      busy = false;
    }
  }

  async function startStress() {
    if (generateBlocked) return;
    busy = true;
    error = null;
    try {
      latest = await api<StatementGeneration>(
        `/author/statements/${statement.slug}/stress-test`,
        {
          method: 'POST',
          body: {
            count: clampCount(stressCount),
            solution_index: Number(stressSolution) || 0
          }
        }
      );
      pollAttempts = 0;
      schedulePoll();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Stress test failed to start';
    } finally {
      busy = false;
    }
  }

  function addCandidates() {
    if (candidates.length === 0) return;
    onCandidates(candidates);
  }

  function seedDetail(s: GenerationSeed): string {
    if (s.status === 'failed') return s.reason ?? 'failed';
    const runs = s.solutions
      .map((r) => `#${r.solution_index + 1}: ${r.time_ms ?? '—'} ms`)
      .join(', ');
    return runs ? `solutions — ${runs}` : '';
  }
</script>

<Card class="generator-panel">
  <h2>Test generator &amp; stress test</h2>
  <p class="muted panel-note">
    Run your generator program per seed in the sandbox — expected outputs are
    computed through your reference solutions (they must all agree). Candidates
    come back into the form for review; the stress test judges your selected
    solution against every generated case.
  </p>

  {#if filesMode}
    <Alert tone="warning" title="Files-mode statements">
      Test generation produces stdin inputs — files-mode statements are not
      supported (documented in docs/TEST-TOOLING.md).
    </Alert>
  {:else if !hasGenerator}
    <Alert tone="info" title="No generator yet">
      Add a generator source in the form above (the "Test generator" section)
      and SAVE the statement — generation runs the stored generator.
    </Alert>
  {:else if noSolutions}
    <Alert tone="info" title="No reference solutions">
      Add at least one reference solution — generation computes expected
      outputs through them.
    </Alert>
  {/if}

  <div class="gen-actions">
    <div class="gen-action">
      <Input bind:value={generateCount} label="Seeds" type="number" min="1" max="50" />
      <Button
        onclick={startGenerate}
        disabled={generateBlocked}
        title={filesMode
          ? 'Files-mode statements are not supported'
          : !hasGenerator
            ? 'Add + save a generator source first'
            : noSolutions
              ? 'Add a reference solution first'
              : running
                ? 'A generation is already running'
                : undefined}
      >
        {busy ? 'Starting…' : running ? 'Running…' : 'Generate tests'}
      </Button>
    </div>
    <div class="gen-action">
      <div class="row">
        <Input bind:value={stressCount} label="Cases" type="number" min="1" max="50" />
        <Select bind:value={stressSolution} options={solutionOptions} label="Solution to stress" />
      </div>
      <Button
        variant="secondary"
        onclick={startStress}
        disabled={generateBlocked || solutionOptions.length === 0}
        title={filesMode
          ? 'Files-mode statements are not supported'
          : !hasGenerator
            ? 'Add + save a generator source first'
            : noSolutions
              ? 'Add a reference solution first'
              : running
                ? 'A generation is already running'
                : 'Judge the selected solution against every generated case'}
      >
        Stress test
      </Button>
    </div>
  </div>

  {#if error}
    <Alert tone="danger">{error}</Alert>
  {/if}

  {#if loading}
    <p class="muted panel-note">Loading generation status…</p>
  {:else if latest}
    <p class="gen-status">
      <Badge
        tone={latest.status === 'completed'
          ? 'success'
          : latest.status === 'running'
            ? 'info'
            : 'danger'}
      >
        {latest.kind} — {latest.status}
      </Badge>
      <span class="muted gen-when">
        {new Date(latest.created_at).toLocaleString()} — {latest.seed_count} seed(s)
      </span>
    </p>

    {#if latest.status === 'running'}
      <span class="muted gen-running-note" role="status">
        Generation running — each seed is a sandbox run (plus one per reference
        solution)…
      </span>
    {:else if latest.status === 'error'}
      <Alert tone="danger" title="Generation could not complete">
        {latest.detail?.reason ?? 'The generation job failed or was lost — try again.'}
      </Alert>
    {:else if latest.status === 'failed'}
      <Alert tone="danger" title="No seed produced a usable case">
        Every seed failed — the per-seed reasons are in the table below.
      </Alert>
    {:else if latest.kind === 'stress' && summary}
      <Alert
        tone={summary.failed === 0 ? 'success' : 'warning'}
        title={summary.failed === 0 ? 'Stress test passed' : 'Stress test report'}
      >
        {summary.passed} of {summary.total} generated case(s) passed — the
        selected solution
        {summary.failed === 0
          ? 'reliably solves every generated case.'
          : 'failed some cases (fresh-run mismatches, crashes or timeouts are caught by the re-judge).'}
      </Alert>
    {:else if latest.kind === 'generate'}
      <Alert tone="success" title="Generation completed">
        {latest.result?.candidate_count ?? candidates.length} candidate
        subtask(s) ready for review.
      </Alert>
    {/if}

    {#if latest.kind === 'generate' && candidates.length > 0}
      <div class="gen-candidates">
        <Button variant="secondary" onclick={addCandidates}>
          Add {candidates.length} candidate{candidates.length === 1 ? '' : 's'} to the form
        </Button>
        <span class="muted gen-cand-note">
          They enter the form as DRAFT rows (generous 1000/5000 ms budgets) —
          review, adjust the limits, then save.
        </span>
      </div>
    {/if}

    {#if caseRows.length > 0}
      <h3>Per-case report</h3>
      <Table columns={CASE_COLUMNS} rows={caseRows} rowKey={(row) => String(row.seed)}>
        {#snippet cell(row)}
          <td>{row.seed}</td>
          <td>
            <Badge tone={row.status === 'pass' ? 'success' : 'danger'}>
              {row.status}
            </Badge>
          </td>
          <td class="pp-table__right">{row.time_ms ?? '—'}</td>
          <td class="pp-table__right">{row.memory_kb ?? '—'}</td>
          <td class="muted case-reason">{row.reason ?? ''}</td>
        {/snippet}
      </Table>
    {/if}

    {#if seedRows.length > 0 && (latest.status === 'failed' || latest.status === 'completed')}
      <h3>Per-seed results</h3>
      <Table columns={SEED_COLUMNS} rows={seedRows} rowKey={(row) => String(row.seed)}>
        {#snippet cell(row)}
          <td>{row.seed}</td>
          <td>
            <Badge tone={row.status === 'ok' ? 'success' : 'danger'}>
              {row.status}
            </Badge>
          </td>
          <td class="case-preview"><code>{row.input ?? '—'}</code></td>
          <td class="case-preview"><code>{row.expected_output ?? '—'}</code></td>
          <td class="muted case-reason">{seedDetail(row)}</td>
        {/snippet}
      </Table>
    {/if}
  {:else}
    <p class="muted panel-note">
      No generation has run for this statement yet.
    </p>
  {/if}
</Card>

<style>
  .panel-note {
    font-size: 0.85rem;
    margin: 6px 0 0;
  }
  .gen-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-4);
    margin-top: var(--space-3);
    align-items: flex-end;
  }
  .gen-action {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    min-width: 220px;
  }
  .gen-status {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin: var(--space-3) 0 0;
    flex-wrap: wrap;
  }
  .gen-when {
    font-size: 0.8rem;
  }
  .gen-running-note {
    display: block;
    font-size: 0.85rem;
    margin-top: var(--space-2);
  }
  .gen-candidates {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-top: var(--space-3);
    flex-wrap: wrap;
  }
  .gen-cand-note {
    font-size: 0.8rem;
  }
  /* Bare h3 (the ValidationPanel pattern): the h3s render through the
     Card's children snippet — a `.generator-panel h3` descendant selector
     crosses the component boundary and svelte-check flags it unused. */
  h3 {
    margin: var(--space-3) 0 var(--space-2);
    font-size: 0.95rem;
  }
  .case-preview {
    max-width: 220px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .case-preview code {
    font-size: 0.78rem;
  }
  .case-reason {
    font-size: 0.8rem;
    max-width: 260px;
  }
</style>