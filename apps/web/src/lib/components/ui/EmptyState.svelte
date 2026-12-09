<script lang="ts">
  // EmptyState (Phase 13 UI kit). Centered placeholder for empty lists /
  // no-results views. `title` is required; `message` optional; the
  // `children` snippet carries actions (buttons/links).
  import type { Snippet } from 'svelte';
  import { cn } from './cn';

  let {
    title,
    message = undefined,
    class: className = '',
    children
  }: {
    title: string;
    message?: string;
    class?: string;
    children?: Snippet;
  } = $props();
</script>

<div class={cn('pp-empty', className)}>
  <p class="pp-empty__title">{title}</p>
  {#if message !== undefined}
    <p class="pp-empty__message">{message}</p>
  {/if}
  {#if children}
    <div class="pp-empty__action">
      {@render children()}
    </div>
  {/if}
</div>

<style>
  .pp-empty {
    text-align: center;
    padding: var(--space-10) var(--space-4);
  }
  .pp-empty__title {
    font-size: var(--text-lg);
    font-weight: 600;
    margin: 0 0 var(--space-2);
    color: var(--color-text);
  }
  .pp-empty__message {
    margin: 0 auto;
    max-width: 46ch;
    color: var(--color-text-muted);
    font-size: var(--text-sm);
  }
  .pp-empty__action {
    margin-top: var(--space-4);
    display: flex;
    gap: var(--space-2);
    justify-content: center;
    flex-wrap: wrap;
  }
</style>