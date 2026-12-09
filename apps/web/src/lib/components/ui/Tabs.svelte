<script lang="ts">
  // Tabs (Phase 13 UI kit).
  //
  // Renders an accessible tablist (role=tablist/tab, aria-selected, roving
  // tabindex) with automatic-activation keyboard support: ArrowLeft/Right
  // cycle (skipping disabled tabs), Home/End jump to the ends. Selection is
  // two-way bindable (`value`); `onchange` fires on every selection change.
  //
  // Panels are the caller's responsibility (the component only renders the
  // tab strip): give each panel role="tabpanel" and, if you want the
  // association, aria-labelledby pointing at a stable id you pass as `id`.
  import { cn } from './cn';
  import { uniqueId } from './ids';
  import type { TabItem } from './types';

  let {
    tabs,
    value = $bindable(''),
    onchange = undefined,
    ariaLabel = 'Tabs',
    idPrefix = undefined,
    class: className = ''
  }: {
    tabs: TabItem[];
    value?: string;
    onchange?: (id: string) => void;
    ariaLabel?: string;
    /** Prefix for generated tab/panel ids (for caller-side aria wiring). */
    idPrefix?: string;
    class?: string;
  } = $props();

  // Stable per instance; follows an explicit `idPrefix` if the caller changes it.
  const generatedBaseId = uniqueId('pp-tabs');
  const baseId = $derived(idPrefix ?? generatedBaseId);
  let tablistEl = $state<HTMLElement | null>(null);

  // Default to the first enabled tab when nothing is selected yet. Sets
  // `value` DIRECTLY (no `onchange`) — a mount-time default selection is
  // not a user choice, and firing the event here would double-fetch for
  // consumers that refetch on change.
  $effect(() => {
    if (value === '' && tabs.length > 0) {
      const first = tabs.find((t) => !t.disabled);
      if (first) value = first.id;
    }
  });

  // Explicit selection (click / keyboard) — fires `onchange`.
  function select(id: string): void {
    value = id;
    onchange?.(id);
  }

  // The tab that participates in the keyboard roving tabindex: the selected
  // one, or the first enabled one when the selection is empty/invalid.
  const focusableId = $derived.by(() => {
    const selected = tabs.find((t) => t.id === value && !t.disabled);
    if (selected) return selected.id;
    return tabs.find((t) => !t.disabled)?.id ?? '';
  });

  function tabButtons(): HTMLButtonElement[] {
    return tablistEl
      ? Array.from(tablistEl.querySelectorAll<HTMLButtonElement>('[role="tab"]'))
      : [];
  }

  function onKeydown(event: KeyboardEvent): void {
    const buttons = tabButtons();
    const enabled = buttons
      .map((b, i) => (b.disabled ? -1 : i))
      .filter((i) => i >= 0);
    if (enabled.length === 0) return;

    const current = buttons.findIndex((b) => b === document.activeElement);
    let target: number;
    switch (event.key) {
      case 'ArrowRight':
        target = current < 0
          ? enabled[0]
          : enabled[(enabled.indexOf(current) + 1) % enabled.length];
        break;
      case 'ArrowLeft':
        target = current < 0
          ? enabled[enabled.length - 1]
          : enabled[(enabled.indexOf(current) - 1 + enabled.length) % enabled.length];
        break;
      case 'Home':
        target = enabled[0];
        break;
      case 'End':
        target = enabled[enabled.length - 1];
        break;
      default:
        return;
    }
    event.preventDefault();
    const tab = tabs[target];
    select(tab.id);
    buttons[target].focus();
  }
</script>

<div
  bind:this={tablistEl}
  class={cn('pp-tabs', className)}
  role="tablist"
  aria-label={ariaLabel}
  tabindex="-1"
  onkeydown={onKeydown}
>
  {#each tabs as tab, i (tab.id)}
    <button
      type="button"
      role="tab"
      id={`${baseId}-tab-${tab.id}`}
      aria-selected={tab.id === value}
      aria-controls={`${baseId}-panel-${tab.id}`}
      tabindex={tab.id === focusableId ? 0 : -1}
      disabled={tab.disabled}
      class={cn('pp-tab', tab.id === value && 'pp-tab--active')}
      onclick={() => {
        if (!tab.disabled) select(tab.id);
      }}
    >
      {tab.label}
    </button>
  {/each}
</div>

<style>
  .pp-tabs {
    display: flex;
    gap: var(--space-2);
    margin: var(--space-3) 0;
    border-bottom: 1px solid var(--color-border);
  }
  .pp-tab {
    background: transparent;
    border: none;
    border-bottom: 3px solid transparent;
    padding: 10px var(--space-4);
    font: inherit;
    font-weight: 600;
    color: var(--color-text-muted);
    cursor: pointer;
    transition: color var(--transition-fast) var(--transition-ease);
  }
  .pp-tab:hover:not(:disabled) {
    color: var(--color-text);
  }
  .pp-tab:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .pp-tab--active {
    color: var(--color-accent);
    border-bottom-color: var(--color-accent);
  }
</style>