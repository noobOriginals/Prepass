<script lang="ts">
  import { onMount, onDestroy } from 'svelte';
  import { page } from '$app/state';
  import { api, ApiError, getToken } from '#lib/api';
  import { goto } from '$app/navigation';
  import type { ReferenceSolutionResponse, SubmissionDetail, SubtaskVerdict } from '#lib/types';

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

  let pollTimer: ReturnType<typeof setInterval> | null = null;

  const TERMINAL = new Set(['scored', 'failed']);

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
</script>

<svelte:head><title>Submission — {submission?.statement.title ?? 'Prepass'}</title></svelte:head>

{#if loading && !submission}
  <p class="muted">Loading…</p>
{:else if notFound}
  <div class="card">
    <h1>Not found</h1>
    <p class="muted">This submission doesn't exist or isn't yours. <a href="/submissions">Back to your submissions</a>.</p>
  </div>
{:else if error && !submission}
  <div class="error-box">{error}</div>
{:else if submission}
  <p style="margin: 0 0 4px;"><a href={`/statements/${submission.statement.slug}`} class="muted">← Back to statement</a></p>

  <div style="display:flex; align-items:center; gap: 10px; flex-wrap: wrap;">
    <h1 style="margin:0;">Results</h1>
    <span class="badge {submission.statement.category}">{submission.statement.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}</span>
    <span class="badge status {submission.status}">{submission.status}</span>
  </div>

  <p class="muted" style="margin: 8px 0 16px;">
    <a href={`/statements/${submission.statement.slug}`}>{submission.statement.title}</a> · {submission.language.toUpperCase()} · submitted {formatDate(submission.created_at)}
  </p>

  {#if submission.statement.category === 'user_uploaded'}
    <div class="notice">
      <strong>Not curator-verified.</strong> This statement was created by <strong>{submission.statement.author_handle}</strong> and has not been reviewed by a curator. Prepass and curators assume no liability for its content, scoring, or outcomes.
    </div>
  {/if}

  <div class="card" style="display:flex; align-items:center; gap: 32px; flex-wrap: wrap;">
    <div>
      <div class="muted" style="font-size: 0.75rem; letter-spacing: 0.05em; text-transform: uppercase;">Aggregate score</div>
      {#if submission.aggregate_pct !== null}
        <div class="score-big">{submission.aggregate_pct.toFixed(1)}<span style="font-size: 1.2rem;">%</span></div>
      {:else}
        <div class="score-big" style="color: var(--muted);">—</div>
      {/if}
      <div class="muted" style="font-size: 0.8rem; margin-top: 4px;">
        {#if submission.status === 'queued' || submission.status === 'compiling' || submission.status === 'running'}
          Judging in progress… (auto-refresh)
        {:else if submission.status === 'scored'}
          Hidden subtasks only — the example is excluded
        {:else}
          Submission did not score
        {/if}
      </div>
    </div>
    <div style="flex: 1; min-width: 200px;">
      <div class="muted" style="font-size: 0.75rem; letter-spacing: 0.05em; text-transform: uppercase;">Details</div>
      <ul style="padding-left: 18px; margin: 4px 0 0; font-size: 0.9rem;">
        <li>Status: <strong>{submission.status}</strong></li>
        <li>Duration: {submission.duration_ms !== null ? `${(submission.duration_ms / 1000).toFixed(2)}s` : '—'}</li>
        <li>Results: {submission.results.length} subtask{submission.results.length === 1 ? '' : 's'}</li>
      </ul>
      {#if submission.failure_reason}
        <div class="error-box" style="margin-top: 10px;">{submission.failure_reason}</div>
      {/if}
    </div>
  </div>

  {#if submission.results.length > 0}
    <div class="card">
      <h2>Per-subtask results</h2>
      <div style="overflow-x: auto;">
        <table class="results-table">
          <thead>
            <tr>
              <th>#</th>
              <th>Verdict</th>
              <th>Time</th>
              <th>Memory</th>
              <th>Score</th>
              <th>Detail</th>
            </tr>
          </thead>
          <tbody>
            {#each submission.results as r (r.position)}
              <tr>
                <td>{r.position}</td>
                <td><span class="badge verdict-{r.verdict}">{verdictLabel(r.verdict)}</span></td>
                <td>{r.time_ms !== null ? `${r.time_ms} ms` : '—'}</td>
                <td>{memoryMb(r.memory_kb)}</td>
                <td><strong>{r.score.toFixed(1)}%</strong></td>
                <td class="muted" style="font-size: 0.8rem; max-width: 260px;">{r.diff_summary ?? ''}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    </div>
  {:else if submission.status === 'scored'}
    <div class="card">
      <p class="muted" style="margin: 0;">No per-subtask results were recorded for this submission.</p>
    </div>
  {/if}

  <div class="card">
    <h2>Example subtask (preview)</h2>
    <p class="muted" style="margin: 0 0 12px; font-size: 0.85rem;">
      The example is shown to you — it is excluded from the aggregate score.
    </p>
    <div class="example-input-label">Input</div>
    <div class="pre">{submission.example.input_text ?? '(file-based input)'}</div>
    <div class="example-input-label">Expected output</div>
    <div class="pre">{submission.example.expected_output ?? '(file-based output)'}</div>
    <ul style="padding-left: 18px; margin: 10px 0 0; font-size: 0.85rem; color: var(--muted);">
      <li>Time target: {submission.example.time_target_ms} ms · Time limit: {submission.example.time_limit_ms} ms · Memory: {submission.example.memory_limit_mb} MB</li>
    </ul>
  </div>

  <div class="card">
    <h2>Reference solution</h2>
    {#if !showReference}
      <p class="muted" style="margin: 0 0 12px;">
        The reference solution is for your eyes only — it is never shown by default. If you want to see it, say the word.
      </p>
      {#if referenceError}
        <div class="error-box" style="margin-bottom: 12px;">{referenceError}</div>
      {/if}
      <button class="btn secondary btn-sm" type="button" disabled={referenceLoading} onclick={confirmAndLoadReference}>
        {referenceLoading ? 'Loading…' : 'Show reference solution'}
      </button>
    {:else}
      <div class="notice" style="border-color: #f0d9a8; background: #fdf6e3; color: #7a5418;">
        <strong>Spoiler warning.</strong> This is the reference solution — it reveals the expected approach. Read it only if you're stuck or grading your own work.
      </div>
      {#if referenceSolution && referenceSolution.reference_solutions.length > 0}
        {#each referenceSolution.reference_solutions as sol (sol.source)}
          <div class="example-input-label">{sol.language.toUpperCase()} reference solution</div>
          <div class="pre small">{sol.source}</div>
        {/each}
      {:else}
        <p class="muted" style="margin: 0;">No reference solutions were provided for this statement.</p>
      {/if}
      <button class="btn ghost btn-sm" type="button" style="margin-top: 12px;" onclick={() => { showReference = false; referenceSolution = null; }}>
        Hide
      </button>
    {/if}
  </div>

  <div style="display:flex; gap: 10px; margin-top: 16px; flex-wrap: wrap;">
    <a class="btn" href={`/statements/${submission.statement.slug}/submit`}>Submit again</a>
    <a class="btn secondary" href="/submissions">My submissions</a>
    <a class="btn ghost" href={`/statements/${submission.statement.slug}`}>View statement</a>
  </div>
{/if}
