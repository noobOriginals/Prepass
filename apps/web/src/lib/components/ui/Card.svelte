<script lang="ts">
  // Card (Phase 13 UI kit). Surface container with border + radius.
  // `padded={false}` removes the default padding (for edge-to-edge content
  // like tables). Content via the `children` snippet.
  import type { Snippet } from 'svelte';
  import { cn } from './cn';

  let {
    padded = true,
    class: className = '',
    children
  }: {
    padded?: boolean;
    class?: string;
    children?: Snippet;
  } = $props();
</script>

<div class={cn('pp-card', !padded && 'pp-card--flush', className)}>
  {@render children?.()}
</div>

<style>
  .pp-card {
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-4) var(--space-5);
  }
  .pp-card--flush {
    padding: 0;
  }
</style>