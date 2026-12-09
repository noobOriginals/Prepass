<script lang="ts">
  // Badge (Phase 13 UI kit). Small status pill — tone maps onto the
  // --color-{tone}-* token pairs from app.css. Content via `children`.
  import type { Snippet } from 'svelte';
  import { cn } from './cn';
  import type { Tone } from './types';

  let {
    tone = 'neutral',
    class: className = '',
    children
  }: {
    tone?: Tone;
    class?: string;
    children?: Snippet;
  } = $props();
</script>

<span class={cn('pp-badge', `pp-badge--${tone}`, className)}>
  {@render children?.()}
</span>

<style>
  .pp-badge {
    display: inline-block;
    padding: 2px var(--space-2);
    border-radius: var(--radius-full);
    font-size: var(--text-2xs);
    font-weight: 700;
    letter-spacing: 0.02em;
    text-transform: uppercase;
    white-space: nowrap;
  }
  .pp-badge--neutral {
    background: var(--color-subtle-bg);
    color: var(--color-text-muted);
  }
  .pp-badge--accent {
    background: var(--color-accent-soft);
    color: var(--color-accent);
  }
  .pp-badge--success {
    background: var(--color-success-bg);
    color: var(--color-success-text);
  }
  .pp-badge--warning {
    background: var(--color-warning-bg);
    color: var(--color-warning-text);
  }
  .pp-badge--danger {
    background: var(--color-danger-bg);
    color: var(--color-danger-text);
  }
  .pp-badge--info {
    background: var(--color-info-bg);
    color: var(--color-info-text);
  }
</style>