<script lang="ts">
  // Select (Phase 13 UI kit). Options-driven (`options` prop, not a slot) to
  // keep the API lean; two-way bindable `value`. An empty-value placeholder
  // option is rendered first when `placeholder` is given. Extra attributes
  // pass through via rest props.
  import type { HTMLSelectAttributes } from 'svelte/elements';
  import { cn } from './cn';
  import { uniqueId } from './ids';
  import type { SelectOption } from './types';

  let {
    value = $bindable(''),
    options,
    label = undefined,
    placeholder = undefined,
    disabled = false,
    required = false,
    id = undefined,
    class: className = '',
    ...restProps
  }: {
    value?: string;
    options: SelectOption[];
    label?: string;
    placeholder?: string;
    disabled?: boolean;
    required?: boolean;
    id?: string;
    class?: string;
    // Phase 14: type the pass-through attributes (aria-*, on* handlers, ...)
    // — see the note in Input.svelte.
  } & HTMLSelectAttributes = $props();

  // Stable per instance; follows an explicit `id` prop if the caller changes it.
  const generatedId = uniqueId('pp-select');
  const selectId = $derived(id ?? generatedId);
</script>

<div class={cn('pp-field', className)}>
  {#if label !== undefined}
    <label class="pp-field__label" for={selectId}>{label}</label>
  {/if}
  <select
    bind:value
    id={selectId}
    {disabled}
    {required}
    class="pp-select"
    {...restProps}
  >
    {#if placeholder !== undefined}
      <option value="" disabled>{placeholder}</option>
    {/if}
    {#each options as option (option.value)}
      <option value={option.value} disabled={option.disabled}>{option.label}</option>
    {/each}
  </select>
</div>

<style>
  .pp-field {
    display: block;
  }
  .pp-field__label {
    display: block;
    font-weight: 600;
    font-size: var(--text-sm);
    margin: 0 0 var(--space-1);
  }
  .pp-select {
    width: 100%;
    padding: var(--space-2);
    /* Phase 14 (Phase 13 deferred item): stronger control boundary. */
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-md);
    font: inherit;
    background: var(--color-surface);
    color: var(--color-text);
    transition: border-color var(--transition-fast) var(--transition-ease);
  }
  .pp-select:focus-visible {
    outline: var(--focus-ring-width) solid var(--color-focus);
    outline-offset: var(--focus-ring-offset);
    border-color: var(--color-accent);
  }
  .pp-select:disabled {
    opacity: 0.6;
    cursor: not-allowed;
  }
</style>