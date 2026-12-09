<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { api, ApiError, getToken, isSessionRedirectStarted } from '#lib/api';
  import { me } from '#lib/auth';
  import Markdown from '#lib/components/Markdown.svelte';
  import FileBlock from '#lib/components/FileBlock.svelte';
  import RevisionDiffView from '#lib/components/RevisionDiffView.svelte';
  import CommentThread from '#lib/components/CommentThread.svelte';
  import QualityPanel from '#lib/components/QualityPanel.svelte';
  import EditorialChecklist from '#lib/components/EditorialChecklist.svelte';
  import TagInput, { type TagDraft } from '#lib/components/TagInput.svelte';
  import { Alert, Badge, Button, Card, Textarea } from '#lib/components/ui';
  import { CHECKLIST_ITEMS } from '#lib/types';
  import type {
    AuthUser,
    AuthorStatement,
    CurationDecisionRequest,
    CurationRequest,
    CurationRequestDetail,
    CurationDecision,
    EditorialChecklist as EditorialChecklistValue,
    RevisionDetail,
    Tag
  } from '#lib/types';

  // Phase 28: the per-statement tag cap — mirrors the API's
  // MAX_TAGS_PER_STATEMENT (handlers/tags.rs; the server 400s above it).
  const MAX_TAGS_PER_STATEMENT = 10;

  let id = $derived(page.params.id as string);

  let detail = $state<CurationRequestDetail | null>(null);
  let loading = $state(true);
  let notFound = $state(false);
  let unauthorized = $state(false);
  let error = $state<string | null>(null);

  // The signed-in user (Phase 24): the comment thread needs the viewer id,
  // and the checklist/quality panels are reviewer-gated (the review page is
  // also reachable by the statement's OWNER — the API serves them the same
  // payload — so the role decides what renders here).
  let user = $state<AuthUser | null>(null);
  const isReviewer = $derived(user?.role === 'curator' || user?.role === 'admin');

  // Decision form.
  let note = $state('');
  let formError = $state<string | null>(null);
  let busy = $state(false);

  // Phase 24: the editorial checklist — the component live-saves it and
  // reports every change here; the decision carries the current value as
  // the authoritative snapshot (the spec's "saved with the decision AND
  // live-savable").
  let checklist = $state<EditorialChecklistValue | null>(null);

  // Phase 28: the curator's tag override (the spec's "curators may adjust
  // tags on approval"). Initialized from the author's tags (an untouched
  // set is a no-op replacement); the APPROVE decision carries the current
  // set as the authoritative override (the Phase 24 checklist pattern —
  // the decision never loses the curator's work). Reviewer-only: the
  // control renders for curators/admins on pending requests; the API
  // enforces the same gate (the owner sees the payload read-only).
  let curatorTags = $state<TagDraft[]>([]);
  let tagVocabulary = $state<Tag[]>([]);
  const failedChecklistCount = $derived.by(() => {
    const c = checklist;
    return c ? CHECKLIST_ITEMS.filter((item) => c[item.key].passed === false).length : 0;
  });

  // Reference solutions — explicit, spoiler-guarded (same stance as the public pages).
  let showReference = $state(false);

  // Phase 19 "changed since last review": the statement moved on since this
  // request's pinned revision (post-decision edits — pending edits are locked
  // by the Phase 17 pending lock). The reviewer can open the diff of exactly
  // what moved between the reviewed version and the current one.
  let sinceDiff = $state<RevisionDetail | null>(null);
  let sinceDiffLoading = $state(false);
  let sinceDiffError = $state<string | null>(null);
  let showSinceDiff = $state(false);

  const stmt = $derived(detail?.statement ?? null);
  const request = $derived(detail?.request ?? null);
  const hasNewerRevisions = $derived(request?.has_newer_revisions === true);

  async function load() {
    try {
      const loaded = await api<CurationRequestDetail>(`/curation/requests/${id}`);
      // Sync the checklist state BEFORE the detail lands — the
      // EditorialChecklist initializes from it at mount.
      checklist = loaded.request.checklist;
      // Phase 28: seed the curator's tag override from the author's tags
      // (the same live-sync-before-land pattern as the checklist).
      curatorTags = (loaded.statement.tags ?? []).map((t) => ({
        name: t.name,
        slug: t.slug
      }));
      detail = loaded;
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
      user = await me();
      // Phase 28: the tag override's suggestion vocabulary — reviewers
      // only (the control is reviewer-gated; the owner never edits tags
      // here). Silent failure: the control still accepts free text.
      if (user?.role === 'curator' || user?.role === 'admin') {
        void api<Tag[]>('/tags')
          .then((list) => (tagVocabulary = list))
          .catch(() => {});
      }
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
    if (kind === 'reject') {
      // Phase 24: the free-text note is OPTIONAL — the structured feedback
      // is the checklist's failed items. Mirror the server gate here for
      // instant feedback (the API 400s the same case).
      if (failedChecklistCount === 0) {
        formError =
          'Mark at least one checklist item as failed — rejections must be actionable.';
        return;
      }
    }
    busy = true;
    error = null;
    const currentChecklist = checklist;
    // Phase 28: the decision payload is typed (the repo's typed-contract
    // convention). The APPROVE carries the curator's tag set as the
    // authoritative override (initialized from the author's tags — an
    // untouched set is a no-op replacement; the API's Some-replaces /
    // None-keeps rule). The REJECT omits it (a rejection is feedback,
    // never a public act — the API ignores the field there anyway).
    const body: CurationDecisionRequest = {
      note: trimmed || null,
      checklist:
        currentChecklist &&
        CHECKLIST_ITEMS.some((item) => currentChecklist[item.key].passed !== null)
          ? currentChecklist
          : null
    };
    if (kind === 'approve') {
      body.tags = curatorTags.map((t) => t.name);
    }
    try {
      detail = await api<CurationRequestDetail>(`/curation/requests/${id}/${kind}`, {
        method: 'POST',
        body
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

  // Phase 19: fetch the cumulative diff between the pinned (reviewed)
  // revision and the statement's current revision — `?from=` makes the
  // comparison base explicit, so multi-edit drift shows as ONE diff.
  async function loadSinceDiff() {
    if (!request || !stmt || sinceDiffLoading) return;
    sinceDiffError = null;
    sinceDiffLoading = true;
    try {
      sinceDiff = await api<RevisionDetail>(
        `/author/statements/${stmt.slug}/revisions/${request.current_revision_no}?from=${request.revision_no}`
      );
    } catch (e) {
      sinceDiffError = e instanceof Error ? e.message : 'Failed to load the revision diff';
    } finally {
      sinceDiffLoading = false;
    }
    showSinceDiff = true;
  }

  function toggleSinceDiff() {
    if (showSinceDiff) {
      showSinceDiff = false;
      return;
    }
    void loadSinceDiff();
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

  // Phase 18: the author can unpublish (or a moderator can close) a
  // statement while its request is pending — unpublish deliberately leaves
  // curation untouched. Approval then 409s until the statement is
  // published + open again; rejection stays open (it is feedback, not a
  // public act). The banners below mirror those API rules.
  const stmtClosed = $derived(!!stmt?.closed_at);
  const stmtUnpublished = $derived(!!stmt && stmt.status !== 'published');
  const approveBlocked = $derived(stmtClosed || stmtUnpublished);
</script>

<svelte:head><title>{stmt?.title ?? 'Curation request'} — Prepass</title></svelte:head>

{#if loading}
  <p class="muted" role="status">Loading…</p>
{:else if unauthorized}
  <Card>
    <h1>Not authorized</h1>
    <p class="muted">You can only review curation requests as a curator, admin, or the statement's owner.</p>
    <p><a href="/curation">Back to the review inbox</a></p>
  </Card>
{:else if notFound || !detail || !stmt}
  <Card>
    <h1>Not found</h1>
    <p class="muted">This curation request does not exist.</p>
    <p><a href="/curation">Back to the review inbox</a></p>
  </Card>
{:else}
  <p class="back-link"><a href="/curation" class="muted">← Curation review</a></p>

  <div class="req-head">
    <h1>{stmt.title}</h1>
    <Badge tone={stmt.category === 'curated' ? 'success' : 'warning'}>
      {stmt.category === 'curated' ? 'Curator-verified' : 'Not curator-verified'}
    </Badge>
    <Badge tone={stmt.curation_status === 'approved' ? 'success' : stmt.curation_status === 'pending' ? 'info' : stmt.curation_status === 'rejected' ? 'danger' : 'neutral'}>
      {stmt.curation_status}
    </Badge>
  </div>

  <p class="muted req-meta">
    by <a href={`/u/${stmt.author_handle}`}>{stmt.author_handle}</a> · {stmt.language.toUpperCase()} · {stmt.io_mode} I/O · submitted {formatDate(detail.request.created_at)}
  </p>

  {#if stmtClosed}
    <Alert tone="warning" title="This statement is closed">
      A moderator took it down while this request was pending — it cannot be approved in
      this state{stmt?.closed_reason ? ` (reason: ${stmt.closed_reason})` : ''}. A
      reopening would bring the approve path back; rejecting with feedback still works.
    </Alert>
  {:else if stmtUnpublished}
    <Alert tone="warning" title="Statement unpublished since review">
      The author unpublished this statement while the request was pending — republish
      required to approve. Rejecting with feedback still works.
    </Alert>
  {/if}

  {#if hasNewerRevisions && request}
    <Alert tone="warning" title="Changed since this review">
      The statement has newer revisions than the version pinned to this request —
      reviewed revision {request.revision_no}, current revision {request.current_revision_no}.
      (The statement is locked while this request is pending; this indicator covers
      edits made after a decision.)
      <div class="since-diff-actions">
        <Button
          variant="secondary"
          size="sm"
          disabled={sinceDiffLoading}
          onclick={toggleSinceDiff}
        >
          {sinceDiffLoading ? 'Loading…' : showSinceDiff ? 'Hide changes' : 'View what changed'}
        </Button>
      </div>
      {#if showSinceDiff}
        <div class="since-diff-body">
          {#if sinceDiffError}
            <Alert tone="danger">{sinceDiffError}</Alert>
          {:else if sinceDiff}
            <RevisionDiffView summary={sinceDiff.change_summary} />
          {/if}
        </div>
      {/if}
    </Alert>
  {/if}

  {#if stmt.category === 'user_uploaded'}
    <Alert tone="warning">
      <strong>User-created content.</strong> Prepass and curators assume no liability for its content,
      scoring or outcomes (docs/PLAN.md §6).
    </Alert>
  {/if}

  {#if error}
    <Alert tone="danger">{error}</Alert>
  {/if}

  <div class="stack-item">
    <Card>
      <h2>Auto-check</h2>
      {#if detail.request.reference_solution_passed === null}
        <p class="muted autcheck-note">
          <strong>Running…</strong> The reference solution is being executed against all subtasks.
        </p>
      {:else if detail.request.reference_solution_passed === true}
        <Alert tone="success">
          <strong>Passed.</strong> Every reference solution has passed every subtask (including the example)
          in the sandbox.
        </Alert>
      {:else}
        <Alert tone="danger">
          <strong>Failed.</strong>
          {#if detail.request.note}
            <div class="autcheck-detail">{detail.request.note}</div>
          {:else}
            <div class="autcheck-detail-small">The reference solution(s) failed at least one subtask.</div>
          {/if}
        </Alert>
      {/if}
    </Card>
  </div>

  {#if isReviewer}
    <!-- Phase 24 quality panel: validation + lint + revision diff alongside
         the auto-check. Reviewer-gated (the author's panel does NOT get it —
         documented); the endpoints' authz was extended to the reviewer scope. -->
    <div class="stack-item">
      <QualityPanel slug={stmt.slug} request={detail.request} />
    </div>
  {/if}

  <div class="stack-item">
    <Card>
      <h2>Statement text</h2>
      <Markdown source={stmt.statement_md} />
    </Card>
  </div>

  {#if example}
    <div class="stack-item">
      <Card>
        <h2>Example subtask <span class="muted example-visible">(visible to everyone)</span></h2>
        <div class="example-input-label">Input</div>
        {#if example.input_files && example.input_files.length > 0}
          <FileBlock files={example.input_files} />
        {:else}
          <div class="pre">{example.input_text ?? '(no input)'}</div>
        {/if}
        <div class="example-input-label">Expected output</div>
        {#if example.expected_files && example.expected_files.length > 0}
          <FileBlock files={example.expected_files} />
        {:else}
          <div class="pre">{example.expected_output ?? '(no expected output)'}</div>
        {/if}
        <ul class="example-reqs">
          <li>Time target: {example.time_target_ms} ms · limit: {example.time_limit_ms} ms</li>
          <li>Memory limit: {example.memory_limit_mb} MB</li>
          <li>Comparison: {comparisonLabel(example.comparison)}{example.tolerance !== null ? ` (±${example.tolerance})` : ''}</li>
        </ul>
      </Card>
    </div>
  {/if}

  <div class="stack-item">
    <Card>
      <h2>Hidden subtasks</h2>
      <p class="muted hidden-note">
        Hidden from users in browse/results — shown here because you are reviewing them.
      </p>
      {#each hidden as sub (sub.position)}
        <div class="hidden-sub">
          <div class="hidden-head">
            <strong>Subtask #{sub.position}</strong>
            <span class="muted hidden-spec">
              {comparisonLabel(sub.comparison)}{sub.tolerance !== null ? ` (±${sub.tolerance})` : ''} · {sub.time_target_ms}ms → {sub.time_limit_ms}ms · {sub.memory_limit_mb} MB
            </span>
          </div>
          <!-- Phase 21: hidden subtasks' files render in full for the
               reviewer (the review payload is curator/owner-gated — the
               hidden-data rule allows exactly this exposure class). -->
          <div class="example-input-label">Input</div>
          {#if sub.input_files && sub.input_files.length > 0}
            <FileBlock files={sub.input_files} size="sm" />
          {:else}
            <div class="pre small">{sub.input_text ?? '(none)'}</div>
          {/if}
          <div class="example-input-label">Expected output</div>
          {#if sub.expected_files && sub.expected_files.length > 0}
            <FileBlock files={sub.expected_files} size="sm" />
          {:else}
            <div class="pre small">{sub.expected_output ?? '(none)'}</div>
          {/if}
          {#if sub.evaluator_source}
            <div class="example-input-label">Custom evaluator (source)</div>
            <div class="pre small">{sub.evaluator_source}</div>
          {/if}
        </div>
      {/each}
    </Card>
  </div>

  <div class="stack-item">
    <Card>
      <h2>Reference solutions</h2>
      {#if !showReference}
        <p class="muted reference-note">
          Reference solutions reveal the expected approach. Visible to the reviewer only, behind an explicit prompt.
        </p>
        <Button variant="secondary" size="sm" onclick={confirmRevealReference}>
          Show reference solutions
        </Button>
      {:else}
        {#if stmt.reference_solutions.length > 0}
          {#each stmt.reference_solutions as sol (sol.source)}
            <div class="example-input-label">{sol.language.toUpperCase()} reference solution</div>
            <div class="pre small">{sol.source}</div>
          {/each}
        {:else}
          <p class="muted">No reference solutions provided.</p>
        {/if}
        <div class="hide-actions">
          <Button variant="ghost" size="sm" onclick={() => (showReference = false)}>
            Hide
          </Button>
        </div>
      {/if}
    </Card>
  </div>

  {#if isReviewer}
    {#snippet readOnlyChecklist(req: CurationRequest)}
      {#if req.checklist}
        <ul class="checklist-readonly">
          {#each CHECKLIST_ITEMS as item (item.key)}
            <li class="checklist-readonly-item">
              <strong>{item.label}</strong>
              {#if req.checklist[item.key].passed === true}
                <Badge tone="success">passed</Badge>
              {:else if req.checklist[item.key].passed === false}
                <Badge tone="danger">failed</Badge>
              {:else}
                <Badge tone="neutral">not reviewed</Badge>
              {/if}
              {#if req.checklist[item.key].note}
                <div class="muted checklist-note-text">
                  {req.checklist[item.key].note}
                </div>
              {/if}
            </li>
          {/each}
        </ul>
      {:else}
        <p class="muted">No checklist recorded.</p>
      {/if}
    {/snippet}

    <div class="stack-item">
      <Card>
        {#if request?.decision === 'pending'}
          <!-- Phase 24: the live-savable editorial checklist. Rejecting
               requires at least one FAILED item — the failed items (+ notes)
               are the structured author feedback. -->
          <EditorialChecklist
            requestId={id}
            initial={checklist}
            onchange={(value) => (checklist = value)}
          />
        {:else}
          <h2>Editorial checklist</h2>
          <p class="muted checklist-intro">
            The checklist recorded with this decision{detail.request.reviewer_handle
              ? ` by ${detail.request.reviewer_handle}`
              : ''}.
          </p>
          {@render readOnlyChecklist(detail.request)}
        {/if}
      </Card>
    </div>
  {/if}

  <div class="stack-item">
    <Card>
      <h2>Decision</h2>
      {#if request?.decision === 'pending'}
        <!-- Phase 28: the curator's tag override (the spec's "curators may
             adjust tags on approval"). Reviewer-only — the owner sees the
             payload read-only (the API enforces the same gate). The
             control is seeded from the author's tags; the adjusted set
             replaces them on approve (the decision carries it as the
             authoritative snapshot — the Phase 24 checklist pattern). -->
        {#if isReviewer}
          <div class="tag-override">
            <TagInput
              bind:selected={curatorTags}
              available={tagVocabulary}
              max={MAX_TAGS_PER_STATEMENT}
              label="Tags (adjust before approving)"
              help="Your adjusted tag set replaces the author's on approval. Leave it untouched to keep the author's tags."
            />
          </div>
        {/if}
        <Textarea
          bind:value={note}
          label="Note to the author (optional)"
          rows={3}
          placeholder="Optional note to the author…"
        />
        {#if formError}
          <Alert tone="danger">{formError}</Alert>
        {/if}
        <p class="muted decision-help">
          Phase 24: a rejection requires at least one <strong>failed</strong>
          checklist item — the failed items (with their notes) are the
          structured feedback the author sees; this note is an optional
          addition. Approval does not require a checklist. Approval is blocked
          until the auto-check passes{approveBlocked
            ? ' — and until the statement is published and open again'
            : ''}.
        </p>
        <div class="decision-actions">
          <Button
            disabled={busy || detail.request.reference_solution_passed !== true || approveBlocked}
            onclick={() => decide('approve')}
          >
            Approve — promote to Curated
          </Button>
          <Button variant="danger" disabled={busy} onclick={() => decide('reject')}>
            Reject
          </Button>
        </div>
      {:else}
        <Alert tone={request?.decision === 'approved' ? 'success' : 'danger'}>
          <strong>{request?.decision === 'approved' ? 'Approved' : 'Rejected'}</strong>
          {#if detail.request.decided_at}· {formatDateTime(detail.request.decided_at)}{/if}
          {#if detail.request.reviewer_handle}· by {detail.request.reviewer_handle}{/if}
        </Alert>
        {#if detail.request.note}
          <Alert tone="warning">{detail.request.note}</Alert>
        {:else}
          <p class="muted">No note recorded.</p>
        {/if}
      {/if}
    </Card>
  </div>

  {#if user}
    <div class="stack-item">
      <Card>
        <!-- Phase 24: the two-way conversation (curator/admin ↔ the request's
             author). The thread lives on the request scope; the author sees
             the same thread in their CurationPanel. -->
        <CommentThread requestId={id} viewerId={user.id} canModerate={isReviewer} />
      </Card>
    </div>
  {/if}
{/if}

<style>
  .back-link {
    margin: 0 0 4px;
  }
  .req-head {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .req-head h1 {
    margin: 0;
  }
  .req-meta {
    margin: var(--space-2) 0 var(--space-4);
  }
  .stack-item {
    margin-top: var(--space-3);
  }
  /* Phase 28: the curator's tag override sits above the note in the
     Decision card — a little breathing room below it. */
  .tag-override {
    margin-bottom: var(--space-3);
  }
  .autcheck-note {
    margin: 0;
  }
  .autcheck-detail {
    margin-top: var(--space-2);
    white-space: pre-wrap;
    font-size: 0.85rem;
  }
  .autcheck-detail-small {
    margin-top: 4px;
  }
  .example-visible {
    font-weight: 400;
    font-size: 0.8rem;
  }
  .example-reqs {
    padding-left: 18px;
    margin: var(--space-3) 0 0;
    font-size: 0.9rem;
  }
  .hidden-note {
    margin: 0 0 var(--space-3);
    font-size: 0.85rem;
  }
  .hidden-sub {
    border: 1px solid var(--color-border);
    border-radius: var(--radius-lg);
    padding: var(--space-3);
    margin: 0 0 var(--space-3);
    background: var(--color-surface-sunken);
  }
  .hidden-sub:last-child {
    margin-bottom: 0;
  }
  .hidden-head {
    display: flex;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .hidden-spec {
    font-size: 0.8rem;
  }
  .reference-note {
    margin: 0 0 var(--space-3);
  }
  .hide-actions {
    margin-top: var(--space-3);
  }
  .decision-help {
    margin: var(--space-3) 0 var(--space-2);
    font-size: 0.8rem;
  }
  .checklist-intro {
    margin: var(--space-2) 0 0;
    font-size: 0.85rem;
  }
  .checklist-readonly {
    list-style: none;
    margin: var(--space-3) 0 0;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .checklist-readonly-item {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-lg);
    background: var(--color-surface-sunken);
    padding: var(--space-2) var(--space-3);
    font-size: var(--text-sm);
  }
  .checklist-note-text {
    flex-basis: 100%;
    font-size: var(--text-xs);
  }
  .decision-actions {
    display: flex;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .since-diff-actions {
    margin-top: var(--space-2);
  }
  .since-diff-body {
    margin-top: var(--space-3);
    background: var(--color-surface);
    border: 1px solid var(--color-warning-border);
    border-radius: var(--radius-lg);
    padding: var(--space-3);
    color: var(--color-text);
  }
</style>