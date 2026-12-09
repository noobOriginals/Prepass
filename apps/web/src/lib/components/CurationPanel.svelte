<script lang="ts">
  // Curation status panel (Phase 14 migration): kit Card/Alert/Button;
  // state flow and API calls unchanged.
  import { onMount } from 'svelte';
  import { api, ApiError } from '#lib/api';
  import { Alert, Button, Card } from '#lib/components/ui';
  import type { AuthorStatement, CurationRequest, LintFinding } from '#lib/types';

  let { statement }: { statement: AuthorStatement } = $props();

  let requests = $state<CurationRequest[] | null>(null);
  let error = $state<string | null>(null);
  // Phase 20: the quality-lint findings when the submit is BLOCKED (400
  // lint_failed) — surfaced right here, before curation.
  let lintFindings = $state<LintFinding[] | null>(null);
  let busy = $state(false);
  let loading = $state(true);

  const isPublished = $derived(statement.status === 'published');
  // Phase 18: closed is carried by closed_at, not the status value — a
  // closed statement keeps status = 'published' but cannot enter curation
  // (the API answers 409); only a moderator can reopen it.
  const isClosed = $derived(!!statement.closed_at);
  const isCurated = $derived(statement.category === 'curated');
  const latest = $derived(requests && requests.length > 0 ? requests[0] : null);
  const noSolutions = $derived(statement.reference_solutions.length === 0);

  async function loadRequests() {
    try {
      requests = await api<CurationRequest[]>(`/author/statements/${statement.slug}/curation-requests`);
    } catch {
      requests = [];
    } finally {
      loading = false;
    }
  }

  onMount(loadRequests);

  async function submitForCuration() {
    busy = true;
    error = null;
    lintFindings = null;
    try {
      await api(`/author/statements/${statement.slug}/curation-requests`, { method: 'POST' });
      await loadRequests();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Submit failed';
      if (e instanceof ApiError) lintFindings = e.findings ?? null;
    } finally {
      busy = false;
    }
  }

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }
</script>

<!-- Root class for e2e/UI scoping (the Phase 23 GeneratorPanel sibling
     alert would otherwise collide with page-wide `.pp-alert--*` locators). -->
<Card class="curation-panel">
  <h2>Curation</h2>

  {#if isClosed}
    <p class="muted panel-note">
      This statement is closed — it cannot be submitted for curation until a moderator reopens it.
    </p>
  {:else if !isPublished}
    <p class="muted panel-note">
      Publish this statement first — curation review happens on published statements.
    </p>
  {:else if isCurated}
    <Alert tone="success">
      <strong>Curator-verified ✓</strong> This statement was approved by a curator and now lives in the
      Curated category. The author remains the original uploader.
    </Alert>
  {:else if loading}
    <p class="muted panel-note">Loading curation status…</p>
  {:else}
    {#if latest}
      {#if latest.decision === 'pending'}
        <Alert tone="info">
          {#if latest.reference_solution_passed === null}
            <strong>Auto-check running…</strong> The reference solution is being run against all
            subtasks. This usually takes a moment.
          {:else}
            <strong>Under curator review.</strong>
            The reference solution passed the auto-check — the curator is reviewing the statement now.
          {/if}
        </Alert>
        <p class="muted panel-meta">
          Submitted {formatDate(latest.created_at)} · {latest.reference_solution_passed === null ? 'auto-check in progress' : 'auto-check passed'}
        </p>
      {:else if latest.decision === 'rejected'}
        <Alert tone="danger">
          <strong>Rejected</strong>
          {#if latest.note}
            <div class="reject-note">{latest.note}</div>
          {:else}
            <div class="reject-note-small">No feedback was provided.</div>
          {/if}
        </Alert>
        <p class="muted panel-meta">
          Fix the statement and resubmit — the reference solution will be checked again.
        </p>
      {:else}
        <Alert tone="success">
          <strong>Approved ✓</strong> The curator approved this statement.
        </Alert>
      {/if}
      {#if latest.has_newer_revisions && latest.decision !== 'pending'}
        <p class="muted panel-meta">
          Note: the statement has newer revisions than this request (Phase 19 revision
          history) — resubmit so the reviewer sees the current version.
        </p>
      {/if}
    {:else}
      <p class="muted panel-note">
        Submit this statement for curation: the reference solution is run against all subtasks in a
        sandbox, then a curator reviews the statement text, scorer and subtasks. Approval moves it
        to the Curated category (author stays the original uploader).
      </p>
      {#if noSolutions}
        <p class="muted panel-note-small">
          Add at least one reference solution (matching the statement language) before submitting.
        </p>
      {/if}
    {/if}

    {#if error}
      <Alert tone="danger">{error}</Alert>
    {/if}

    {#if lintFindings && lintFindings.length > 0}
      <Alert tone="warning" title="Quality lint — fix these before submitting for curation">
        <ul class="lint-list">
          {#each lintFindings as f, i (i)}
            <li><code>{f.code}</code> — {f.message}</li>
          {/each}
        </ul>
      </Alert>
    {/if}

    {#if latest?.decision !== 'pending' && !isCurated}
      <div class="panel-submit">
        <Button
          disabled={busy || noSolutions}
          onclick={submitForCuration}
        >
          {busy ? 'Submitting…' : latest?.decision === 'rejected' ? 'Resubmit statement' : 'Submit for curation'}
        </Button>
      </div>
    {/if}
  {/if}
</Card>

<style>
  .panel-note {
    margin: 0;
  }
  .panel-note-small {
    margin: 0;
    font-size: 0.85rem;
  }
  .panel-meta {
    margin: var(--space-2) 0 0;
    font-size: 0.85rem;
  }
  .reject-note {
    margin-top: var(--space-2);
    white-space: pre-wrap;
    font-size: 0.85rem;
  }
  .reject-note-small {
    margin-top: 4px;
  }
  .lint-list {
    margin: 6px 0 0;
    padding-left: 18px;
    font-size: 0.85rem;
  }
  .lint-list code {
    font-size: 0.8rem;
  }
  .panel-submit {
    margin-top: var(--space-3);
  }
</style>