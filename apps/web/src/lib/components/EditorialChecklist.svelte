<script lang="ts">
  // EditorialChecklist (Phase 24) — the review page's five-item editorial
  // checklist (clarity, example quality, scorer correctness, test coverage,
  // difficulty fit), stored on the curation request.
  //
  // SAVE TIMING (the Phase 24 decision): live-savable AND saved with the
  // decision. Every change here fires the live-save PUT immediately (a
  // toggle click or a note blur — both event-driven, no debounce needed);
  // the decision form ALSO carries the current checklist as the authoritative
  // snapshot (a failed live-save never loses the curator's work). Pending
  // requests only — the parent renders the read-only decided state itself.
  //
  // The tri-state `passed` (null = not reviewed) is deliberate: an untouched
  // item must never read as a failure (the reject gate counts FAILED items).
  //
  // Rejection rule (enforced server-side, mirrored here for instant
  // feedback): rejecting with ZERO failed checklist items is a 400 —
  // "rejections must be actionable". The parent reads the failed count from
  // the bound value it receives via `onchange`.
  //
  // Kit + tokens + both themes; mobile-responsive (stacked item rows).
  import { api } from '#lib/api';
  import { Alert, Badge, Textarea } from '#lib/components/ui';
  import { CHECKLIST_ITEMS, type ChecklistItem, type EditorialChecklist } from '#lib/types';

  let {
    requestId,
    initial = null,
    onchange
  }: {
    requestId: string;
    /** The stored checklist at mount (null = never recorded). Read once —
     *  the component owns the editing state from here. */
    initial?: EditorialChecklist | null;
    /** Fired on EVERY change with the full current checklist — the parent
     *  keeps its bound copy current for the decision payload. */
    onchange: (value: EditorialChecklist) => void;
  } = $props();

  type ItemKey = (typeof CHECKLIST_ITEMS)[number]['key'];

  function emptyItem(): ChecklistItem {
    return { passed: null, note: null };
  }

  function toItems(source: EditorialChecklist | null): Record<ItemKey, ChecklistItem> {
    const items = {} as Record<ItemKey, ChecklistItem>;
    for (const { key } of CHECKLIST_ITEMS) {
      items[key] = source ? { ...source[key] } : emptyItem();
    }
    return items;
  }

  // One-time initialization ON PURPOSE: the component owns the editing
  // state from mount onward (the parent re-renders the decided/read-only
  // state itself — it never re-feeds this component).
  // svelte-ignore state_referenced_locally
  let items = $state<Record<ItemKey, ChecklistItem>>(toItems(initial));

  let saveState = $state<'idle' | 'saving' | 'saved' | 'error'>('idle');
  let saveError = $state<string | null>(null);

  function currentChecklist(): EditorialChecklist {
    const out = {} as EditorialChecklist;
    for (const { key } of CHECKLIST_ITEMS) {
      out[key] = { ...items[key] };
    }
    return out;
  }

  async function save() {
    onchange(currentChecklist());
    saveState = 'saving';
    saveError = null;
    try {
      await api(`/curation/requests/${requestId}/checklist`, {
        method: 'PUT',
        body: currentChecklist()
      });
      saveState = 'saved';
    } catch (e) {
      saveState = 'error';
      saveError = e instanceof Error ? e.message : 'Failed to save the checklist';
    }
  }

  function setPassed(key: ItemKey, passed: boolean) {
    if (saveState === 'saving') return;
    // Toggle semantics: clicking the ACTIVE state clears it (back to
    // "not reviewed") — the tri-state stays reachable.
    items[key] = { ...items[key], passed: items[key].passed === passed ? null : passed };
    if (saveState === 'saved') saveState = 'idle';
    void save();
  }

  function onNoteBlur(key: ItemKey, value: string) {
    const note = value.trim() === '' ? null : value;
    if ((items[key].note ?? null) === note) return;
    items[key] = { ...items[key], note };
    void save();
  }
</script>

<!-- Root class for e2e/UI scoping (the Phase 23 panel convention). -->
<div class="editorial-checklist">
  <h2>Editorial checklist</h2>
  <p class="muted checklist-note">
    Mark each item as you review. <strong>Rejecting requires at least one failed
    item</strong> — the failed items (with their notes) become the structured
    feedback the author sees. The checklist saves as you work.
  </p>

  {#if saveError}
    <Alert tone="danger">{saveError}</Alert>
  {:else if saveState === 'saving'}
    <p class="muted save-hint" role="status">Saving…</p>
  {:else if saveState === 'saved'}
    <p class="muted save-hint" role="status">Checklist saved ✓</p>
  {/if}

  <ul class="checklist-items">
    {#each CHECKLIST_ITEMS as item (item.key)}
      <li class="checklist-item" data-checklist-item={item.key}>
        <div class="item-head">
          <span class="item-label">{item.label}</span>
          <span class="item-toggle" role="group" aria-label="{item.label} state">
            <button
              type="button"
              class="state-btn"
              class:state-btn--on={items[item.key].passed === true}
              aria-pressed={items[item.key].passed === true}
              disabled={saveState === 'saving'}
              onclick={() => setPassed(item.key, true)}
            >
              Pass
            </button>
            <button
              type="button"
              class="state-btn"
              class:state-btn--fail={items[item.key].passed === false}
              aria-pressed={items[item.key].passed === false}
              disabled={saveState === 'saving'}
              onclick={() => setPassed(item.key, false)}
            >
              Fail
            </button>
          </span>
          {#if items[item.key].passed === true}
            <Badge tone="success">passed</Badge>
          {:else if items[item.key].passed === false}
            <Badge tone="danger">failed</Badge>
          {:else}
            <Badge tone="neutral">not reviewed</Badge>
          {/if}
        </div>
        <Textarea
          value={items[item.key].note ?? ''}
          label="{item.label} note (optional)"
          rows={2}
          placeholder="Why? (shown to the author when this item fails)"
          onblur={(e) => onNoteBlur(item.key, (e.currentTarget as HTMLTextAreaElement).value)}
        />
      </li>
    {/each}
  </ul>
</div>

<style>
  .editorial-checklist {
    margin-top: var(--space-3);
  }
  .checklist-note {
    margin: var(--space-2) 0 0;
    font-size: 0.85rem;
  }
  .save-hint {
    margin: var(--space-2) 0 0;
    font-size: var(--text-2xs);
  }
  .checklist-items {
    list-style: none;
    margin: var(--space-3) 0 0;
    padding: 0;
    display: grid;
    gap: var(--space-2);
  }
  .checklist-item {
    border: 1px solid var(--color-border);
    border-radius: var(--radius-lg);
    background: var(--color-surface-sunken);
    padding: var(--space-2) var(--space-3);
  }
  .item-head {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
    margin-bottom: var(--space-2);
  }
  .item-label {
    font-weight: 600;
    font-size: var(--text-sm);
  }
  .item-toggle {
    display: inline-flex;
    gap: 4px;
  }
  .state-btn {
    border: 1px solid var(--color-border-strong);
    background: var(--color-surface);
    color: var(--color-text);
    border-radius: var(--radius-md);
    padding: 2px var(--space-2);
    font-size: var(--text-2xs);
    font-weight: 600;
    cursor: pointer;
    transition:
      background-color var(--transition-fast) var(--transition-ease),
      border-color var(--transition-fast) var(--transition-ease);
  }
  .state-btn:focus-visible {
    outline: var(--focus-ring-width) solid var(--color-focus);
    outline-offset: var(--focus-ring-offset);
  }
  .state-btn:disabled {
    opacity: 0.6;
    cursor: default;
  }
  .state-btn--on {
    background: var(--color-success-bg);
    border-color: var(--color-success-border);
    color: var(--color-success-text);
  }
  .state-btn--fail {
    background: var(--color-danger-bg);
    border-color: var(--color-danger-border);
    color: var(--color-danger-text);
  }
  @media (max-width: 480px) {
    .item-head {
      gap: var(--space-1);
    }
  }
</style>