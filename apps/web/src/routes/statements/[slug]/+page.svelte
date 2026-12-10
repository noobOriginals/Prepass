<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { api, ApiError, getToken } from '#lib/api';
  import { me } from '#lib/auth';
  import Markdown from '#lib/components/Markdown.svelte';
  import FileBlock from '#lib/components/FileBlock.svelte';
  import FavouriteToggle from '#lib/components/FavouriteToggle.svelte';
  import AddToCollectionModal from '#lib/components/AddToCollectionModal.svelte';
  import DiscussionThread from '#lib/components/DiscussionThread.svelte';
  import StatementLeaderboard from '#lib/components/StatementLeaderboard.svelte';
  import { Alert, Badge, Button, Card } from '#lib/components/ui';
  import type { AuthUser, FavouriteToggleResponse, Page, PracticeSessionDetail, ReferenceSolutionResponse, StatementContestRef, StatementDetail, SubmissionSummary } from '#lib/types';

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

  // Phase 30: the caller's ACTIVE practice session — when it includes this
  // statement, the page offers "solve in this session" (the submit flow
  // then tags the submission; the server validates the tag regardless).
  let practiceSession = $state<PracticeSessionDetail | null>(null);

  // Phase 31: the LIVE contests (published + inside their window) that
  // include this statement — the API's statement-scoped surface
  // (GET /api/statements/{slug}/contests; visibility-filtered). When one
  // exists, the page offers "submit to this contest" (the submit page then
  // tags the submission; the server validates the tag regardless). Lean
  // display: the FIRST live contest gets the offer; "+N more" links to the
  // listing (usually there is exactly one).
  let liveContests = $state<StatementContestRef[]>([]);

  // Phase 26: the favourite state — seeded from the detail DTO (the
  // documented fold-in: `is_favourited` rides the statement detail for
  // authenticated callers, so the heart needs no second request). The
  // toggle is SERVER-AUTHORITATIVE (documented): the button awaits the
  // toggle response and renders the state it returned (no optimistic flip —
  // a failed toggle reverts for free); `favPending` disables the button
  // while in flight.
  let isFavourited = $state(false);
  let favPending = $state(false);
  let favError = $state<string | null>(null);

  // Phase 26: the "Add to collection" modal (authenticated users only —
  // collection items are owner-only).
  let collectionModalOpen = $state(false);

  onMount(async () => {
    loading = true;
    try {
      stmt = await api<StatementDetail>(`/statements/${slug}`);
      isFavourited = stmt.is_favourited;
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
        const [subs, session, contests] = await Promise.all([
          api<Page<SubmissionSummary>>(`/submissions?statement_slug=${slug}&per_page=1`),
          api<PracticeSessionDetail | null>('/practice/sessions/current'),
          // Phase 31: the live contests that include this statement (the
          // statement-scoped participation surface — public endpoint, but
          // the offer only matters for authenticated users; a failure never
          // blocks the page).
          api<StatementContestRef[]>(`/statements/${encodeURIComponent(slug)}/contests`).catch(
            () => [] as StatementContestRef[]
          )
        ]);
        mySubmissionCount = subs.total;
        practiceSession = session;
        liveContests = contests;
      } catch {
        currentUser = null;
        mySubmissionCount = null;
        practiceSession = null;
        liveContests = [];
      }
    }
    loading = false;
  });

  /** Toggle the favourite — server-authoritative: the response IS the new
   * state (a failed toggle keeps the old state + surfaces the error). */
  async function toggleFavourite() {
    if (!stmt || favPending) return;
    favPending = true;
    favError = null;
    try {
      const res = await api<FavouriteToggleResponse>(`/statements/${stmt.slug}/favourite`, {
        method: 'POST'
      });
      isFavourited = res.is_favourited;
    } catch (e) {
      favError = e instanceof Error ? e.message : 'Failed to update your favourites';
    } finally {
      favPending = false;
    }
  }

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
  // Phase 18: a closed statement is served to its owner only (the API 404s
  // everyone else) — the owner sees the closed indication here.
  const isClosed = $derived(!!stmt?.closed_at);
  // Phase 27: the discussion's delete affordance — moderators/admins may
  // soft-delete any comment (the API enforces the rule); everyone else only
  // their own. `canPost` = signed in AND the statement is open (a closed
  // statement's discussion is read-only — the API 409s new posts).
  const canModerateDiscussion = $derived(
    !!currentUser && (currentUser.role === 'moderator' || currentUser.role === 'admin')
  );
  const canPostDiscussion = $derived(!!currentUser && !isClosed);
  // Phase 30: the "solve in this session" affordance — the caller has an
  // ACTIVE session that INCLUDES this statement (the session's FIXED
  // problem set). The submit page picks the session up from the current
  // session itself (the tag is server-validated regardless).
  const inPracticeSession = $derived(
    !!practiceSession &&
      practiceSession.items.some((item) => item.statement.slug === stmt?.slug)
  );

  // Phase 31: the live-contest offer — the FIRST live contest that includes
  // this statement (the API already filtered to live + included +
  // visibility; the lean display shows one offer + a "+N more" note).
  const liveContest = $derived(liveContests.length > 0 ? liveContests[0] : null);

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
  <p class="muted" role="status">Loading…</p>
{:else if error}
  <Alert tone="danger">{error}</Alert>
{:else if notFound || !stmt}
  <Card>
    <h1>Not found</h1>
    <p class="muted">This statement doesn't exist or isn't published — or you haven't got that far yet. <a href="/statements">Browse all statements</a>.</p>
  </Card>
{:else}
  <p class="back-link"><a href="/statements" class="muted">← Browse</a></p>

  <div class="stmt-head">
    <h1>{stmt.title}</h1>
    <Badge tone={stmt.category === 'curated' ? 'success' : 'warning'}>
      {stmt.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}
    </Badge>
    {#if isClosed}
      <Badge tone="warning">Closed</Badge>
    {:else}
      <Badge tone="success">Published</Badge>
    {/if}
  </div>

  <p class="muted stmt-meta">
    {stmt.language.toUpperCase()} · {stmt.io_mode} I/O · by <a href={`/u/${stmt.author_handle}`}>{stmt.author_handle}</a> · published {formatDate(stmt.created_at)}
  </p>

  <!-- Phase 28 statement badges (the documented split — the cards carry
       the truncated set): the FULL tag set (each linking to its
       /tags/{slug} page) + the difficulty badge. Kit Badge, token-driven,
       both themes; the row wraps on mobile. -->
  {#if stmt.tags.length > 0 || stmt.difficulty !== null}
    <div class="stmt-badges">
      {#if stmt.difficulty !== null}
        <Badge tone="info">Difficulty {stmt.difficulty}/5</Badge>
      {/if}
      {#each stmt.tags as tagRef (tagRef.slug)}
        <a class="tag-link" href={`/tags/${tagRef.slug}`}>
          <Badge tone="accent">{tagRef.name}</Badge>
        </a>
      {/each}
    </div>
  {/if}

  {#if isClosed}
    <Alert tone="warning" title="This statement is closed">
      A moderator took it down: it no longer appears in browse and does not accept new
      submissions{stmt.closed_reason ? ` — reason: ${stmt.closed_reason}` : ''}. Your
      existing results stay available.
      {#if isAuthor}
        {' '}<a href={`/author/statements/${stmt.slug}/edit`}>Edit it here</a>.
      {/if}
    </Alert>
  {/if}

  {#if stmt.category === 'user_uploaded'}
    <Alert tone="warning">
      <strong>Not curator-verified.</strong> This statement was created by <strong><a href={`/u/${stmt.author_handle}`}>{stmt.author_handle}</a></strong> and has not been reviewed by a curator. Prepass and curators assume no liability for its content, scoring, or outcomes.
    </Alert>
  {/if}

  <div class="stmt-card">
  <Card>
    <h2>Statement</h2>
    <Markdown source={stmt.statement_md} />
  </Card>
  </div>

  <div class="stmt-card">
  <Card>
    <h2>Example subtask</h2>
    <p class="muted example-note">
      Your code should handle this example — it's the only visible requirement. Hidden subtasks are graded separately and are never shown.
    </p>

    <!-- Phase 21: file-based examples render their files (path + content);
         the example is PUBLIC by design, so its files are public too. -->
    <div class="example-input-label">Input</div>
    {#if stmt.example.input_files && stmt.example.input_files.length > 0}
      <FileBlock files={stmt.example.input_files} />
    {:else}
      <div class="pre">{stmt.example.input_text ?? '(no input)'}</div>
    {/if}

    <div class="example-input-label">Expected output</div>
    {#if stmt.example.expected_files && stmt.example.expected_files.length > 0}
      <FileBlock files={stmt.example.expected_files} />
    {:else}
      <div class="pre">{stmt.example.expected_output ?? '(no expected output)'}</div>
    {/if}

    <div class="grid-2 example-reqs">
      <div>
        <div class="example-input-label">Requirements</div>
        <ul class="req-list">
          <li>Time target: {stmt.example.time_target_ms} ms</li>
          <li>Time limit: {stmt.example.time_limit_ms} ms</li>
          <li>Memory limit: {stmt.example.memory_limit_mb} MB</li>
          <li>Comparison: {comparisonLabel(stmt.example.comparison)}{stmt.example.tolerance !== null ? ` (±${stmt.example.tolerance})` : ''}</li>
        </ul>
      </div>
      <div>
        <div class="example-input-label">Requirements (acceptance)</div>
        <ul class="req-list muted">
          <li>All hidden subtasks must pass for a 100% score</li>
          <li>The example is a preview — it is excluded from the aggregate score</li>
        </ul>
      </div>
    </div>
  </Card>
  </div>

  {#if isAuthor}
    <Alert tone="success">
      <strong>You are the author.</strong>
      <a href={`/author/statements/${stmt.slug}/edit`}>Edit this statement</a>
    </Alert>
  {/if}

  {#if isClosed}
    {#if mySubmissionCount !== null}
      <div class="stmt-actions">
        <a class="muted" href="/submissions?statement_slug={stmt.slug}">Your submissions: {mySubmissionCount}</a>
      </div>
    {/if}
  {:else if currentUser}
    {#if inPracticeSession}
      <!-- Phase 30: the session context — the button below leads into the
           tagging submit flow; the session itself lives on /practice. -->
      <Alert tone="info">
        This problem is part of your active <a href="/practice">practice session</a> —
        submissions you make now count toward its summary.
      </Alert>
    {/if}
    {#if liveContest}
      <!-- Phase 31: the contest context — a LIVE contest (published +
           inside its window) includes this statement; the button below
           leads into the tagging submit flow (the contest page lives at
           /contests/{liveContest.slug}). -->
      <Alert tone="info">
        <strong><a href={`/contests/${liveContest.slug}`}>{liveContest.title}</a></strong>
        is live and includes this problem — submissions you make now count
        toward the contest.
        {#if liveContests.length > 1}
          (+{liveContests.length - 1} more live contest{liveContests.length - 1 === 1 ? '' : 's'} —
          <a href="/contests">see all</a>)
        {/if}
      </Alert>
    {/if}
    <div class="stmt-actions">
      <!-- Phase 30: when the caller's active session includes this
           statement, the session flow leads (the submit page then offers
           the tagging checkbox — the submission counts toward the
           session's summary). -->
      {#if inPracticeSession}
        <Button href={`/statements/${stmt.slug}/submit`}>Solve in this session</Button>
      {:else}
        <Button href={`/statements/${stmt.slug}/submit`}>Submit code</Button>
      {/if}
      <!-- Phase 31: the contest flow — a live contest includes this
           statement; the submit page offers the contest tagging checkbox
           (pre-selected via ?contest=). Both tags may ride one submission
           (the documented decision — the columns are independent). -->
      {#if liveContest}
        <Button
          variant="secondary"
          href={`/statements/${stmt.slug}/submit?contest=${encodeURIComponent(liveContest.slug)}`}
        >
          Submit to {liveContest.title}
        </Button>
      {/if}
      <!-- Phase 26: the heart (server-authoritative toggle; the state rides
           the detail DTO) + "Add to collection" (owner-only items — the
           modal lists the caller's collections). Both authenticated-only:
           the anonymous view keeps the sign-in CTA below. -->
      <FavouriteToggle favourited={isFavourited} pending={favPending} onclick={toggleFavourite} />
      <Button variant="secondary" onclick={() => { collectionModalOpen = true; }}>
        Add to collection
      </Button>
      {#if mySubmissionCount !== null}
        <a class="muted" href="/submissions?statement_slug={stmt.slug}">Your submissions: {mySubmissionCount}</a>
      {/if}
    </div>
    {#if favError}
      <Alert tone="danger">{favError}</Alert>
    {/if}
    <AddToCollectionModal
      bind:open={collectionModalOpen}
      statementId={stmt.id}
      slug={stmt.slug}
      title={stmt.title}
    />
  {:else}
    <div class="stmt-actions">
      <Button href="/login?mode=login">Sign in to submit code</Button>
    </div>
  {/if}

  <!-- Phase 29: the per-statement leaderboard — the same visibility gate
       as the discussion below (published → everyone incl. anonymous;
       closed → the owner, whose page this is — the API enforces the same
       rule and 404s everyone else). The component carries its own
       empty/error states + the opt-out note (self view). -->
  {#if stmt.status === 'published'}
  <div class="stmt-card">
  <Card>
    <h2>Leaderboard</h2>
    <StatementLeaderboard slug={stmt.slug} />
  </Card>
  </div>
  {/if}

  {#if !isClosed}
  <div class="stmt-card">
  <Card>
    <h2>Reference solution</h2>
    {#if !showReference}
      <p class="muted reference-note">
        The reference solution is never shown by default. If you want to see it, confirm the spoiler warning.
      </p>
      {#if referenceError}
        <Alert tone="danger">{referenceError}</Alert>
      {/if}
      <Button variant="secondary" size="sm" disabled={referenceLoading} onclick={confirmAndLoadReference}>
        {referenceLoading ? 'Loading…' : 'Show reference solution'}
      </Button>
    {:else}
      <div class="spoiler-note">
        <strong>Spoiler warning.</strong> This is the reference solution — it reveals the expected approach.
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
  {/if}

  <!-- Phase 27: the per-statement discussion. It renders wherever the
       statement is visible (published+open → everyone; closed → the owner,
       whose page this is) — the API enforces the same rule on the thread
       endpoint. Anonymous callers read + get the sign-in prompt; a closed
       statement's discussion is read-only. Gated on `status === 'published'`
       so a non-published statement NEVER renders a post box that would 404 on
       submit (draft discussions 404 for everyone incl. the owner — the API's
       visibility gate; closed statements keep status='published' and render
       read-only for the owner via `canPostDiscussion`). The component also
       degrades gracefully if the thread 404s under a stale page state. -->
  {#if stmt.status === 'published'}
  <div class="stmt-card">
  <Card>
    <DiscussionThread
      slug={stmt.slug}
      viewerId={currentUser?.id ?? null}
      canModerate={canModerateDiscussion}
      canPost={canPostDiscussion}
    />
  </Card>
  </div>
  {/if}
{/if}

<style>
  .back-link {
    margin: 0 0 4px;
  }
  .stmt-head {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .stmt-head h1 {
    margin: 0;
  }
  .stmt-meta {
    margin: var(--space-2) 0 var(--space-4);
  }
  /* Phase 28 badges row — wraps on mobile; the tag links carry the accent
     badges (the difficulty badge leads when set). */
  .stmt-badges {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    margin: calc(-1 * var(--space-2)) 0 var(--space-4);
  }
  .tag-link {
    text-decoration: none;
  }
  .stmt-card {
    margin-top: var(--space-3);
  }
  .example-note {
    margin: 0 0 var(--space-3);
    font-size: 0.85rem;
  }
  .example-reqs {
    margin-top: var(--space-4);
  }
  .req-list {
    padding-left: 18px;
    margin: 0;
    font-size: 0.9rem;
  }
  .stmt-actions {
    margin-top: var(--space-3);
    display: flex;
    align-items: center;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .reference-note {
    margin: 0 0 var(--space-3);
  }
  .hide-actions {
    margin-top: var(--space-3);
  }
</style>