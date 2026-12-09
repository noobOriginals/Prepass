<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { api, ApiError, getToken, isSessionRedirectStarted } from '#lib/api';
  import { me } from '#lib/auth';
  import type { AuthorStatement, CurationRequestDetail, CurationDecision } from '#lib/types';

  let id = $derived(page.params.id as string);

  let detail = $state<CurationRequestDetail | null>(null);
  let loading = $state(true);
  let notFound = $state(false);
  let unauthorized = $state(false);
  let error = $state<string | null>(null);

  // Decision form.
  let note = $state('');
  let formError = $state<string | null>(null);
  let busy = $state(false);

  // Reference solutions — explicit, spoiler-guarded (same stance as the public pages).
  let showReference = $state(false);

  const stmt = $derived(detail?.statement ?? null);
  const request = $derived(detail?.request ?? null);

  async function load() {
    try {
      detail = await api<CurationRequestDetail>(`/curation/requests/${id}`);
      error = null;
      if (request?.decision === 'pending') {
        note = '';
      }
    } catch (e) {
      if (e instanceof ApiError && e.status === 403) {
        unauthorized = true;
      } else if (e instanceof ApiError && e.status === 404) {
        notFound = true;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load curation request';
      }
    } finally {
      loading = false;
    }
  }

  onMount(async () => {
    if (!getToken()) {
      goto('/login');
      return;
    }
    try {
      await me();
      await load();
    } catch {
      // A 401 already started the /login redirect in the api client — do
      // not race it with a client-side goto (would drop next/reason).
      if (!isSessionRedirectStarted()) goto('/login');
    }
  });

  async function decide(kind: 'approve' | 'reject') {
    if (!request || busy) return;
    formError = null;
    const trimmed = note.trim();
    if (kind === 'reject' && !trimmed) {
      formError = 'A rejection note is required — it is the feedback the author sees.';
      return;
    }
    busy = true;
    error = null;
    try {
      detail = await api<CurationRequestDetail>(`/curation/requests/${id}/${kind}`, {
        method: 'POST',
        body: { note: trimmed || null }
      });
    } catch (e) {
      formError = e instanceof Error ? e.message : 'Failed to record the decision';
      if (e instanceof ApiError && e.status === 403) unauthorized = true;
    } finally {
      busy = false;
    }
  }

  function confirmRevealReference() {
    showReference = confirm('Reveal the reference solutions? These reveal the expected approach.');
  }

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }
  function formatDateTime(iso: string): string {
    return new Date(iso).toLocaleString();
  }

  function comparisonLabel(c: string): string {
    switch (c) {
      case 'exact': return 'Exact output';
      case 'numeric_tolerance': return 'Numeric tolerance';
      case 'unordered_lines': return 'Unordered lines';
      case 'file_diff': return 'File diff';
      case 'custom_evaluator': return 'Custom evaluator';
      default: return c;
    }
  }

  const example = $derived(stmt ? stmt.subtasks.find((s) => s.is_example) : null);
  const hidden = $derived(stmt ? stmt.subtasks.filter((s) => !s.is_example) : []);
</script>

<svelte:head><title>{stmt?.title ?? 'Curation request'} — Prepass</title></svelte:head>

{#if loading}
  <p class="muted">Loading…</p>
{:else if unauthorized}
  <div class="card">
    <h1>Not authorized</h1>
    <p class="muted">You can only review curation requests as a curator, admin, or the statement's owner.</p>
    <p><a href="/curation">Back to the review inbox</a></p>
  </div>
{:else if notFound || !detail || !stmt}
  <div class="card">
    <h1>Not found</h1>
    <p class="muted">This curation request does not exist.</p>
    <p><a href="/curation">Back to the review inbox</a></p>
  </div>
{:else}
  <p style="margin: 0 0 4px;"><a href="/curation" class="muted">← Curation review</a></p>

  <div style="display:flex; align-items:center; gap: 10px; flex-wrap: wrap;">
    <h1 style="margin:0;">{stmt.title}</h1>
    <span class="badge {stmt.category}">{stmt.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}</span>
    <span class="badge {stmt.curation_status}">{stmt.curation_status}</span>
  </div>

  <p class="muted" style="margin: 8px 0 16px;">
    by {stmt.author_handle} · {stmt.language.toUpperCase()} · {stmt.io_mode} I/O · submitted {formatDate(detail.request.created_at)}
  </p>

  {#if stmt.category === 'user_uploaded'}
    <div class="notice">
      <strong>User-created content.</strong> Prepass and curators assume no liability for its content,
      scoring or outcomes (docs/PLAN.md §6).
    </div>
  {/if}

  {#if error}
    <div class="error-box">{error}</div>
  {/if}

  <div class="card">
    <h2>Auto-check</h2>
    {#if detail.request.reference_solution_passed === null}
      <p class="muted" style="margin: 0;">
        <strong>Running…</strong> The reference solution is being executed against all subtasks.
      </p>
    {:else if detail.request.reference_solution_passed === true}
      <div class="ok-box" style="margin: 0;">
        <strong>Passed.</strong> Every reference solution has passed every subtask (including the example)
        in the sandbox.
      </div>
    {:else}
      <div class="error-box" style="margin: 0;">
        <strong>Failed.</strong>
        {#if detail.request.note}
          <div style="margin-top: 8px; white-space: pre-wrap; font-size: 0.85rem;">{detail.request.note}</div>
        {:else}
          <div style="margin-top: 4px;">The reference solution(s) failed at least one subtask.</div>
        {/if}
      </div>
    {/if}
  </div>

  <div class="card">
    <h2>Statement text</h2>
    <div class="pre">{stmt.statement_md}</div>
  </div>

  {#if example}
    <div class="card">
      <h2>Example subtask <span class="muted" style="font-weight: 400; font-size: 0.8rem;">(visible to everyone)</span></h2>
      <div class="example-input-label">Input</div>
      <div class="pre">{example.input_text ?? '(file-based input)'}</div>
      <div class="example-input-label">Expected output</div>
      <div class="pre">{example.expected_output ?? '(file-based output)'}</div>
      <ul style="padding-left: 18px; margin: 12px 0 0; font-size: 0.9rem;">
        <li>Time target: {example.time_target_ms} ms · limit: {example.time_limit_ms} ms</li>
        <li>Memory limit: {example.memory_limit_mb} MB</li>
        <li>Comparison: {comparisonLabel(example.comparison)}{example.tolerance !== null ? ` (±${example.tolerance})` : ''}</li>
      </ul>
    </div>
  {/if}

  <div class="card">
    <h2>Hidden subtasks</h2>
    <p class="muted" style="margin: 0 0 12px; font-size: 0.85rem;">
      Hidden from users in browse/results — shown here because you are reviewing them.
    </p>
    {#each hidden as sub (sub.position)}
      <div class="hidden-subtask">
        <div style="display:flex; justify-content: space-between; gap: 12px; flex-wrap: wrap;">
          <strong>Subtask #{sub.position}</strong>
          <span class="muted" style="font-size: 0.8rem;">
            {comparisonLabel(sub.comparison)}{sub.tolerance !== null ? ` (±${sub.tolerance})` : ''} · {sub.time_target_ms}ms → {sub.time_limit_ms}ms · {sub.memory_limit_mb} MB
          </span>
        </div>
        <div class="example-input-label">Input</div>
        <div class="pre small">{sub.input_text ?? (sub.input_files ? sub.input_files.map((f) => f.path).join(', ') : '(none)')}</div>
        <div class="example-input-label">Expected output</div>
        <div class="pre small">{sub.expected_output ?? (sub.expected_files ? sub.expected_files.map((f) => f.path).join(', ') : '(none)')}</div>
        {#if sub.evaluator_source}
          <div class="example-input-label">Custom evaluator (source)</div>
          <div class="pre small">{sub.evaluator_source}</div>
        {/if}
      </div>
    {/each}
  </div>

  <div class="card">
    <h2>Reference solutions</h2>
    {#if !showReference}
      <p class="muted" style="margin: 0 0 12px;">
        Reference solutions reveal the expected approach. Visible to the reviewer only, behind an explicit prompt.
      </p>
      <button
        class="btn secondary btn-sm"
        type="button"
        onclick={confirmRevealReference}
      >
        Show reference solutions
      </button>
    {:else}
      {#if stmt.reference_solutions.length > 0}
        {#each stmt.reference_solutions as sol (sol.source)}
          <div class="example-input-label">{sol.language.toUpperCase()} reference solution</div>
          <div class="pre small">{sol.source}</div>
        {/each}
      {:else}
        <p class="muted" style="margin: 0;">No reference solutions provided.</p>
      {/if}
      <button class="btn ghost btn-sm" type="button" style="margin-top: 12px;" onclick={() => (showReference = false)}>
        Hide
      </button>
    {/if}
  </div>

  <div class="card">
    <h2>Decision</h2>
    {#if request?.decision === 'pending'}
      <textarea rows="3" placeholder="Optional note to the author…" bind:value={note}></textarea>
      {#if formError}
        <div class="error-box" style="margin-top: 12px;">{formError}</div>
      {/if}
      <p class="muted" style="margin: 12px 0 8px; font-size: 0.8rem;">
        Rejection requires a note — it is the feedback the author sees. Approval is blocked until the auto-check passes.
      </p>
      <div style="display:flex; gap: 8px; flex-wrap: wrap;">
        <button class="btn" type="button" disabled={busy || detail.request.reference_solution_passed !== true} onclick={() => decide('approve')}>
          Approve — promote to Curated
        </button>
        <button class="btn danger" type="button" disabled={busy} onclick={() => decide('reject')}>
          Reject
        </button>
      </div>
    {:else}
      <div class="ok-box" style="margin-bottom: 12px;">
        <strong>{request?.decision === 'approved' ? 'Approved' : 'Rejected'}</strong>
        {#if detail.request.decided_at}· {formatDateTime(detail.request.decided_at)}{/if}
        {#if detail.request.reviewer_handle}· by {detail.request.reviewer_handle}{/if}
      </div>
      {#if detail.request.note}
        <div class="notice">{detail.request.note}</div>
      {:else}
        <p class="muted" style="margin: 0;">No note recorded.</p>
      {/if}
    {/if}
  </div>
{/if}
