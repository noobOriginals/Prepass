<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { api, apiForm, ApiError, getToken } from '#lib/api';
  import { Alert, Button, Card } from '#lib/components/ui';
  import type {
    PracticeSessionDetail,
    StatementContestRef,
    StatementDetail,
    SubmissionCreated
  } from '#lib/types';

  let slug = $derived(page.params.slug as string);

  const EXPECTED_EXT: Record<string, string> = {
    python: '.py',
    cpp: '.cpp',
    java: '.java',
    rust: '.rs',
    c: '.c',
    go: '.go'
  };

  let stmt = $state<StatementDetail | null>(null);
  let loading = $state(true);
  let notFound = $state(false);
  let file = $state<File | null>(null);
  let fileError = $state<string | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);

  // Phase 30: the caller's active practice session — when it includes this
  // statement, the submission can be TAGGED with it (the "solve in this
  // session" flow). The checkbox is CHECKED BY DEFAULT (the explicit offer
  // the user can decline); the SERVER validates the tag regardless (the
  // UI can't forge it). A session that ends mid-page leaves a stale tag —
  // the API answers a clear 409 and the user can resubmit untagged.
  let practiceSession = $state<PracticeSessionDetail | null>(null);
  let tagSubmission = $state(true);

  // Phase 31: the LIVE contests (published + inside their window) that
  // include this statement — the statement-scoped surface
  // (GET /api/statements/{slug}/contests). When the caller arrived via the
  // statement page's "submit to this contest" offer, ?contest={slug}
  // pre-selects the contest; otherwise the first live contest is offered.
  // The checkbox is CHECKED BY DEFAULT (the Phase 30 pattern); the SERVER
  // validates the tag regardless. A submission may carry BOTH tags (the
  // documented decision — the columns are independent).
  let liveContests = $state<StatementContestRef[]>([]);
  let tagContest = $state(true);

  let expectedExt = $derived(stmt ? EXPECTED_EXT[stmt.language] ?? '' : '');
  const inPracticeSession = $derived(
    !!practiceSession &&
      practiceSession.items.some((item) => item.statement.slug === stmt?.slug)
  );
  // The contest the ?contest= param points at (when it is one of the live
  // contests); otherwise the first live contest.
  const contestParam = $derived(page.url.searchParams.get('contest'));
  const selectedContest = $derived(
    liveContests.find((c) => c.slug === contestParam) ??
      (liveContests.length > 0 ? liveContests[0] : null)
  );

  onMount(async () => {
    if (!getToken()) {
      goto('/login');
      return;
    }
    try {
      stmt = await api<StatementDetail>(`/statements/${slug}`);
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        notFound = true;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load statement';
      }
    }
    // The practice session is a bonus — its failure must never block the
    // submit form (the tag is optional; the server validates regardless).
    // Same for the live-contest surface (Phase 31).
    const [session, contests] = await Promise.all([
      api<PracticeSessionDetail | null>('/practice/sessions/current').catch(() => null),
      api<StatementContestRef[]>(`/statements/${encodeURIComponent(slug)}/contests`).catch(
        () => [] as StatementContestRef[]
      )
    ]);
    practiceSession = session;
    liveContests = contests;
    loading = false;
  });

  function pickFile(event: Event) {
    const input = event.target as HTMLInputElement;
    fileError = null;
    error = null;
    const picked = input.files?.[0];
    if (!picked) {
      file = null;
      return;
    }
    const ext = '.' + (picked.name.split('.').pop() ?? '').toLowerCase();
    if (ext !== expectedExt) {
      fileError = `Expected a ${expectedExt} file (statement language: ${stmt?.language.toUpperCase() ?? '?'})`;
      file = null;
      return;
    }
    if (picked.size > 256 * 1024) {
      fileError = 'File too large — maximum is 256 KiB';
      file = null;
      return;
    }
    file = picked;
  }

  async function submit() {
    if (!file) return;
    busy = true;
    error = null;
    try {
      const form = new FormData();
      form.append('file', file, file.name);
      // Phase 30: tag the submission with the active practice session when
      // the session includes this statement AND the user kept the checkbox
      // (the server validates the tag regardless — ownership, active,
      // inclusion).
      if (inPracticeSession && tagSubmission && practiceSession) {
        form.append('practice_session_id', practiceSession.id);
      }
      // Phase 31: tag the submission with the live contest when it includes
      // this statement AND the user kept the checkbox (the server validates
      // the tag regardless — published, inside the window, inclusion).
      // Both tags may ride one submission (the documented decision).
      if (selectedContest && tagContest) {
        form.append('contest_id', selectedContest.id);
      }
      const created = await apiForm<SubmissionCreated>(`/statements/${slug}/submissions`, form);
      goto(`/submissions/${created.id}`);
    } catch (e) {
      error = e instanceof Error ? e.message : 'Submission failed';
      busy = false;
    }
  }
</script>

<svelte:head><title>Submit — {stmt?.title ?? 'Prepass'}</title></svelte:head>

<p class="back-link"><a href={`/statements/${slug}`} class="muted">← Back to statement</a></p>

{#if loading}
  <p class="muted" role="status">Loading…</p>
{:else if notFound}
  <Card>
    <h1>Not found</h1>
    <p class="muted">This statement doesn't exist or isn't published.</p>
  </Card>
{:else if stmt}
  <h1>Submit code</h1>
  <p class="muted submit-intro">
    One single-file program, written in <strong>{stmt.language.toUpperCase()}</strong>.
    Your code is compiled and run in a sandbox against hidden subtasks — never on the API host.
  </p>

  {#if stmt.category === 'user_uploaded'}
    <Alert tone="warning">
      <strong>Not curator-verified.</strong> This statement was created by <strong><a href={`/u/${stmt.author_handle}`}>{stmt.author_handle}</a></strong> and has not been reviewed by a curator. Prepass and curators assume no liability for its content, scoring, or outcomes.
    </Alert>
  {/if}

  <form onsubmit={(e) => { e.preventDefault(); submit(); }}>
    <div class="file-field">
      <label for="source">Source file ({expectedExt})</label>
      <input id="source" type="file" accept={expectedExt} onchange={pickFile} />
    </div>
    {#if fileError}
      <Alert tone="danger">{fileError}</Alert>
    {:else if file}
      <p class="muted selected-file">
        Selected: <strong>{file.name}</strong> ({Math.round(file.size / 1024 * 10) / 10} KiB)
      </p>
    {/if}

    {#if error}
      <Alert tone="danger">{error}</Alert>
    {/if}

    {#if inPracticeSession && practiceSession}
      <!-- Phase 30: the tagging offer (checked by default — the user can
           decline; the server validates the tag regardless). -->
      <div class="session-tag">
        <label class="session-tag-label">
          <input type="checkbox" bind:checked={tagSubmission} />
          Count this submission toward my practice session
          ({practiceSession.time_budget_minutes} min budget)
        </label>
        <p class="muted session-tag-note">
          The submission is tagged with the session — its summary tracks the
          per-problem best during the session.
          <a href="/practice">View the session</a>.
        </p>
      </div>
    {/if}

    {#if selectedContest}
      <!-- Phase 31: the contest tagging offer (checked by default — the
           user can decline; the server validates the tag regardless —
           published, inside the window, inclusion). The ?contest= param
           pre-selects the contest the caller arrived from. -->
      <div class="session-tag">
        <label class="session-tag-label">
          <input type="checkbox" bind:checked={tagContest} />
          Count this submission toward the contest
          <a href={`/contests/${selectedContest.slug}`}>"{selectedContest.title}"</a>
        </label>
        <p class="muted session-tag-note">
          The window is open — the submission is tagged with the contest.
          {#if liveContests.length > 1}
            (+{liveContests.length - 1} more live contest{liveContests.length - 1 === 1 ? '' : 's'} —
            <a href="/contests">see all</a>)
          {/if}
        </p>
      </div>
    {/if}

    <div class="submit-row">
      <Button type="submit" disabled={!file || busy}>
        {busy ? 'Submitting…' : 'Submit for judging'}
      </Button>
      <span class="muted rate-note">
        Rate limit: 15 submissions per hour, enforced at submit time.
      </span>
    </div>
  </form>
{/if}

<style>
  .back-link {
    margin: 0 0 4px;
  }
  .submit-intro {
    margin-top: 0;
  }
  .file-field label {
    display: block;
    font-weight: 600;
    font-size: var(--text-sm);
    margin: var(--space-3) 0 var(--space-1);
  }
  .file-field input[type='file'] {
    width: 100%;
    padding: var(--space-2);
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-md);
    font: inherit;
    background: var(--color-surface);
    color: var(--color-text);
  }
  .selected-file {
    margin: var(--space-3) 0 0;
    font-size: 0.85rem;
  }
  .session-tag {
    margin-top: var(--space-4);
    background: var(--color-surface-sunken);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-3) var(--space-4);
  }
  .session-tag-label {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font-weight: 600;
    font-size: 0.9rem;
    cursor: pointer;
  }
  .session-tag-label input[type='checkbox'] {
    width: 16px;
    height: 16px;
    accent-color: var(--color-accent);
    flex-shrink: 0;
  }
  .session-tag-note {
    margin: var(--space-2) 0 0;
    font-size: 0.82rem;
  }
  .submit-row {
    margin-top: var(--space-4);
    display: flex;
    gap: 10px;
    align-items: center;
    flex-wrap: wrap;
  }
  .rate-note {
    font-size: 0.82rem;
  }
</style>