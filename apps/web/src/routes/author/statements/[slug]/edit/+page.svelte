<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { api, ApiError } from '#lib/api';
  import { getToken } from '#lib/auth';
  import StatementForm from '#lib/components/StatementForm.svelte';
  import CurationPanel from '#lib/components/CurationPanel.svelte';
  import GeneratorPanel from '#lib/components/GeneratorPanel.svelte';
  import RevisionHistory from '#lib/components/RevisionHistory.svelte';
  import ValidationPanel from '#lib/components/ValidationPanel.svelte';
  import { Alert, Badge, Button } from '#lib/components/ui';
  import type { AuthorStatement, CandidateSubtask, LintFinding } from '#lib/types';

  let slug = $derived(page.params.slug as string);
  let stmt = $state<AuthorStatement | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  // Phase 20: the quality-lint findings when a publish is BLOCKED (400
  // lint_failed) — surfaced right here, before publish.
  let lintFindings = $state<LintFinding[] | null>(null);
  let busy = $state(false);
  // Phase 19: bumped after every successful save so the revision history
  // re-loads (the edit records a revision with every save).
  let revisionTick = $state(0);
  // Phase 23: candidate subtasks returned from a completed test generation
  // (the GeneratorPanel) — handed to StatementForm, which consumes them as
  // DRAFT rows and clears the prop via the callback.
  let pendingCandidates = $state<CandidateSubtask[] | null>(null);

  // Phase 17 edit policy (mirrors the API rules):
  //   * pending curation locks the statement — the form is disabled and the
  //     API would answer a PUT/DELETE with 409 anyway;
  //   * editing a curated + approved statement demotes it to user-created
  //     (it leaves the Curated category and needs re-curation) — warned here;
  //   * delete is draft-only and blocked while statements have submissions —
  //     the API error is surfaced below the header when it happens.
  const curationPending = $derived(stmt?.curation_status === 'pending');
  const curatedApproved = $derived(
    stmt?.category === 'curated' && stmt?.curation_status === 'approved'
  );
  // Phase 18: closed is carried by closed_at, not by the status value —
  // a closed statement keeps status = 'published'.
  const stmtClosed = $derived(!!stmt?.closed_at);

  onMount(async () => {
    if (!getToken()) {
      goto('/login');
      return;
    }
    await load();
  });

  async function load() {
    loading = true;
    error = null;
    try {
      stmt = await api<AuthorStatement>(`/author/statements/${slug}`);
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load statement';
    } finally {
      loading = false;
    }
  }

  async function publish() {
    busy = true;
    error = null;
    lintFindings = null;
    try {
      stmt = await api<AuthorStatement>(`/author/statements/${slug}/publish`, { method: 'POST' });
    } catch (e) {
      error = e instanceof Error ? e.message : 'Publish failed';
      if (e instanceof ApiError) lintFindings = e.findings ?? null;
    } finally {
      busy = false;
    }
  }

  async function remove() {
    if (!confirm('Delete this draft? This cannot be undone.')) return;
    busy = true;
    error = null;
    try {
      await api(`/author/statements/${slug}`, { method: 'DELETE' });
      goto('/author/statements');
    } catch (e) {
      error = e instanceof Error ? e.message : 'Delete failed';
      busy = false;
    }
  }
</script>

<svelte:head><title>Edit {stmt?.title ?? 'statement'} — Prepass</title></svelte:head>

{#if loading}
  <p class="muted" role="status">Loading…</p>
{:else if error && !stmt}
  <Alert tone="danger">{error}</Alert>
  <div class="back-row">
    <Button variant="secondary" href="/author/statements">← My statements</Button>
  </div>
{:else if stmt}
  <div class="edit-head">
    <div>
      <h1 class="edit-title">{stmt.title}</h1>
      <p class="edit-badges">
        {#if stmt.closed_at}
          <Badge tone="warning">Closed</Badge>
        {:else}
          <Badge tone={stmt.status === 'published' ? 'success' : 'neutral'}>{stmt.status}</Badge>
        {/if}
        <Badge tone={stmt.category === 'curated' ? 'success' : 'warning'}>
          {stmt.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}
        </Badge>
      </p>
    </div>
    {#if stmt.status === 'draft'}
      <div class="edit-actions">
        <Button disabled={busy} onclick={publish}>Publish</Button>
        <Button
          variant="danger"
          disabled={busy || curationPending}
          title={curationPending
            ? 'Curation in progress — wait for the decision or reject to delete'
            : undefined}
          onclick={remove}
        >
          Delete
        </Button>
      </div>
    {:else}
      <Button variant="secondary" href={`/statements/${stmt.slug}`}>
        {stmtClosed ? 'View' : 'View published'}
      </Button>
    {/if}
  </div>

  {#if stmtClosed}
    <Alert tone="warning" title="This statement is closed">
      A moderator took it down: it no longer appears in browse and does not accept new
      submissions{stmt?.closed_reason ? ` — reason: ${stmt.closed_reason}` : ''}. You keep
      access to it (and to your results); only a moderator can reopen it.
    </Alert>
  {/if}

  {#if curationPending}
    <Alert tone="info" title="Curation in progress">
      This statement is under curator review and is locked: editing (and deleting) it will be
      rejected until the curator decides. You will be able to edit again after the decision —
      a rejection comes back with feedback you can act on.
    </Alert>
  {/if}

  {#if curatedApproved}
    <Alert tone="warning" title="Editing will demote this statement">
      This statement is curator-verified. Saving changes removes the verification: it moves back
      to the user-created category and must be submitted for curation again to regain the
      “Curator-verified” badge.
    </Alert>
  {/if}

  {#if error}
    <Alert tone="danger">{error}</Alert>
  {/if}

  {#if lintFindings && lintFindings.length > 0}
    <Alert tone="warning" title="Quality lint — fix these before publishing">
      <ul class="lint-list">
        {#each lintFindings as f, i (i)}
          <li><code>{f.code}</code> — {f.message}</li>
        {/each}
      </ul>
    </Alert>
  {/if}

  <div class="edit-stack">
    <CurationPanel statement={stmt} />
    <StatementForm
      mode="edit"
      statement={stmt}
      locked={curationPending}
      pendingCandidates={pendingCandidates}
      onCandidatesAdded={() => (pendingCandidates = null)}
      onSaved={(updated) => {
        // Phase 20: refresh the page's statement from the save response —
        // the sibling panels (validation, curation) gate on its fields
        // (reference solutions, curation state), and the header badges
        // follow the demote-on-edit rule without a reload. The form itself
        // only reads `statement` on mount, so its draft state is kept.
        stmt = updated;
        revisionTick++;
      }}
    />
    <GeneratorPanel
      statement={stmt}
      onCandidates={(candidates) => (pendingCandidates = candidates)}
    />
    <ValidationPanel statement={stmt} />
    <RevisionHistory slug={slug} refresh={revisionTick} />
  </div>
{/if}

<style>
  .back-row {
    margin-top: var(--space-3);
  }
  .edit-head {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .edit-title {
    margin-bottom: 2px;
  }
  .edit-badges {
    margin: 0;
    display: flex;
    gap: var(--space-2);
    align-items: center;
    flex-wrap: wrap;
  }
  .edit-actions {
    display: flex;
    gap: var(--space-2);
  }
  .edit-stack {
    display: grid;
    gap: var(--space-3);
    margin-top: var(--space-3);
  }
  .lint-list {
    margin: 6px 0 0;
    padding-left: 18px;
    font-size: 0.85rem;
  }
  .lint-list code {
    font-size: 0.8rem;
  }
</style>