<script lang="ts">
  // QualityPanel (Phase 24) — the review page's quality section, alongside
  // the auto-check: the latest VALIDATION (status + per-subtask reference
  // timings, reusing the Phase 20 DTOs + the ValidationPanel's rendering
  // patterns), the LINT findings (Phase 20 endpoint — errors/warnings), and
  // the cumulative REVISION DIFF (Phase 19 `?from={pinned}` via
  // RevisionDiffView — "what changed since the reviewed version", deepening
  // the existing "changed since last review" indicator).
  //
  // SCOPE (documented): curator/admin-visible ONLY — the review page is
  // already curator-gated; the author's panel does NOT get this panel (the
  // author has their own ValidationPanel + lint on the edit page; this is
  // reviewer tooling). The endpoints' authz was extended in Phase 24 to the
  // reviewer scope (curator/admin + the statement carries a curation request
  // — the Phase 19 revisions pattern); the POST validate stays owner-only.
  //
  // TRANSIENT ERROR WINDOW (the Phase 23 note): a validation row's `error`
  // status may be PROVISIONAL — a requeued/recovered job (recovery runs
  // before the reaper at every worker startup) can overwrite the reaper's
  // error with the real results. The panel renders the error with that
  // caveat instead of presenting it as final. (Generation rows carry the
  // same contract but are out of this panel's scope — validation + lint +
  // diff only.)
  //
  // Kit + tokens + both themes; the timing table reuses the kit Table with
  // the ValidationPanel's columns.
  import { onMount } from 'svelte';
  import { api, ApiError } from '#lib/api';
  import RevisionDiffView from '#lib/components/RevisionDiffView.svelte';
  import { Alert, Badge, Button, Card, Table, type TableColumn } from '#lib/components/ui';
  import type {
    CurationRequest,
    LintReport,
    RevisionDetail,
    StatementValidation
  } from '#lib/types';

  let {
    slug,
    request
  }: {
    slug: string;
    request: CurationRequest;
  } = $props();

  // ---- validation ---------------------------------------------------------
  let validation = $state<StatementValidation | null>(null);
  let validationLoading = $state(true);
  let validationError = $state<string | null>(null);

  interface TimingRow {
    key: string;
    position: number;
    isExample: boolean;
    solutionIndex: number;
    language: string;
    verdict: string;
    timeMs: number | null;
    targetMs: number | null;
    exceeds: boolean;
  }

  // Same flattening as the ValidationPanel (Phase 20) — one row per
  // (subtask × solution).
  function buildTimingRows(results: StatementValidation['per_subtask']): TimingRow[] {
    if (!results) return [];
    const rows: TimingRow[] = [];
    for (const st of results) {
      for (const r of st.results) {
        rows.push({
          key: `${st.position}-${r.solution_index}`,
          position: st.position,
          isExample: st.is_example,
          solutionIndex: r.solution_index,
          language: r.language,
          verdict: r.verdict,
          timeMs: r.time_ms,
          targetMs: st.time_target_ms,
          exceeds: r.exceeds_time_target
        });
      }
    }
    return rows;
  }

  const timingRows = $derived<TimingRow[]>(buildTimingRows(validation?.per_subtask ?? null));
  const overTargetCount = $derived(timingRows.filter((r) => r.exceeds).length);

  const TABLE_COLUMNS: TableColumn[] = [
    { key: 'subtask', label: 'Subtask' },
    { key: 'solution', label: 'Solution' },
    { key: 'verdict', label: 'Verdict' },
    { key: 'time', label: 'Time (ms)', align: 'right' },
    { key: 'target', label: 'Target (ms)', align: 'right' },
    { key: 'status', label: 'Status' }
  ];

  async function loadValidation() {
    try {
      validation = await api<StatementValidation>(`/author/statements/${slug}/validation`);
      validationError = null;
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        validation = null; // never validated — not an error
      } else {
        validationError =
          e instanceof Error ? e.message : 'Failed to load the validation status';
      }
    } finally {
      validationLoading = false;
    }
  }

  // ---- lint ----------------------------------------------------------------
  let lint = $state<LintReport | null>(null);
  let lintLoading = $state(true);
  let lintError = $state<string | null>(null);

  async function loadLint() {
    try {
      lint = await api<LintReport>(`/author/statements/${slug}/lint`);
      lintError = null;
    } catch (e) {
      lintError = e instanceof Error ? e.message : 'Failed to load the lint report';
    } finally {
      lintLoading = false;
    }
  }

  // ---- revision diff (pinned → current) -------------------------------------
  let diff = $state<RevisionDetail | null>(null);
  let diffLoading = $state(false);
  let diffError = $state<string | null>(null);
  let diffLoaded = $state(false);

  async function loadDiff() {
    if (!request.revision_no || diffLoading) return;
    diffLoading = true;
    diffError = null;
    try {
      // The Phase 19 `?from=` cumulative diff: the pinned (reviewed)
      // revision → the statement's CURRENT revision, across multi-edit drift.
      diff = await api<RevisionDetail>(
        `/author/statements/${slug}/revisions/${request.current_revision_no}?from=${request.revision_no}`
      );
      diffLoaded = true;
    } catch (e) {
      diffError = e instanceof Error ? e.message : 'Failed to load the revision diff';
    } finally {
      diffLoading = false;
    }
  }

  onMount(() => {
    void loadValidation();
    void loadLint();
  });

  function verdictLabel(verdict: string): string {
    return verdict.replaceAll('_', ' ');
  }
</script>

<Card class="quality-panel">
  <h2>Quality</h2>
  <p class="muted panel-note">
    The author's own quality tooling, surfaced for the review: the latest
    validation (reference solutions vs every subtask), the quality lint, and
    what changed since the reviewed revision.
  </p>

  <!-- ---- validation ---- -->
  <section class="quality-section" aria-label="Latest validation">
    <h3>Validation</h3>
    {#if validationError}
      <Alert tone="danger">{validationError}</Alert>
    {:else if validationLoading}
      <p class="muted section-note">Loading validation status…</p>
    {:else if validation === null}
      <p class="muted section-note">
        No validation has run for this statement yet — the auto-check above is
        the pipeline's curation run; the author can also validate on demand.
      </p>
    {:else}
      <p class="val-status">
        <Badge
          tone={validation.status === 'passed'
            ? 'success'
            : validation.status === 'running'
              ? 'info'
              : 'danger'}
        >
          {validation.status}
        </Badge>
        <span class="muted val-when">{new Date(validation.created_at).toLocaleString()}</span>
      </p>

      {#if validation.status === 'passed'}
        <Alert tone="success" title="Validation passed">
          Every reference solution passed every subtask.
          {#if overTargetCount > 0}
            <strong>
              {overTargetCount} reference run(s) exceeded a subtask's time target — a
              slower reference may score below 1.0 for solvers.
            </strong>
          {/if}
        </Alert>
      {:else if validation.status === 'failed'}
        <Alert tone="danger" title="Validation failed">
          At least one reference solution failed a subtask.
        </Alert>
      {:else if validation.status === 'error'}
        <Alert tone="danger" title="Validation could not complete">
          {validation.detail?.reason ?? 'The validation job failed or was lost.'}
          <!-- The Phase 23 transient-error window: recovery runs before the
               reaper at every worker startup, so a requeued job can still
               overwrite this error with the real results. -->
          <div class="provisional-note">
            This error may be <strong>provisional</strong>: if a job for this row is
            still in flight (recovery/requeue), the real results will overwrite it —
            reload to re-check before acting on it.
          </div>
        </Alert>
      {:else if validation.status === 'running'}
        <Alert tone="info" title="Validation running">
          The author's validation is in flight — reload to re-check.
        </Alert>
      {/if}

      {#if validation.detail && validation.detail.failures.length > 0}
        <div class="failures">
          <h4>Failures</h4>
          <ul>
            {#each validation.detail.failures as f, i (i)}
              <li>
                subtask {f.position} ({f.is_example ? 'example' : `hidden #${f.position}`}) —
                reference solution #{f.solution_index + 1} ({f.language}):
                <strong>{verdictLabel(f.verdict)}</strong>
                {#if f.reason}
                  <span class="muted"> — {f.reason}</span>
                {/if}
              </li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if timingRows.length > 0}
        <h4>Reference timings</h4>
        <Table columns={TABLE_COLUMNS} rows={timingRows} rowKey={(row) => row.key}>
          {#snippet cell(row)}
            <td>
              {row.position}
              <Badge tone={row.isExample ? 'success' : 'neutral'}>
                {row.isExample ? 'example' : 'hidden'}
              </Badge>
            </td>
            <td>#{row.solutionIndex + 1} ({row.language})</td>
            <td>{verdictLabel(row.verdict)}</td>
            <td class="pp-table__right">{row.timeMs ?? '—'}</td>
            <td class="pp-table__right">{row.targetMs ?? '—'}</td>
            <td>
              {#if row.exceeds}
                <Badge tone="warning">over target</Badge>
              {:else if row.verdict === 'correct'}
                <Badge tone="success">ok</Badge>
              {:else}
                <Badge tone="danger">failed</Badge>
              {/if}
            </td>
          {/snippet}
        </Table>
      {/if}
    {/if}
  </section>

  <!-- ---- lint ---- -->
  <section class="quality-section" aria-label="Quality lint">
    <h3>Quality lint</h3>
    {#if lintError}
      <Alert tone="danger">{lintError}</Alert>
    {:else if lintLoading}
      <p class="muted section-note">Loading lint report…</p>
    {:else if lint && lint.findings.length === 0}
      <p class="muted section-note">No lint findings.</p>
    {:else if lint}
      <ul class="lint-list">
        {#each lint.findings as f, i (i)}
          <li class="lint-item">
            <Badge tone={f.severity === 'error' ? 'danger' : 'warning'}>{f.severity}</Badge>
            <code>{f.code}</code>
            {#if f.subtask_position !== null}
              <span class="muted lint-pos">subtask {f.subtask_position}</span>
            {/if}
            <span class="lint-msg">{f.message}</span>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <!-- ---- revision diff ---- -->
  <section class="quality-section" aria-label="Revision diff">
    <h3>Changes since the reviewed version</h3>
    {#if request.revision_no === null}
      <p class="muted section-note">
        This request has no pinned revision (created before the Phase 19 revision
        history) — the cumulative diff is not available for it.
      </p>
    {:else if !request.has_newer_revisions}
      <p class="muted section-note">
        No changes since the reviewed version (revision {request.revision_no}). The
        statement is locked while the request is pending; this covers post-decision
        edits.
      </p>
    {:else}
      <p class="muted section-note">
        The statement moved on since this request pinned revision
        {request.revision_no} — it is now at revision {request.current_revision_no}.
      </p>
      <div class="diff-actions">
        <Button variant="secondary" size="sm" disabled={diffLoading} onclick={loadDiff}>
          {diffLoading ? 'Loading…' : diffLoaded ? 'Reload diff' : 'View what changed'}
        </Button>
      </div>
      {#if diffError}
        <Alert tone="danger">{diffError}</Alert>
      {:else if diff}
        <div class="diff-body">
          <RevisionDiffView summary={diff.change_summary} />
        </div>
      {/if}
    {/if}
  </section>
</Card>

<style>
  .panel-note {
    font-size: 0.85rem;
    margin: 6px 0 0;
  }
  .quality-section {
    margin-top: var(--space-4);
  }
  .quality-section h3 {
    margin: 0 0 var(--space-2);
    font-size: 0.95rem;
  }
  .section-note {
    margin: 0;
    font-size: 0.85rem;
  }
  .val-status {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin: 0 0 var(--space-2);
  }
  .val-when {
    font-size: var(--text-2xs);
  }
  .provisional-note {
    margin-top: var(--space-2);
    font-size: var(--text-xs);
  }
  .failures {
    margin-top: var(--space-2);
  }
  .failures h4,
  h4 {
    margin: var(--space-2) 0 var(--space-1);
    font-size: 0.9rem;
  }
  .failures ul {
    margin: 0;
    padding-left: 18px;
    font-size: 0.87rem;
    display: grid;
    gap: 4px;
  }
  .lint-list {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--space-1);
    font-size: 0.87rem;
  }
  .lint-item {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .lint-msg {
    min-width: 0;
  }
  .lint-pos {
    font-size: var(--text-2xs);
  }
  .diff-actions {
    margin-top: var(--space-2);
  }
  .diff-body {
    margin-top: var(--space-3);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-lg);
    padding: var(--space-3);
    background: var(--color-surface-sunken);
  }
</style>