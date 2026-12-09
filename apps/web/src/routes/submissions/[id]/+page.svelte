<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { api, ApiError, getToken } from '#lib/api';
  import { goto } from '$app/navigation';
  import FileBlock from '#lib/components/FileBlock.svelte';
  import type {
    ReferenceSolutionResponse,
    SubmissionDetail,
    SubmissionSource,
    SubtaskVerdict
  } from '#lib/types';
  import {
    Alert,
    Badge,
    Button,
    Card,
    Table,
    type TableColumn,
    type Tone
  } from '#lib/components/ui';

  let id = $derived(page.params.id as string);

  let submission = $state<SubmissionDetail | null>(null);
  let loading = $state(true);
  let notFound = $state(false);
  let error = $state<string | null>(null);

  // Reference solution — explicit, spoiler-warning-guarded, never shown by default.
  let showReference = $state(false);
  let referenceSolution = $state<ReferenceSolutionResponse | null>(null);
  let referenceError = $state<string | null>(null);
  let referenceLoading = $state(false);

  // Phase 22: "Your submitted code" — the owner-only source view. Collapsed
  // by default; the source is fetched LAZILY on first expand (a disclosure
  // that costs nothing until opened). A missing stored file (storage loss)
  // answers a clear 404 → a notice, never a crash.
  let sourceData = $state<SubmissionSource | null>(null);
  let sourceLoading = $state(false);
  let sourceError = $state<string | null>(null);
  let sourceLoaded = $state(false);

  let pollTimer: ReturnType<typeof setInterval> | null = null;

  const TERMINAL = new Set(['scored', 'failed']);

  const RESULT_COLUMNS: TableColumn[] = [
    { key: 'position', label: '#' },
    { key: 'verdict', label: 'Verdict' },
    { key: 'time', label: 'Time' },
    { key: 'memory', label: 'Memory' },
    { key: 'score', label: 'Score', align: 'right' },
    { key: 'detail', label: 'Detail' }
  ];

  onMount(() => {
    if (!getToken()) {
      goto('/login');
      return;
    }
    load();
    pollTimer = setInterval(load, 2000);
    return () => {
      if (pollTimer) clearInterval(pollTimer);
    };
  });

  async function load() {
    try {
      submission = await api<SubmissionDetail>(`/submissions/${id}`);
      error = null;
      // Stop polling once the submission is in a terminal state.
      if (TERMINAL.has(submission.status) && pollTimer) {
        clearInterval(pollTimer);
        pollTimer = null;
      }
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        notFound = true;
        if (pollTimer) clearInterval(pollTimer);
      } else {
        error = e instanceof Error ? e.message : 'Failed to load submission';
      }
    } finally {
      loading = false;
    }
  }

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleString();
  }

  function memoryMb(kb: number | null): string {
    if (kb === null) return '—';
    return (kb / 1024).toFixed(1) + ' MB';
  }

  function verdictLabel(v: SubtaskVerdict): string {
    switch (v) {
      case 'correct': return 'Correct';
      case 'wrong_answer': return 'Wrong answer';
      case 'time_limit_exceeded': return 'Time limit';
      case 'memory_limit_exceeded': return 'Memory limit';
      case 'runtime_error': return 'Runtime error';
      case 'crash': return 'Crash';
      case 'compile_error': return 'Compile error';
      default: return v;
    }
  }

  function verdictTone(v: SubtaskVerdict): Tone {
    if (v === 'correct') return 'success';
    if (v === 'time_limit_exceeded' || v === 'memory_limit_exceeded') return 'warning';
    return 'danger';
  }

  function statusTone(status: string): Tone {
    if (status === 'scored') return 'success';
    if (status === 'failed') return 'danger';
    return 'info';
  }

  async function loadReferenceSolution() {
    if (!submission) return;
    referenceLoading = true;
    referenceError = null;
    try {
      referenceSolution = await api<ReferenceSolutionResponse>(
        `/statements/${submission.statement.slug}/reference-solution`
      );
      showReference = true;
    } catch (e) {
      referenceError = e instanceof Error ? e.message : 'Failed to load reference solution';
    } finally {
      referenceLoading = false;
    }
  }

  function confirmAndLoadReference() {
    if (
      !confirm(
        'Spoiler warning: this reveals the reference solution — the expected approach.\n\nShow it anyway?'
      )
    ) {
      return;
    }
    loadReferenceSolution();
  }

  // Phase 22: lazy-fetch the owner's source on first expand of the
  // disclosure (ontoggle fires on every open/close; the guard fetches once).
  async function onSourceToggle(event: Event): Promise<void> {
    const open = (event.currentTarget as HTMLDetailsElement).open;
    if (!open || sourceLoaded || sourceLoading) return;
    sourceLoading = true;
    sourceError = null;
    try {
      sourceData = await api<SubmissionSource>(`/submissions/${id}/source`);
      sourceLoaded = true;
    } catch (e) {
      // 404 = the submission exists but its stored file is gone (storage
      // loss) — render it as a notice; the owner can retry by collapsing
      // and re-expanding (sourceLoaded stays false on failure).
      sourceError =
        e instanceof ApiError && e.status === 404
          ? 'The stored source file is no longer available.'
          : e instanceof Error
            ? e.message
            : 'Failed to load source';
    } finally {
      sourceLoading = false;
    }
  }
</script>

<svelte:head><title>Submission — {submission?.statement.title ?? 'Prepass'}</title></svelte:head>

{#if loading && !submission}
  <p class="muted" role="status">Loading…</p>
{:else if notFound}
  <Card>
    <h1>Not found</h1>
    <p class="muted">This submission doesn't exist or isn't yours. <a href="/submissions">Back to your submissions</a>.</p>
  </Card>
{:else if error && !submission}
  <Alert tone="danger">{error}</Alert>
{:else if submission}
  <p class="back-link"><a href={`/statements/${submission.statement.slug}`} class="muted">← Back to statement</a></p>

  <div class="results-head">
    <h1>Results</h1>
    <Badge tone={submission.statement.category === 'curated' ? 'success' : 'warning'}>
      {submission.statement.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}
    </Badge>
    <Badge tone={statusTone(submission.status)}>{submission.status}</Badge>
  </div>

  <p class="muted results-meta">
    <a href={`/statements/${submission.statement.slug}`}>{submission.statement.title}</a> · {submission.language.toUpperCase()} · submitted {formatDate(submission.created_at)}
  </p>

  {#if submission.statement.closed_at}
    <Alert tone="warning" title="This statement is closed">
      A moderator took it down — it no longer appears in browse and does not accept new
      submissions{submission.statement.closed_reason
        ? ` — reason: ${submission.statement.closed_reason}`
        : ''}. Your results remain available here.
    </Alert>
  {/if}

  {#if submission.statement.category === 'user_uploaded'}
    <Alert tone="warning">
      <strong>Not curator-verified.</strong> This statement was created by <strong><a href={`/u/${submission.statement.author_handle}`}>{submission.statement.author_handle}</a></strong> and has not been reviewed by a curator. Prepass and curators assume no liability for its content, scoring, or outcomes.
    </Alert>
  {/if}

  <div class="stack-item">
    <Card>
      <div class="score-row">
        <div>
          <div class="eyebrow">Aggregate score</div>
          {#if submission.aggregate_pct !== null}
            <div class="score-big">{submission.aggregate_pct.toFixed(1)}<span class="score-pct">%</span></div>
          {:else}
            <div class="score-big score-big--empty">—</div>
          {/if}
          <div class="muted score-note">
            {#if submission.status === 'queued' || submission.status === 'compiling' || submission.status === 'running'}
              Judging in progress… (auto-refresh)
            {:else if submission.status === 'scored'}
              Hidden subtasks only — the example is excluded
            {:else}
              Submission did not score
            {/if}
          </div>
        </div>
        <div class="score-details">
          <div class="eyebrow">Details</div>
          <ul class="details-list">
            <li>Status: <strong>{submission.status}</strong></li>
            <li>Duration: {submission.duration_ms !== null ? `${(submission.duration_ms / 1000).toFixed(2)}s` : '—'}</li>
            <li>Results: {submission.results.length} subtask{submission.results.length === 1 ? '' : 's'}</li>
          </ul>
          {#if submission.failure_reason}
            <Alert tone="danger">{submission.failure_reason}</Alert>
          {/if}
        </div>
      </div>
    </Card>
  </div>

  {#if submission.results.length > 0}
    <div class="stack-item">
      <Card>
        <h2>Per-subtask results</h2>
        <div class="table-scroll">
          <Table columns={RESULT_COLUMNS} rows={submission.results} rowKey={(r) => String(r.position)}>
            {#snippet cell(r)}
              <td>{r.position}</td>
              <td><Badge tone={verdictTone(r.verdict)}>{verdictLabel(r.verdict)}</Badge></td>
              <td>{r.time_ms !== null ? `${r.time_ms} ms` : '—'}</td>
              <td>{memoryMb(r.memory_kb)}</td>
              <td class="score-cell">
                <strong>{r.score.toFixed(1)}%</strong>
                {#if r.custom_evaluator}
                  <!-- Phase 23: the custom evaluator's partial credit —
                    its {score, reason} contract persists `score` as
                    `output_score` (0..1) since Phase 4; this is the
                    display. The reason renders in the Detail column
                    (`diff_summary`). -->
                  <div class="credit-note" title="Custom-evaluator output credit (score 0..1)">
                    output credit {(r.output_score * 100).toFixed(0)}%
                  </div>
                {/if}
              </td>
              <td class="muted diff-cell">{r.diff_summary ?? ''}</td>
            {/snippet}
          </Table>
        </div>
      </Card>
    </div>
  {:else if submission.status === 'scored'}
    <div class="stack-item">
      <Card>
        <p class="muted no-results">No per-subtask results were recorded for this submission.</p>
      </Card>
    </div>
  {/if}

  <!-- Phase 22: the owner-only source view — a native disclosure (collapsed
       by default), lazy-fetched on first expand, rendered as escaped text in
       the .pre surface (no HTML injection — Svelte interpolation). -->
  <div class="stack-item">
    <Card>
      <details class="source-details" ontoggle={onSourceToggle}>
        <summary class="source-summary">Your submitted code</summary>
        <p class="muted source-note">
          The exact program you uploaded — visible only to you.
        </p>
        {#if sourceLoading}
          <p class="muted" role="status">Loading…</p>
        {:else if sourceError}
          <Alert tone="warning">{sourceError}</Alert>
        {:else if sourceData}
          <div class="example-input-label">{sourceData.language.toUpperCase()} source</div>
          <div class="pre small">{sourceData.content}</div>
        {/if}
      </details>
    </Card>
  </div>

  <div class="stack-item">
    <Card>
      <h2>Example subtask (preview)</h2>
      <p class="muted example-note">
        The example is shown to you — it is excluded from the aggregate score.
      </p>
      <!-- Phase 21: file-based examples render their files (the example is
           public content; the results page is owner-only anyway). -->
      <div class="example-input-label">Input</div>
      {#if submission.example.input_files && submission.example.input_files.length > 0}
        <FileBlock files={submission.example.input_files} />
      {:else}
        <div class="pre">{submission.example.input_text ?? '(no input)'}</div>
      {/if}
      <div class="example-input-label">Expected output</div>
      {#if submission.example.expected_files && submission.example.expected_files.length > 0}
        <FileBlock files={submission.example.expected_files} />
      {:else}
        <div class="pre">{submission.example.expected_output ?? '(no expected output)'}</div>
      {/if}
      <ul class="muted example-limits">
        <li>Time target: {submission.example.time_target_ms} ms · Time limit: {submission.example.time_limit_ms} ms · Memory: {submission.example.memory_limit_mb} MB</li>
      </ul>
    </Card>
  </div>

  <div class="stack-item">
    <Card>
      <h2>Reference solution</h2>
      {#if !showReference}
        <p class="muted reference-note">
          The reference solution is for your eyes only — it is never shown by default. If you want to see it, say the word.
        </p>
        {#if referenceError}
          <Alert tone="danger">{referenceError}</Alert>
        {/if}
        <Button variant="secondary" size="sm" disabled={referenceLoading} onclick={confirmAndLoadReference}>
          {referenceLoading ? 'Loading…' : 'Show reference solution'}
        </Button>
      {:else}
        <div class="spoiler-note">
          <strong>Spoiler warning.</strong> This is the reference solution — it reveals the expected approach. Read it only if you're stuck or grading your own work.
        </div>
        {#if referenceSolution && referenceSolution.reference_solutions.length > 0}
          {#each referenceSolution.reference_solutions as sol (sol.source)}
            <div class="example-input-label">{sol.language.toUpperCase()} reference solution</div>
            <div class="pre small">{sol.source}</div>
          {/each}
        {:else}
          <p class="muted">No reference solutions were provided for this statement.</p>
        {/if}
        <div class="hide-actions">
          <Button variant="ghost" size="sm" onclick={() => { showReference = false; referenceSolution = null; }}>
            Hide
          </Button>
        </div>
      {/if}
    </Card>
  </div>

  <div class="results-actions">
    {#if !submission.statement.closed_at}
      <Button href={`/statements/${submission.statement.slug}/submit`}>Submit again</Button>
    {/if}
    <Button variant="secondary" href="/submissions">My submissions</Button>
    <Button variant="ghost" href={`/statements/${submission.statement.slug}`}>View statement</Button>
  </div>
{/if}

<style>
  .back-link {
    margin: 0 0 4px;
  }
  .results-head {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .results-head h1 {
    margin: 0;
  }
  .results-meta {
    margin: var(--space-2) 0 var(--space-4);
  }
  .stack-item {
    margin-top: var(--space-3);
  }
  .score-row {
    display: flex;
    align-items: center;
    gap: var(--space-8);
    flex-wrap: wrap;
  }
  .eyebrow {
    font-size: 0.75rem;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--color-text-muted);
  }
  .score-big {
    font-size: var(--text-3xl);
    font-weight: 700;
    line-height: 1;
    color: var(--color-accent);
  }
  .score-big--empty {
    color: var(--color-text-muted);
  }
  .score-pct {
    font-size: 1.2rem;
  }
  .score-note {
    font-size: 0.8rem;
    margin-top: 4px;
  }
  .score-details {
    flex: 1;
    min-width: 200px;
  }
  .details-list {
    padding-left: 18px;
    margin: 4px 0 0;
    font-size: 0.9rem;
  }
  .score-cell {
    text-align: right;
  }
  /* Phase 23: the custom-evaluator partial-credit note under the score. */
  .credit-note {
    font-size: 0.72rem;
    color: var(--color-text-muted, #666);
    margin-top: 2px;
    white-space: nowrap;
  }
  .diff-cell {
    font-size: 0.8rem;
    max-width: 260px;
  }
  .no-results {
    margin: 0;
  }
  .example-note {
    margin: 0 0 var(--space-3);
    font-size: 0.85rem;
  }
  .example-limits {
    padding-left: 18px;
    margin: 10px 0 0;
    font-size: 0.85rem;
  }
  .reference-note {
    margin: 0 0 var(--space-3);
  }
  /* Phase 22 source disclosure — the summary reads as a card heading; the
     marker stays the native triangle (token-driven colors only). */
  .source-summary {
    cursor: pointer;
    font-weight: 600;
    font-size: var(--text-lg);
    color: var(--color-text);
  }
  .source-summary:focus-visible {
    outline: var(--focus-ring-width) solid var(--color-focus);
    outline-offset: var(--focus-ring-offset);
    border-radius: var(--radius-sm);
  }
  .source-note {
    margin: var(--space-2) 0 var(--space-3);
    font-size: 0.85rem;
  }
  .hide-actions {
    margin-top: var(--space-3);
  }
  .results-actions {
    display: flex;
    gap: 10px;
    margin-top: var(--space-4);
    flex-wrap: wrap;
  }
</style>