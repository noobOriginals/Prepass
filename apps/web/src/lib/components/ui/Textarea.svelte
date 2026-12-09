<script lang="ts">
  // Textarea (Phase 13 UI kit). Two-way bindable `value`; same label/id and
  // rest-props conventions as Input.
  import type { HTMLTextareaAttributes } from 'svelte/elements';
  import { cn } from './cn';
  import { uniqueId } from './ids';

  let {
    value = $bindable(''),
    label = undefined,
    placeholder = undefined,
    disabled = false,
    required = false,
    rows = 5,
    id = undefined,
    class: className = '',
    ...restProps
  }: {
    value?: string;
    label?: string;
    placeholder?: string;
    disabled?: boolean;
    required?: boolean;
    rows?: number;
    id?: string;
    class?: string;
    // Phase 14: type the pass-through attributes (aria-*, on* handlers, ...)
    // — see the note in Input.svelte.
  } & HTMLTextareaAttributes = $props();

  // Stable per instance; follows an explicit `id` prop if the caller changes it.
  const generatedId = uniqueId('pp-textarea');
  const textareaId = $derived(id ?? generatedId);
</script>

<div class={cn('pp-field', className)}>
  {#if label !== undefined}
    <label class="pp-field__label" for={textareaId}>{label}</label>
  {/if}
  <textarea
    bind:value
    id={textareaId}
    {placeholder}
    {disabled}
    {required}
    {rows}
    class="pp-textarea"
    {...restProps}
  ></textarea>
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
  .pp-textarea {
    width: 100%;
    min-height: 90px;
    resize: vertical;
    padding: var(--space-2);
    /* Phase 14 (Phase 13 deferred item): stronger control boundary. */
    border: 1px solid var(--color-border-strong);
    border-radius: var(--radius-md);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    background: var(--color-surface);
    color: var(--color-text);
    transition: border-color var(--transition-fast) var(--transition-ease);
  }
  .pp-textarea:focus-visible {
    outline: var(--focus-ring-width) solid var(--color-focus);
    outline-offset: var(--focus-ring-offset);
    border-color: var(--color-accent);
  }
  .pp-textarea:disabled {
    opacity: 0.6;
    cursor: not-allowed;
  }
</style>