<script lang="ts">
  // Contest detail (Phase 31 + Phase 32) — the public contest page + the
  // management surface for creators/admins + the STANDINGS (Phase 32 — the
  // live/final board over the window).
  //
  // Visibility is the API's job: private contests 404 for non-managers (the
  // documented 404-vs-403 choice) — this page renders the 404 as the
  // not-found card. Problems whose statements left the public surface
  // (unpublished/closed) never arrive (the API filters them — the
  // collections' item rule).
  //
  // The window status is the server-computed `window_state` (not_started /
  // open / ended) + a local countdown tick (the practice session's pattern:
  // the server's value is the baseline; the tick counts down locally; when
  // it crosses zero the page re-fetches — the server is authoritative).
  //
  // The STANDINGS (Phase 32) complement the window card: the board is
  // LIVE until `ends_at` and FINAL after (the server computes the state
  // lazily — the page just renders it). The card shows for published +
  // finished contests (a draft has no board — nothing can be tagged before
  // publication; a cancelled contest never ran). The board is the Phase 29
  // leaderboard pattern: rank rendering, the caller's row highlighted, the
  // "your rank" strip + the opt-out note.
  //
  // Management (the `is_manager` flag rides the DTO — creator or admin):
  //   * DRAFT: fully editable (the Edit modal — title/description/window/
  //     visibility → PATCH); add/remove problems (the problem set is
  //     mutable while draft); Publish / Cancel.
  //   * PUBLISHED: the window + the problem set are LOCKED (the contest is
  //     live — the Edit modal disables the window fields; no add/remove);
  //     the card fields (title/description/visibility) stay editable;
  //     Finish / Cancel.
  //   * FINISHED / CANCELLED: immutable (no controls — the record is
  //     frozen).
  //
  // Route convention: onMount fetch (no load functions — the repo's
  // pattern; the page re-fetches per navigation like every other page).
  import { onMount, onDestroy } from 'svelte';
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { api, ApiError, getToken } from '#lib/api';
  import Markdown from '#lib/components/Markdown.svelte';
  import type {
    ContestDetail,
    ContestProblem,
    ContestStandingsResponse,
    ContestVisibility,
    StatementDetail,
    UpdateContestRequest,
    UserRole
  } from '#lib/types';
  import {
    Alert,
    Badge,
    Button,
    Card,
    Input,
    Modal,
    Select,
    Skeleton,
    Table,
    Textarea,
    type SelectOption,
    type TableColumn,
    type Tone
  } from '#lib/components/ui';

  let slug = $derived(page.params.slug as string);
  let detail = $state<ContestDetail | null>(null);
  let loading = $state(true);
  let notFound = $state(false);
  let error = $state<string | null>(null);
  /** Manager-action errors (edit/add/remove/transition) — surfaced as an
   * Alert above the controls. */
  let actionError = $state<string | null>(null);

  const isManager = $derived(!!detail?.is_manager);
  const isDraft = $derived(detail?.status === 'draft');
  const isPublished = $derived(detail?.status === 'published');
  const isTerminal = $derived(
    detail?.status === 'finished' || detail?.status === 'cancelled'
  );

  // ---- the standings (Phase 32) ----------------------------------------
  // The board renders for published + finished contests (a draft has no
  // board — nothing can be tagged before publication; a cancelled contest
  // never ran). The API computes the live/final state lazily — the page
  // renders it; the window-crossing re-fetch (the countdown tick's load())
  // flips LIVE → FINAL automatically.
  let standings = $state<ContestStandingsResponse | null>(null);
  let standingsLoading = $state(false);
  let standingsError = $state<string | null>(null);

  const showStandings = $derived(
    detail !== null && (detail.status === 'published' || detail.status === 'finished')
  );

  const boardProblems = $derived(standings?.problems ?? []);

  // The board's columns (the Phase 29 leaderboard pattern): #, User, one
  // column per problem, Total.
  const standingsColumns = $derived<TableColumn[]>([
    { key: 'rank', label: '#' },
    { key: 'handle', label: 'User' },
    ...boardProblems.map((problem) => ({
      key: problem.statement_id,
      label: problem.statement_title
    })),
    { key: 'total', label: 'Total', align: 'right' }
  ]);

  // Role badge tones (the leaderboards' documented mapping — staff roles
  // get the louder tones; plain users render no badge in the row).
  function roleTone(role: UserRole): Tone {
    switch (role) {
      case 'admin':
        return 'warning';
      case 'curator':
        return 'info';
      case 'moderator':
      case 'author':
        return 'accent';
      default:
        return 'neutral';
    }
  }

  function fmtScore(value: number): string {
    return `${value.toFixed(1)}%`;
  }

  const signedIn = $derived(getToken() !== null);

  /** Fetch the board (best-effort auth — the api() helper rides the stored
   *  token; the board itself is public per the contest's visibility). No-ops
   *  (and clears) when the contest does not show a board. */
  async function loadStandings(): Promise<void> {
    if (!showStandings) {
      standings = null;
      return;
    }
    standingsLoading = true;
    standingsError = null;
    try {
      standings = await api<ContestStandingsResponse>(
        `/contests/${encodeURIComponent(slug)}/standings`
      );
    } catch (e) {
      standings = null;
      standingsError = e instanceof Error ? e.message : 'Failed to load the standings';
    } finally {
      standingsLoading = false;
    }
  }

  // ---- the window countdown (the local tick; the server's window_state
  // is the baseline — crossing zero re-fetches) ----
  // The baseline (seconds until the next transition) is computed ONCE per
  // load from the server's window vs the local clock; the tick counts DOWN
  // from it (the practice session's pattern: the server's value is the
  // baseline, the local tick adds the elapsed). When the countdown crosses
  // zero the page re-fetches (the server is authoritative — the state may
  // have transitioned, or the clocks may disagree). The clock-skew guard:
  // a baseline that is ALREADY <= 0 never arms the tick (no re-fetch loop —
  // the server's state renders as-is).
  let tick = $state(0);
  let baseline = $state<number | null>(null);
  let timer: ReturnType<typeof setInterval> | null = null;

  /** The seconds until the next window transition at THIS instant (the
   *  load-time baseline); null when there is no upcoming transition
   *  (ended / not published / not loaded). */
  function computeBaseline(): number | null {
    if (!detail || detail.status !== 'published') return null;
    if (detail.window_state === 'not_started') {
      return Math.floor((new Date(detail.starts_at).getTime() - Date.now()) / 1000);
    }
    if (detail.window_state === 'open') {
      return Math.floor((new Date(detail.ends_at).getTime() - Date.now()) / 1000);
    }
    return null;
  }

  function armTick() {
    disarmTick();
    tick = 0;
    baseline = computeBaseline();
    if (baseline === null || baseline <= 0) {
      // Ended, not published, or the local clock already disagrees with
      // the server's window (skew) — render the server's state, no tick.
      return;
    }
    timer = setInterval(() => {
      tick += 1;
      // The countdown crossed zero (a live transition or skew) — re-sync
      // from the server (the authoritative window_state) and re-arm.
      if ((baseline ?? 0) - tick <= 0) {
        disarmTick();
        void load();
      }
    }, 1000);
  }

  function disarmTick() {
    if (timer !== null) {
      clearInterval(timer);
      timer = null;
    }
  }

  onDestroy(disarmTick);

  /** The live countdown (baseline − tick), clamped at 0. */
  function countdownSeconds(): number | null {
    if (baseline === null) return null;
    return Math.max(0, baseline - tick);
  }

  /** "2h 05m 03s"-style countdown text (days omitted at this scale). */
  function formatCountdown(totalSeconds: number): string {
    const s = Math.max(0, totalSeconds);
    const hours = Math.floor(s / 3600);
    const minutes = Math.floor((s % 3600) / 60);
    const seconds = s % 60;
    const pad = (n: number) => String(n).padStart(2, '0');
    return hours > 0 ? `${hours}h ${pad(minutes)}m ${pad(seconds)}s` : `${minutes}m ${pad(seconds)}s`;
  }

  function formatDateTime(iso: string): string {
    return new Date(iso).toLocaleString();
  }

  // ---- the edit modal ----
  let editOpen = $state(false);
  let editTitle = $state('');
  let editDescription = $state('');
  let editStartsAt = $state('');
  let editEndsAt = $state('');
  let editVisibility = $state('public');
  let editBusy = $state(false);
  let editError = $state<string | null>(null);

  const VISIBILITY_OPTIONS: SelectOption[] = [
    { value: 'public', label: 'Public — visible to everyone' },
    { value: 'private', label: 'Private — only me' }
  ];

  async function load() {
    loading = true;
    error = null;
    try {
      detail = await api<ContestDetail>(`/contests/${encodeURIComponent(slug)}`);
      notFound = false;
      armTick();
      // The board (Phase 32) — fetched alongside the detail (the card has
      // its own loading state; the detail render never waits for it).
      void loadStandings();
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        notFound = true;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load the contest';
      }
    } finally {
      loading = false;
    }
  }

  onMount(load);

  // ---- manager actions --------------------------------------------------

  function openEdit(): void {
    if (!detail) return;
    editTitle = detail.title;
    editDescription = detail.description_md;
    editStartsAt = toLocalInputValue(new Date(detail.starts_at));
    editEndsAt = toLocalInputValue(new Date(detail.ends_at));
    editVisibility = detail.visibility;
    editError = null;
    editOpen = true;
  }

  /** A Date → the `datetime-local` input's value (local time, no seconds). */
  function toLocalInputValue(d: Date): string {
    const pad = (n: number) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
  }

  async function saveEdit(): Promise<void> {
    if (!detail) return;
    const title = editTitle.trim();
    if (!title) {
      editError = 'Give the contest a title';
      return;
    }
    const starts = new Date(editStartsAt);
    const ends = new Date(editEndsAt);
    const windowLocked = detail.status === 'published';
    if (!windowLocked && (ends <= starts)) {
      editError = 'The end must be after the start';
      return;
    }
    editBusy = true;
    editError = null;
    try {
      const body: UpdateContestRequest = {
        title,
        description_md: editDescription.trim(),
        visibility: editVisibility as ContestVisibility
      };
      // The window is only sent while draft (published → locked; the API
      // would 409 a window touch — the form disables the fields too).
      if (!windowLocked) {
        body.starts_at = starts.toISOString();
        body.ends_at = ends.toISOString();
      }
      detail = await api<ContestDetail>(`/contests/${detail.slug}`, {
        method: 'PATCH',
        body
      });
      editOpen = false;
      armTick();
    } catch (e) {
      editError = e instanceof Error ? e.message : 'Failed to update the contest';
    } finally {
      editBusy = false;
    }
  }

  // Add-problem form (the lean slug form — the collections' owner add
  // path: resolve the slug → the statement UUID via the public detail —
  // which 404s drafts/closed, matching the problems' visibility rule).
  let addSlug = $state('');
  let addBusy = $state(false);

  async function addProblem(): Promise<void> {
    const target = addSlug.trim();
    if (!target || !detail || addBusy) return;
    addBusy = true;
    actionError = null;
    try {
      const stmt = await api<StatementDetail>(`/statements/${encodeURIComponent(target)}`);
      detail = await api<ContestDetail>(`/contests/${detail.slug}/problems`, {
        method: 'POST',
        body: { statement_id: stmt.id }
      });
      addSlug = '';
    } catch (e) {
      actionError =
        e instanceof ApiError && e.status === 404
          ? `No published statement found for "${target}"`
          : e instanceof Error
            ? e.message
            : 'Failed to add the problem';
    } finally {
      addBusy = false;
    }
  }

  async function removeProblem(problem: ContestProblem): Promise<void> {
    if (!detail) return;
    actionError = null;
    try {
      await api(`/contests/${detail.slug}/problems/${problem.statement_id}`, {
        method: 'DELETE'
      });
      detail = {
        ...detail,
        problems: detail.problems.filter((p) => p.statement_id !== problem.statement_id),
        problem_count: Math.max(0, detail.problem_count - 1)
      };
    } catch (e) {
      actionError = e instanceof Error ? e.message : 'Failed to remove the problem';
    }
  }

  async function transition(action: 'publish' | 'finish' | 'cancel'): Promise<void> {
    if (!detail) return;
    if (
      action === 'cancel' &&
      !confirm(
        `Cancel the contest "${detail.title}"?\n\nCancellation is terminal — the contest can never run. Submissions already tagged survive (untagged).`
      )
    ) {
      return;
    }
    if (
      action === 'finish' &&
      !confirm(`Finish the contest "${detail.title}"?\n\nFinishing is terminal — the contest stops accepting tagged submissions.`)
    ) {
      return;
    }
    actionError = null;
    try {
      detail = await api<ContestDetail>(`/contests/${detail.slug}/${action}`, {
        method: 'POST'
      });
      armTick();
      // The transition may have moved the contest in or out of the board's
      // lifecycle (draft → published: the board appears; published →
      // finished: the record freezes; → cancelled: the board hides).
      void loadStandings();
    } catch (e) {
      actionError = e instanceof Error ? e.message : `Failed to ${action} the contest`;
    }
  }
</script>

<svelte:head>
  <title>{detail ? `${detail.title} — Prepass` : 'Contest — Prepass'}</title>
</svelte:head>

{#if loading}
  <p class="sr-only" role="status">Loading…</p>
  <Skeleton width="45%" height="24px" />
{:else if error}
  <Alert tone="danger">{error}</Alert>
{:else if notFound || !detail}
  <Card>
    <h1>Not found</h1>
    <p class="muted">
      This contest doesn't exist, is private, or you don't have access to
      it. <a href="/contests">Browse contests</a>.
    </p>
  </Card>
{:else}
  <p class="back-link"><a href="/contests" class="muted">← Contests</a></p>

  <div class="contest-head">
    <div>
      <h1>{detail.title}</h1>
      <div class="contest-badges">
        {#if detail.status === 'published'}
          {#if detail.window_state === 'open'}
            <Badge tone="success">Live</Badge>
          {:else if detail.window_state === 'not_started'}
            <Badge tone="accent">Scheduled</Badge>
          {:else}
            <Badge tone="neutral">Ended</Badge>
          {/if}
        {:else if detail.status === 'draft'}
          <Badge tone="neutral">Draft</Badge>
        {:else if detail.status === 'finished'}
          <Badge tone="neutral">Finished</Badge>
        {:else}
          <Badge tone="danger">Cancelled</Badge>
        {/if}
        {#if detail.visibility === 'private'}
          <Badge tone="neutral">Private</Badge>
        {/if}
        {#if isManager}
          <Badge tone="accent">You manage this</Badge>
        {/if}
      </div>
    </div>
    {#if isManager && !isTerminal}
      <div class="head-actions">
        {#if isDraft}
          <Button size="sm" onclick={() => void transition('publish')}>Publish</Button>
        {:else if isPublished}
          <Button size="sm" variant="secondary" onclick={() => void transition('finish')}>Finish</Button>
        {/if}
        <Button size="sm" variant="danger" onclick={() => void transition('cancel')}>Cancel</Button>
      </div>
    {/if}
  </div>

  {#if actionError}
    <Alert tone="danger">{actionError}</Alert>
  {/if}

  <!-- the window status (server window_state + the local countdown) -->
  <div class="window-card">
    <Card>
      {#if detail.status === 'published' && detail.window_state === 'open'}
        {@const remaining = countdownSeconds()}
        <p class="window-live" role="status">
          <strong>The window is open.</strong>
          {#if remaining !== null}
            Ends in {formatCountdown(remaining)}.
          {/if}
        </p>
        <p class="muted window-note">
          Submissions you make now on the contest's problems are tagged with
          the contest — open a problem and use its submit flow.
        </p>
      {:else if detail.status === 'published' && detail.window_state === 'not_started'}
        {@const remaining = countdownSeconds()}
        <p class="window-scheduled" role="status">
          <strong>Starts</strong> {formatDateTime(detail.starts_at)}
          {#if remaining !== null}
            — in {formatCountdown(remaining)}.
          {:else}
            .
          {/if}
        </p>
        <p class="muted window-note">
          The window opens at the start time; submissions are tagged only
          inside it.
        </p>
      {:else if detail.status === 'published'}
        <p class="window-ended" role="status">
          <strong>The window has closed</strong> ({formatDateTime(detail.ends_at)}).
          The standings below are FINAL.
          {#if isManager}
            Finish the contest when you're ready to record it.
          {/if}
        </p>
      {:else if detail.status === 'draft'}
        <p class="muted window-note">
          Window: {formatDateTime(detail.starts_at)} – {formatDateTime(detail.ends_at)}
          (draft — not published yet; the window may be edited while draft).
        </p>
      {:else}
        <p class="muted window-note">
          Window: {formatDateTime(detail.starts_at)} – {formatDateTime(detail.ends_at)}
          — {detail.status}.
        </p>
      {/if}
    </Card>
  </div>

  <!-- the standings (Phase 32) — the live/final board over the window -->
  {#if showStandings}
    <div class="standings-card">
      <Card>
        {#if standingsLoading && !standings}
          <p class="muted" role="status">Loading standings…</p>
        {:else if standingsError && !standings}
          <Alert tone="danger">{standingsError}</Alert>
        {:else if standings}
          <div class="standings-head">
            <h2>Standings</h2>
            {#if standings.state === 'live'}
              <Badge tone="success">Live</Badge>
            {:else}
              <Badge tone="neutral">Final</Badge>
            {/if}
          </div>
          <p class="muted standings-note">
            {#if standings.state === 'live'}
              The board updates live as in-window submissions are judged.
            {:else}
              The window has closed — these are the final standings.
            {/if}
            A user's total is the sum of their per-problem bests inside the
            window; ties go to the earlier achievement.
          </p>

          {#if standings.entries.length === 0}
            <p class="muted standings-empty">
              No ranked submissions yet{#if standings.state === 'live'} — the
              board fills as submissions are judged inside the
              window.{/if}
            </p>
          {:else}
            <div class="standings-scroll">
              <Table
                columns={standingsColumns}
                rows={standings.entries}
                rowKey={(row) => String(row.rank)}
                rowClass={(row) => (row.is_you ? 'row-you' : '')}
              >
                {#snippet cell(row)}
                  <td>{row.rank}</td>
                  <td>
                    <a class="standings-user" href={`/u/${row.handle}`}>{row.handle}</a>
                    {#if row.role !== 'user'}
                      <Badge tone={roleTone(row.role)}>{row.role}</Badge>
                    {/if}
                  </td>
                  {#each boardProblems as problem (problem.statement_id)}
                    {@const best = row.problems.find(
                      (b) => b.statement_id === problem.statement_id
                    )}
                    <td class="num-cell">{best ? fmtScore(best.best_score) : '–'}</td>
                  {/each}
                  <td class="num-cell"><strong>{fmtScore(row.total)}</strong></td>
                {/snippet}
              </Table>
            </div>
          {/if}

          <p class="muted standings-meta">
            {standings.participants} {standings.participants === 1 ? 'participant' : 'participants'} ·
            only in-window scored submissions count
          </p>

          {#if standings.you}
            <div class="your-rank">
              <strong>
                Your rank: #{standings.you.rank} — total {fmtScore(standings.you.total)}
              </strong>
              <span class="muted">
                across {standings.you.problems_scored}
                {standings.you.problems_scored === 1 ? 'problem' : 'problems'}
              </span>
            </div>
            {#if standings.you.opted_out}
              <Alert tone="info" title="You're opted out of public boards">
                Only you can see this row — other users don't see your handle or
                scores on public boards, including this contest's standings.
                Manage this on your <a href="/account">account page</a>.
              </Alert>
            {/if}
          {:else if signedIn}
            <p class="muted your-rank-note">
              You have no scored submissions inside this contest's window yet —
              solve a problem during the window to get on the board.
            </p>
          {:else}
            <p class="muted your-rank-note">
              <a href="/login?mode=login">Sign in</a> to see your rank.
            </p>
          {/if}
        {/if}
      </Card>
    </div>
  {/if}

  {#if detail.description_md}
    <div class="contest-desc">
      <Markdown source={detail.description_md} />
    </div>
  {/if}

  <p class="muted contest-meta">
    by {detail.creator_handle} ·
    {detail.problem_count} problem{detail.problem_count === 1 ? '' : 's'}
    {#if detail.you}
      · your submissions: {detail.you.submission_count}
    {/if}
  </p>

  {#if isManager && !isTerminal}
    <div class="manage-card">
    <Card>
      <h2>Manage</h2>
      {#if isDraft}
        <p class="muted manage-note">
          The contest is a draft — edit the schedule, add or remove problems,
          then publish. Once published, the window and the problem set lock
          (the contest is live).
        </p>
      {:else if isPublished}
        <p class="muted manage-note">
          The contest is live — the window and the problem set are locked.
          The card fields (title/description/visibility) stay editable.
        </p>
      {/if}
      <div class="manage-actions">
        <Button variant="secondary" size="sm" onclick={openEdit}>Edit</Button>
      </div>

      {#if isDraft}
        <form
          class="add-form"
          onsubmit={(event) => {
            event.preventDefault();
            void addProblem();
          }}
        >
          <Input
            bind:value={addSlug}
            label="Add a problem (statement slug)"
            placeholder="e.g. two-sum"
            aria-label="Add a problem (statement slug)"
          />
          <Button type="submit" disabled={addBusy || !addSlug.trim()}>
            {addBusy ? 'Adding…' : 'Add problem'}
          </Button>
        </form>
      {/if}
    </Card>
    </div>
  {/if}

  <h2>Problems</h2>
  {#if detail.problems.length === 0}
    <p class="muted">
      {#if isManager && isDraft}
        No problems yet — add one above (only published, open statements can
        join a contest).
      {:else}
        This contest has no visible problems.
      {/if}
    </p>
  {:else}
    <ul class="problem-list">
      {#each detail.problems as problem (problem.statement_id)}
        <li class="problem-row">
          <span class="problem-pos muted" aria-hidden="true">{problem.position + 1}</span>
          <div class="problem-info">
            <a class="problem-title" href={`/statements/${problem.statement.slug}`}>
              {problem.statement.title}
            </a>
            <span class="muted problem-meta">
              {problem.statement.language.toUpperCase()} · {problem.statement.io_mode} I/O · by
              <a href={`/u/${problem.statement.author_handle}`}>{problem.statement.author_handle}</a>
            </span>
          </div>
          <div class="problem-actions">
            {#if detail.status === 'published' && detail.window_state === 'open'}
              <Button
                size="sm"
                variant="secondary"
                href={`/statements/${problem.statement.slug}/submit?contest=${encodeURIComponent(detail.slug)}`}
              >
                Solve
              </Button>
            {:else}
              <Button size="sm" variant="ghost" href={`/statements/${problem.statement.slug}`}>
                View
              </Button>
            {/if}
            {#if isManager && isDraft}
              <Button
                size="sm"
                variant="danger"
                onclick={() => void removeProblem(problem)}
              >
                Remove
              </Button>
            {/if}
          </div>
        </li>
      {/each}
    </ul>
  {/if}
{/if}

<Modal bind:open={editOpen} title="Edit contest">
  <div class="edit-form">
    <Input bind:value={editTitle} label="Title" maxlength={120} />
    <Textarea bind:value={editDescription} label="Description (markdown)" rows={3} maxlength={2000} />
    <div class="window-row">
      <Input
        bind:value={editStartsAt}
        label="Starts at"
        type="datetime-local"
        disabled={detail?.status === 'published'}
      />
      <Input
        bind:value={editEndsAt}
        label="Ends at"
        type="datetime-local"
        disabled={detail?.status === 'published'}
      />
    </div>
    {#if detail?.status === 'published'}
      <p class="muted edit-note">
        The window is locked once the contest is published (the contest is
        live).
      </p>
    {/if}
    <Select options={VISIBILITY_OPTIONS} bind:value={editVisibility} label="Visibility" />
    {#if editError}
      <Alert tone="danger">{editError}</Alert>
    {/if}
    <div class="edit-actions">
      <Button onclick={() => void saveEdit()} disabled={editBusy}>
        {editBusy ? 'Saving…' : 'Save changes'}
      </Button>
      <Button variant="ghost" onclick={() => { editOpen = false; }}>Cancel</Button>
    </div>
  </div>
</Modal>

<style>
  .back-link {
    margin: 0 0 4px;
  }
  .contest-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .contest-head h1 {
    margin: 0 0 var(--space-2);
    overflow-wrap: anywhere;
  }
  .contest-badges {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .head-actions {
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .window-card {
    margin-top: var(--space-4);
  }
  .window-live {
    margin: 0;
  }
  .window-scheduled {
    margin: 0;
  }
  .window-ended {
    margin: 0;
  }
  .window-note {
    margin: var(--space-2) 0 0;
    font-size: 0.85rem;
  }
  /* The standings card (Phase 32) — token-driven, both themes from the
     design tokens; the table wrapper scrolls horizontally on narrow
     screens instead of overflowing the page (the leaderboards' pattern). */
  .standings-card {
    margin-top: var(--space-4);
  }
  .standings-head {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .standings-card h2 {
    margin: 0;
    font-size: var(--text-lg);
  }
  .standings-note {
    margin: var(--space-2) 0 0;
    font-size: 0.85rem;
    max-width: 70ch;
  }
  .standings-empty {
    margin: var(--space-3) 0 0;
  }
  .standings-scroll {
    margin-top: var(--space-3);
    overflow-x: auto;
  }
  .standings-user {
    font-weight: 600;
    text-decoration: none;
    margin-right: var(--space-2);
  }
  /* Custom-cell snippets render in THIS page's scope — the alignment
     class is local (the leaderboards' `.num-cell` pattern). */
  .num-cell {
    text-align: right;
    white-space: nowrap;
  }
  .standings-meta {
    margin: var(--space-2) 0 0;
    font-size: var(--text-xs);
  }
  .your-rank {
    margin-top: var(--space-3);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--color-accent);
    border-radius: var(--radius-md);
    background: var(--color-accent-soft);
    display: flex;
    gap: var(--space-2);
    align-items: baseline;
    flex-wrap: wrap;
  }
  .your-rank-note {
    margin-top: var(--space-3);
    font-size: 0.85rem;
  }
  :global(tr.row-you) td {
    background: var(--color-accent-soft);
  }
  .contest-desc {
    margin-top: var(--space-4);
    overflow-wrap: anywhere;
  }
  .contest-meta {
    margin: var(--space-2) 0 0;
    font-size: 0.85rem;
  }
  .manage-card {
    margin-top: var(--space-4);
  }
  .manage-card h2 {
    margin: 0 0 var(--space-2);
    font-size: var(--text-lg);
  }
  .manage-note {
    margin: 0 0 var(--space-3);
    font-size: 0.85rem;
  }
  .manage-actions {
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .add-form {
    margin-top: var(--space-3);
    display: flex;
    align-items: flex-end;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .add-form > :global(.pp-field) {
    flex: 1 1 220px;
  }
  h2 {
    margin: var(--space-5) 0 var(--space-3);
  }
  .problem-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .problem-row {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-3) var(--space-4);
  }
  .problem-pos {
    font-size: 0.85rem;
    min-width: 1.4em;
    text-align: right;
    flex-shrink: 0;
  }
  .problem-info {
    display: grid;
    gap: 2px;
    min-width: 0;
    flex: 1;
  }
  .problem-title {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .problem-meta {
    font-size: 0.82rem;
  }
  .problem-actions {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    flex-shrink: 0;
    flex-wrap: wrap;
    justify-content: flex-end;
  }
  .edit-form {
    display: grid;
    gap: var(--space-3);
  }
  .window-row {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-3);
  }
  .edit-note {
    margin: 0;
    font-size: 0.82rem;
  }
  .edit-actions {
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  /* 375px: the action cluster wraps below the title rather than squashing
     it (flex-wrap on the row + min-width:0 on the info column). */
  @media (max-width: 480px) {
    .problem-row {
      flex-wrap: wrap;
    }
    .problem-actions {
      width: 100%;
      justify-content: flex-start;
    }
    .window-row {
      grid-template-columns: 1fr;
    }
  }
</style>
