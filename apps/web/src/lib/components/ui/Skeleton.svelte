<script lang="ts">
  // Skeleton (Phase 13 UI kit). Shimmering loading placeholder block.
  // Decorative (aria-hidden) — pair with a real loading message for screen
  // readers. The shimmer animation is killed globally under
  // prefers-reduced-motion (see app.css), leaving a static tinted block.
  import { cn } from './cn';

  let {
    width = '100%',
    height = '1em',
    class: className = ''
  }: {
    width?: string;
    height?: string;
    class?: string;
  } = $props();
</script>

<span
  aria-hidden="true"
  class={cn('pp-skeleton', className)}
  style="width: {width}; height: {height};"
></span>

<style>
  .pp-skeleton {
    display: inline-block;
    border-radius: var(--radius-sm);
    background: linear-gradient(
      90deg,
      var(--color-subtle-bg) 25%,
      var(--color-border) 50%,
      var(--color-subtle-bg) 75%
    );
    background-size: 200% 100%;
    animation: pp-skeleton-shimmer 1.4s ease-in-out infinite;
  }

  @keyframes pp-skeleton-shimmer {
    from {
      background-position: 200% 0;
    }
    to {
      background-position: -200% 0;
    }
  }
</style>