<script lang="ts">
  import { onMount } from 'svelte';
  import { api } from '#lib/api';
  import type { AuthorStatement, CurationRequest } from '#lib/types';

  let { statement }: { statement: AuthorStatement } = $props();

  let requests = $state<CurationRequest[] | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let loading = $state(true);

  const isPublished = $derived(statement.status === 'published');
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
    try {
      await api(`/author/statements/${statement.slug}/curation-requests`, { method: 'POST' });
      await loadRequests();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Submit failed';
    } finally {
      busy = false;
    }
  }

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }
</script>

<div class="card">
  <h2>Curation</h2>

  {#if !isPublished}
    <p class="muted" style="margin: 0;">
      Publish this statement first — curation review happens on published statements.
    </p>
  {:else if isCurated}
    <div class="ok-box">
      <strong>Curator-verified ✓</strong> This statement was approved by a curator and now lives in the
      Curated category. The author remains the original uploader.
    </div>
  {:else if loading}
    <p class="muted" style="margin: 0;">Loading curation status…</p>
  {:else}
    {#if latest}
      {#if latest.decision === 'pending'}
        <div class="notice">
          {#if latest.reference_solution_passed === null}
            <strong>Auto-check running…</strong> The reference solution is being run against all
            subtasks. This usually takes a moment.
          {:else}
            <strong>Under curator review.</strong>
            The reference solution passed the auto-check — the curator is reviewing the statement now.
          {/if}
        </div>
        <p class="muted" style="margin: 8px 0 0; font-size: 0.85rem;">
          Submitted {formatDate(latest.created_at)} · {latest.reference_solution_passed === null ? 'auto-check in progress' : 'auto-check passed'}
        </p>
      {:else if latest.decision === 'rejected'}
        <div class="error-box">
          <strong>Rejected</strong>
          {#if latest.note}
            <div style="margin-top: 8px; white-space: pre-wrap; font-size: 0.85rem;">{latest.note}</div>
          {:else}
            <div style="margin-top: 4px;">No feedback was provided.</div>
          {/if}
        </div>
        <p class="muted" style="margin: 8px 0 0; font-size: 0.85rem;">
          Fix the statement and resubmit — the reference solution will be checked again.
        </p>
      {:else}
        <div class="ok-box">
          <strong>Approved ✓</strong> The curator approved this statement.
        </div>
      {/if}
    {:else}
      <p class="muted" style="margin: 0 0 12px;">
        Submit this statement for curation: the reference solution is run against all subtasks in a
        sandbox, then a curator reviews the statement text, scorer and subtasks. Approval moves it
        to the Curated category (author stays the original uploader).
      </p>
      {#if noSolutions}
        <p class="muted" style="margin: 0; font-size: 0.85rem;">
          Add at least one reference solution (matching the statement language) before submitting.
        </p>
      {/if}
    {/if}

    {#if error}
      <div class="error-box" style="margin-top: 12px;">{error}</div>
    {/if}

    {#if latest?.decision !== 'pending' && !isCurated}
      <button
        class="btn"
        type="button"
        disabled={busy || noSolutions}
        onclick={submitForCuration}
        style="margin-top: 12px;"
      >
        {busy ? 'Submitting…' : latest?.decision === 'rejected' ? 'Resubmit statement' : 'Submit for curation'}
      </button>
    {/if}
  {/if}
</div>
