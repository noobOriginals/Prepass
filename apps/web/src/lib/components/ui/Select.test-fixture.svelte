<script lang="ts">
  // Phase 22 review — Select bind:value + onchange ordering contract.
  //
  // Renders the REAL Select kit component exactly the way the browse page
  // wires its language/sort filters (bind:value into the page's $state +
  // an onchange handler that reads that state SYNCHRONOUSLY — the browse
  // page's onLanguageChange/onSortChange call syncUrl(), which builds the
  // URL from the bound state at handler time). The admin role editor is
  // the same pattern (saveRole reads roleDrafts[u.id] synchronously).
  //
  // If Svelte's bind:value listener ever ran AFTER the caller's onchange
  // (a compiler-version change would do it silently), the browse filters
  // would drop the FIRST selection change: syncUrl would read the stale
  // state, the URL would not change, and the effect would never re-run.
  // This fixture records the value the handler observed so the test can
  // pin the ordering. Not imported by the app.
  import Select from './Select.svelte';
  import type { SelectOption } from './types';

  const OPTIONS: SelectOption[] = [
    { value: '', label: 'All languages' },
    { value: 'python', label: 'Python' },
    { value: 'go', label: 'Go' }
  ];

  let value = $state('');
  /** The bound value as seen by the onchange handler when it fired. */
  let seenByHandler = $state<string | null>(null);

  function onChange(): void {
    // Mirrors the browse page: read the bound state synchronously.
    seenByHandler = value;
  }

  /** The parent's live bound value (what syncUrl would read). */
  export function getValue(): string {
    return value;
  }

  /** The value the onchange handler saw (null = never fired). */
  export function getSeenByHandler(): string | null {
    return seenByHandler;
  }
</script>

<div data-testid="select-fixture">
  <Select options={OPTIONS} bind:value label="Language" onchange={onChange} />
</div>