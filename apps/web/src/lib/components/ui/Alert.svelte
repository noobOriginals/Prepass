<script lang="ts">
  // Alert (Phase 13 UI kit). Inline message banner — tone maps onto the
  // --color-{tone}-* token pairs. `role` follows the tone: assertive
  // ("alert") for danger, polite ("status") otherwise. Optional dismiss
  // button when `ondismiss` is provided. Title + content via props/snippet.
  import type { Snippet } from 'svelte';
  import { cn } from './cn';
  import type { Tone } from './types';

  let {
    tone = 'info',
    title = undefined,
    ondismiss = undefined,
    class: className = '',
    children
  }: {
    tone?: Exclude<Tone, 'neutral' | 'accent'>;
    title?: string;
    ondismiss?: () => void;
    class?: string;
    children?: Snippet;
  } = $props();

  // danger is assertive; everything else is a polite status update.
  const role = $derived(tone === 'danger' ? 'alert' : 'status');
</script>

<div class={cn('pp-alert', `pp-alert--${tone}`, className)} {role}>
  <div class="pp-alert__content">
    {#if title !== undefined}
      <strong class="pp-alert__title">{title}</strong>
    {/if}
    {#if children}
      <div>{@render children()}</div>
    {/if}
  </div>
  {#if ondismiss}
    <button type="button" class="pp-alert__dismiss" onclick={ondismiss} aria-label="Dismiss">
      ×
    </button>
  {/if}
</div>

<style>
  .pp-alert {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border: 1px solid;
    border-radius: var(--radius-lg);
    font-size: var(--text-sm);
    margin: var(--space-3) 0;
  }
  .pp-alert__content {
    flex: 1;
    min-width: 0;
  }
  .pp-alert__title {
    display: block;
    margin-bottom: 2px;
  }
  .pp-alert__dismiss {
    background: transparent;
    border: none;
    font: inherit;
    font-size: var(--text-base);
    line-height: 1;
    cursor: pointer;
    color: inherit;
    opacity: 0.7;
    padding: 0 var(--space-1);
  }
  .pp-alert__dismiss:hover {
    opacity: 1;
  }
  .pp-alert__dismiss:focus-visible {
    outline: var(--focus-ring-width) solid var(--color-focus);
    outline-offset: var(--focus-ring-offset);
  }

  .pp-alert--info {
    background: var(--color-info-bg);
    border-color: var(--color-info-border);
    color: var(--color-info-text);
  }
  .pp-alert--success {
    background: var(--color-success-bg);
    border-color: var(--color-success-border);
    color: var(--color-success-text);
  }
  .pp-alert--warning {
    background: var(--color-warning-bg);
    border-color: var(--color-warning-border);
    color: var(--color-warning-text);
  }
  .pp-alert--danger {
    background: var(--color-danger-bg);
    border-color: var(--color-danger-border);
    color: var(--color-danger-text);
  }
</style>