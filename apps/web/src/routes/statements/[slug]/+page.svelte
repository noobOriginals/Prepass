<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { api, ApiError, getToken } from '#lib/api';
  import { me } from '#lib/auth';
  import Markdown from '#lib/components/Markdown.svelte';
  import type { AuthUser, Page, ReferenceSolutionResponse, StatementDetail, SubmissionSummary } from '#lib/types';

  let slug = $derived(page.params.slug as string);
  let stmt = $state<StatementDetail | null>(null);
  let currentUser = $state<AuthUser | null>(null);
  let loading = $state(true);
  let notFound = $state(false);
  let error = $state<string | null>(null);

  // Reference solution — explicit spoiler-guarded prompt, never shown by default.
  let referenceSolution = $state<ReferenceSolutionResponse | null>(null);
  let referenceError = $state<string | null>(null);
  let referenceLoading = $state(false);
  let showReference = $state(false);

  // The viewer's own submissions for this statement (counts only).
  let mySubmissionCount = $state<number | null>(null);

  onMount(async () => {
    loading = true;
    try {
      stmt = await api<StatementDetail>(`/statements/${slug}`);
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        notFound = true;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load statement';
      }
    }
    if (getToken()) {
      try {
        currentUser = await me();
        const subs = await api<Page<SubmissionSummary>>(`/submissions?statement_slug=${slug}&per_page=1`);
        mySubmissionCount = subs.total;
      } catch {
        currentUser = null;
        mySubmissionCount = null;
      }
    }
    loading = false;
  });

  async function confirmAndLoadReference() {
    if (
      !confirm(
        'Spoiler warning: this reveals the reference solution — the expected approach.\n\nShow it anyway?'
      )
    ) {
      return;
    }
    if (!stmt) return;
    referenceLoading = true;
    referenceError = null;
    try {
      referenceSolution = await api<ReferenceSolutionResponse>(
        `/statements/${stmt.slug}/reference-solution`
      );
      showReference = true;
    } catch (e) {
      referenceError = e instanceof Error ? e.message : 'Failed to load reference solution';
    } finally {
      referenceLoading = false;
    }
  }

  const isAuthor = $derived(!!currentUser && stmt !== null && currentUser.handle === stmt.author_handle);

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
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
</script>

<svelte:head><title>{stmt ? `${stmt.title} — Prepass` : 'Statement — Prepass'}</title></svelte:head>

{#if loading}
  <p class="muted">Loading…</p>
{:else if error}
  <div class="error-box">{error}</div>
{:else if notFound || !stmt}
  <div class="card">
    <h1>Not found</h1>
    <p class="muted">This statement doesn't exist or isn't published — or you haven't got that far yet. <a href="/statements">Browse all statements</a>.</p>
  </div>
{:else}
  <p style="margin: 0 0 4px;"><a href="/statements" class="muted">← Browse</a></p>

  <div style="display:flex; align-items:center; gap: 10px; flex-wrap: wrap;">
    <h1 style="margin:0;">{stmt.title}</h1>
    <span class="badge {stmt.category}">{stmt.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}</span>
    <span class="badge status published">Published</span>
  </div>

  <p class="muted" style="margin: 8px 0 16px;">
    {stmt.language.toUpperCase()} · {stmt.io_mode} I/O · by {stmt.author_handle} · published {formatDate(stmt.created_at)}
  </p>

  {#if stmt.category === 'user_uploaded'}
    <div class="notice">
      <strong>Not curator-verified.</strong> This statement was created by <strong>{stmt.author_handle}</strong> and has not been reviewed by a curator. Prepass and curators assume no liability for its content, scoring, or outcomes.
    </div>
  {/if}

  <div class="card">
    <h2>Statement</h2>
    <Markdown source={stmt.statement_md} />
  </div>

  <div class="card">
    <h2>Example subtask</h2>
    <p class="muted" style="margin: 0 0 12px; font-size: 0.85rem;">
      Your code should handle this example — it's the only visible requirement. Hidden subtasks are graded separately and are never shown.
    </p>

    <div class="example-input-label">Input</div>
    <div class="pre">{stmt.example.input_text ?? '(file-based input — hidden in the UI for now)'}</div>

    <div class="example-input-label">Expected output</div>
    <div class="pre">{stmt.example.expected_output ?? '(file-based output — hidden in the UI for now)'}</div>

    <div class="grid-2" style="margin-top: 16px;">
      <div>
        <div class="example-input-label">Requirements</div>
        <ul style="padding-left: 18px; margin: 0; font-size: 0.9rem;">
          <li>Time target: {stmt.example.time_target_ms} ms</li>
          <li>Time limit: {stmt.example.time_limit_ms} ms</li>
          <li>Memory limit: {stmt.example.memory_limit_mb} MB</li>
          <li>Comparison: {comparisonLabel(stmt.example.comparison)}{stmt.example.tolerance !== null ? ` (±${stmt.example.tolerance})` : ''}</li>
        </ul>
      </div>
      <div>
        <div class="example-input-label">Requirements (acceptance)</div>
        <ul style="padding-left: 18px; margin: 0; font-size: 0.9rem; color: var(--color-text-muted);">
          <li>All hidden subtasks must pass for a 100% score</li>
          <li>The example is a preview — it is excluded from the aggregate score</li>
        </ul>
      </div>
    </div>
  </div>

  {#if isAuthor}
    <div class="ok-box">
      <strong>You are the author.</strong>
      <a href={`/author/statements/${stmt.slug}/edit`}>Edit this statement</a>
    </div>
  {/if}

  {#if currentUser}
    <div style="display:flex; align-items:center; gap: 12px; margin-top: 12px; flex-wrap: wrap;">
      <a class="btn" href={`/statements/${stmt.slug}/submit`}>Submit code</a>
      {#if mySubmissionCount !== null}
        <a class="muted" href="/submissions?statement_slug={stmt.slug}">Your submissions: {mySubmissionCount}</a>
      {/if}
    </div>
  {:else}
    <div style="margin-top: 12px;">
      <a class="btn" href="/login?mode=login">Sign in to submit code</a>
    </div>
  {/if}

  <div class="card" style="margin-top: 12px;">
    <h2>Reference solution</h2>
    {#if !showReference}
      <p class="muted" style="margin: 0 0 12px;">
        The reference solution is never shown by default. If you want to see it, confirm the spoiler warning.
      </p>
      {#if referenceError}
        <div class="error-box" style="margin-bottom: 12px;">{referenceError}</div>
      {/if}
      <button class="btn secondary btn-sm" type="button" disabled={referenceLoading} onclick={confirmAndLoadReference}>
        {referenceLoading ? 'Loading…' : 'Show reference solution'}
      </button>
    {:else}
      <div class="notice spoiler">
        <strong>Spoiler warning.</strong> This is the reference solution — it reveals the expected approach.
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
{/if}
