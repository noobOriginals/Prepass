<script lang="ts">
  // Input (Phase 13 UI kit).
  //
  // Two-way bindable `value`. Renders a <label for> when `label` is given
  // (id auto-generated when not provided, so label/input stay wired).
  // Extra attributes (name, min, max, step, autocomplete, aria-*, ...) pass
  // through via rest props.
  import type { HTMLInputAttributes } from 'svelte/elements';
  import { cn } from './cn';
  import { uniqueId } from './ids';

  let {
    value = $bindable(''),
    label = undefined,
    type = 'text',
    placeholder = undefined,
    disabled = false,
    required = false,
    id = undefined,
    class: className = '',
    ...restProps
  }: {
    value?: string;
    label?: string;
    // Phase 31: `datetime-local` joins the union (the contest schedule form
    // — additive, the styling is type-agnostic).
    type?: 'text' | 'email' | 'password' | 'number' | 'search' | 'url' | 'datetime-local';
    placeholder?: string;
    disabled?: boolean;
    required?: boolean;
    id?: string;
    class?: string;
    // Phase 14: type the pass-through attributes (aria-*, name, min, max,
    // step, autocomplete, on* handlers, ...) so callers stay type-checked —
    // the runtime spread already supported them, the prop type did not.
  } & HTMLInputAttributes = $props();

  // Stable per instance; follows an explicit `id` prop if the caller changes it.
  const generatedId = uniqueId('pp-input');
  const inputId = $derived(id ?? generatedId);
</script>

<div class={cn('pp-field', className)}>
  {#if label !== undefined}
    <label class="pp-field__label" for={inputId}>{label}</label>
  {/if}
  <input
    bind:value
    id={inputId}
    {type}
    {placeholder}
    {disabled}
    {required}
    class="pp-input"
    {...restProps}
  />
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
  .pp-input {
    width: 100%;
    padding: var(--space-2);
    /* Phase 14 (Phase 13 deferred item): stronger border so the control
       boundary is identifiable (WCAG 1.4.11 direction). */
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-md);
    font: inherit;
    background: var(--color-surface);
    color: var(--color-text);
    transition: border-color var(--transition-fast) var(--transition-ease);
  }
  .pp-input:focus-visible {
    outline: var(--focus-ring-width) solid var(--color-focus);
    outline-offset: var(--focus-ring-offset);
    border-color: var(--color-accent);
  }
  .pp-input:disabled {
    opacity: 0.6;
    cursor: not-allowed;
  }
</style>