<script lang="ts">
  // Button (Phase 13 UI kit).
  //
  // Renders an <a> when `href` is given (navigation), a <button> otherwise.
  // Extra attributes (aria-*, title, data-*) pass through via rest props.
  // `disabled` applies to the button form only — anchors ignore it.
  import type { Snippet } from 'svelte';
  import type { HTMLAttributes } from 'svelte/elements';
  import { cn } from './cn';
  import type { ButtonSize, ButtonVariant } from './types';

  let {
    variant = 'primary',
    size = 'md',
    href = undefined,
    type = 'button',
    disabled = false,
    onclick,
    class: className = '',
    children,
    ...restProps
  }: {
    variant?: ButtonVariant;
    size?: ButtonSize;
    href?: string;
    type?: 'button' | 'submit' | 'reset';
    disabled?: boolean;
    onclick?: (event: MouseEvent) => void;
    class?: string;
    children?: Snippet;
    // Phase 14: type the pass-through attributes (aria-*, title, data-*, ...)
    // so callers stay type-checked — the runtime spread already supported
    // them, the prop type did not. EventTarget (not a concrete element)
    // because the component renders <a> OR <button> depending on `href`.
  } & HTMLAttributes<EventTarget> = $props();

  const classes = $derived(
    cn('pp-button', `pp-button--${variant}`, size === 'sm' && 'pp-button--sm', className)
  );
</script>

{#if href !== undefined}
  <a {href} class={classes} {onclick} {...restProps}>
    {@render children?.()}
  </a>
{:else}
  <button {type} {disabled} class={classes} {onclick} {...restProps}>
    {@render children?.()}
  </button>
{/if}

<style>
  .pp-button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-4);
    border-radius: var(--radius-md);
    border: 1px solid transparent;
    font: inherit;
    font-weight: 600;
    line-height: var(--leading-tight);
    cursor: pointer;
    text-decoration: none;
    transition:
      background-color var(--transition-fast) var(--transition-ease),
      border-color var(--transition-fast) var(--transition-ease),
      color var(--transition-fast) var(--transition-ease);
  }
  .pp-button:focus-visible {
    outline: var(--focus-ring-width) solid var(--color-focus);
    outline-offset: var(--focus-ring-offset);
  }
  .pp-button:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .pp-button--primary {
    background: var(--color-accent);
    border-color: var(--color-accent);
    color: var(--color-accent-contrast);
  }
  .pp-button--primary:hover:not(:disabled) {
    background: var(--color-accent-hover);
    border-color: var(--color-accent-hover);
    text-decoration: none;
  }

  .pp-button--secondary {
    background: transparent;
    border-color: var(--color-accent);
    color: var(--color-accent);
  }
  .pp-button--secondary:hover:not(:disabled) {
    background: var(--color-accent-soft);
    text-decoration: none;
  }

  .pp-button--danger {
    background: var(--color-danger);
    border-color: var(--color-danger);
    color: var(--color-danger-contrast);
  }
  .pp-button--danger:hover:not(:disabled) {
    background: var(--color-danger-hover);
    border-color: var(--color-danger-hover);
    text-decoration: none;
  }

  .pp-button--ghost {
    background: transparent;
    border-color: var(--color-border);
    color: var(--color-text-muted);
  }
  .pp-button--ghost:hover:not(:disabled) {
    color: var(--color-text);
    border-color: var(--color-border-strong);
    text-decoration: none;
  }

  .pp-button--sm {
    padding: var(--space-1) var(--space-3);
    font-size: var(--text-xs);
  }
</style>