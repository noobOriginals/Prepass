<script lang="ts">
  // RevisionDiffView (Phase 19). Renders a server-computed
  // RevisionChangeSummary: the headline, statement-level field changes, the
  // structured markdown diff, subtask field-level changes and
  // reference-solution changes.
  //
  // RENDERING DECISION (Phase 19 spec): the diff is rendered as a
  // DIFF VIEW — added/removed/unchanged lines painted from the structured
  // payload — instead of rendering the old/new markdown side by side with
  // the Markdown component. Reasons: (1) it shows exactly what moved in ONE
  // view (the roadmap-3 payoff), (2) diff lines are plain text rendered via
  // Svelte's escaped {{text}} interpolation — no {@html}, no sanitization
  // surface at all, (3) it works for the curation "changed since last
  // review" diff, where side-by-side current-state rendering would not show
  // the delta. Token-driven styles, both themes.
  import { Badge } from '#lib/components/ui';
  import type { RevisionChangeSummary } from '#lib/types';

  let { summary }: { summary: RevisionChangeSummary | null } = $props();

  function formatValue(value: unknown): string {
    if (value === null || value === undefined) return '(none)';
    if (typeof value === 'string') return value === '' ? '(empty)' : value;
    if (typeof value === 'object') return JSON.stringify(value);
    return String(value);
  }

  function changeLabel(kind: string): string {
    switch (kind) {
      case 'added':
        return 'Added';
      case 'removed':
        return 'Removed';
      case 'modified':
        return 'Changed';
      case 'changed':
        return 'Changed';
      default:
        return kind;
    }
  }

  function changeTone(kind: string): 'success' | 'danger' | 'warning' {
    switch (kind) {
      case 'added':
        return 'success';
      case 'removed':
        return 'danger';
      default:
        return 'warning';
    }
  }
</script>

{#if summary === null}
  <p class="muted diff-note">Initial version — no predecessor to compare against.</p>
{:else}
  <p class="diff-headline">{summary.headline === '' ? 'No content changes' : summary.headline}</p>

  {#if summary.statement_field_changes.length > 0}
    <div class="diff-section">
      <h3 class="diff-section-title">Statement fields</h3>
      <ul class="field-list">
        {#each summary.statement_field_changes as fc (fc.field)}
          <li>
            <code>{fc.field}</code>:
            <span class="field-old">{formatValue(fc.old)}</span>
            →
            <span class="field-new">{formatValue(fc.new)}</span>
          </li>
        {/each}
      </ul>
    </div>
  {/if}

  {#if summary.statement_md_changed}
    <div class="diff-section">
      <h3 class="diff-section-title">Statement text</h3>
      <div class="diff-view" aria-label="Markdown diff between revisions">
        {#each summary.md_diff as line, i (i)}
          <div class="diff-line diff-line--{line.kind}">
            <span class="diff-sign" aria-hidden="true">
              {line.kind === 'added' ? '+' : line.kind === 'removed' ? '−' : ' '}
            </span>
            <span class="diff-text">{line.text === '' ? ' ' : line.text}</span>
          </div>
        {/each}
      </div>
    </div>
  {/if}

  {#if summary.subtask_changes.length > 0}
    <div class="diff-section">
      <h3 class="diff-section-title">
        Subtasks
        <span class="muted diff-counts">
          {summary.subtasks_added} added · {summary.subtasks_removed} removed ·
          {summary.subtasks_modified} changed · {summary.subtask_field_changes} field changes
        </span>
      </h3>
      {#each summary.subtask_changes as sc (sc.position)}
        <div class="subtask-change">
          <div class="subtask-change-head">
            <strong>Subtask #{sc.position}</strong>
            <Badge tone={changeTone(sc.kind)}>{changeLabel(sc.kind)}</Badge>
          </div>
          {#if sc.fields.length > 0}
            <table class="field-table">
              <thead>
                <tr>
                  <th>Field</th>
                  <th>Old</th>
                  <th>New</th>
                </tr>
              </thead>
              <tbody>
                {#each sc.fields as fc (fc.field)}
                  <tr>
                    <td><code>{fc.field}</code></td>
                    <td class="field-old">{formatValue(fc.old)}</td>
                    <td class="field-new">{formatValue(fc.new)}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {/if}
        </div>
      {/each}
    </div>
  {/if}

  {#if summary.reference_solution_changes.length > 0}
    <div class="diff-section">
      <h3 class="diff-section-title">Reference solutions</h3>
      {#each summary.reference_solution_changes as rc, i (i)}
        <div class="subtask-change">
          <div class="subtask-change-head">
            <strong>{rc.language.toUpperCase()} solution</strong>
            <Badge tone={changeTone(rc.kind)}>{changeLabel(rc.kind)}</Badge>
          </div>
          {#if rc.kind !== 'added' && rc.old_source !== null}
            <div class="ref-label">Old source</div>
            <pre class="ref-source">{rc.old_source}</pre>
          {/if}
          {#if rc.kind !== 'removed' && rc.new_source !== null}
            <div class="ref-label">New source</div>
            <pre class="ref-source">{rc.new_source}</pre>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
{/if}

<style>
  .diff-note {
    margin: 0;
    font-size: var(--text-sm);
  }
  .diff-headline {
    margin: 0 0 var(--space-3);
    font-weight: 600;
    font-size: var(--text-sm);
  }
  .diff-section {
    margin-top: var(--space-3);
  }
  .diff-section:first-child {
    margin-top: 0;
  }
  .diff-section-title {
    font-size: var(--text-sm);
    margin: 0 0 var(--space-2);
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .diff-counts {
    font-weight: 400;
    font-size: var(--text-2xs);
  }

  /* Structured diff view — token-driven, both themes. Lines are plain text
     (escaped interpolation), never HTML. */
  .diff-view {
    border: 1px solid var(--color-border);
    border-radius: var(--radius-lg);
    overflow: hidden;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    line-height: var(--leading-base);
    max-height: 420px;
    overflow-y: auto;
    background: var(--color-surface-sunken);
  }
  .diff-line {
    display: flex;
    gap: var(--space-2);
    padding: 1px var(--space-2);
    white-space: pre-wrap;
    word-break: break-word;
  }
  .diff-sign {
    flex: 0 0 auto;
    user-select: none;
    opacity: 0.75;
    width: 1ch;
    text-align: center;
  }
  .diff-text {
    min-width: 0;
  }
  .diff-line--added {
    background: var(--color-success-bg);
    color: var(--color-success-text);
  }
  .diff-line--removed {
    background: var(--color-danger-bg);
    color: var(--color-danger-text);
  }
  .diff-line--unchanged {
    color: var(--color-text-muted);
  }

  .field-list {
    margin: 0;
    padding-left: 18px;
    font-size: var(--text-sm);
  }
  .field-list li {
    margin-bottom: var(--space-1);
  }
  .field-old {
    color: var(--color-danger-text);
    white-space: pre-wrap;
    word-break: break-word;
  }
  .field-new {
    color: var(--color-success-text);
    white-space: pre-wrap;
    word-break: break-word;
  }

  .subtask-change {
    border: 1px solid var(--color-border);
    border-radius: var(--radius-lg);
    padding: var(--space-2) var(--space-3);
    margin-bottom: var(--space-2);
    background: var(--color-surface-sunken);
  }
  .subtask-change:last-child {
    margin-bottom: 0;
  }
  .subtask-change-head {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
    margin-bottom: var(--space-2);
  }
  .field-table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--text-xs);
  }
  .field-table th,
  .field-table td {
    text-align: left;
    padding: var(--space-1) var(--space-2);
    border-top: 1px solid var(--color-border);
    vertical-align: top;
  }
  .field-table th {
    border-top: none;
    color: var(--color-text-muted);
    font-weight: 600;
  }
  .ref-label {
    font-size: var(--text-2xs);
    color: var(--color-text-muted);
    text-transform: uppercase;
    letter-spacing: 0.03em;
    margin: var(--space-2) 0 2px;
  }
  .ref-source {
    margin: 0;
    background: var(--color-code-bg);
    color: var(--color-code-text);
    padding: var(--space-2);
    border-radius: var(--radius-md);
    overflow-x: auto;
    white-space: pre-wrap;
    word-break: break-word;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }
</style>