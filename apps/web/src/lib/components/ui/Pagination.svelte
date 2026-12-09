<script lang="ts">
  // Pagination (Phase 13 UI kit).
  //
  // Two-way bindable `page` (1-based) + `pageCount`. Renders numbered page
  // buttons when there are ≤7 pages, otherwise Prev/Next + a "Page x of y"
  // indicator (always rendered alongside). `onchange` fires on navigation.
  // Renders nothing when there is only one page.
  import { cn } from './cn';

  let {
    page = $bindable(1),
    pageCount,
    onchange = undefined,
    label = 'Pagination',
    class: className = ''
  }: {
    page?: number;
    pageCount: number;
    onchange?: (page: number) => void;
    label?: string;
    class?: string;
  } = $props();

  const numbered = $derived(pageCount <= 7);
  const pages = $derived<number[]>(
    numbered
      ? Array.from({ length: Math.max(pageCount, 0) }, (_, i) => i + 1)
      : []
  );

  function go(next: number): void {
    if (next < 1 || next > pageCount || next === page) return;
    page = next;
    onchange?.(next);
  }
</script>

{#if pageCount > 1}
  <nav class={cn('pp-pagination', className)} aria-label={label}>
    <button
      type="button"
      class="pp-pagination__btn"
      disabled={page <= 1}
      onclick={() => go(page - 1)}
      aria-label="Previous page"
    >
      ‹ Prev
    </button>
    {#if numbered}
      {#each pages as p (p)}
        <button
          type="button"
          class={cn('pp-pagination__btn', p === page && 'pp-pagination__btn--active')}
          aria-current={p === page ? 'page' : undefined}
          onclick={() => go(p)}
        >
          {p}
        </button>
      {/each}
    {:else}
      <span class="pp-pagination__indicator">Page {page} of {pageCount}</span>
    {/if}
    <button
      type="button"
      class="pp-pagination__btn"
      disabled={page >= pageCount}
      onclick={() => go(page + 1)}
      aria-label="Next page"
    >
      Next ›
    </button>
  </nav>
{/if}

<style>
  .pp-pagination {
    display: flex;
    gap: var(--space-2);
    align-items: center;
    justify-content: center;
    margin-top: var(--space-4);
    flex-wrap: wrap;
  }
  .pp-pagination__btn {
    padding: var(--space-1) var(--space-3);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-md);
    background: var(--color-surface);
    color: var(--color-text);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
    transition: border-color var(--transition-fast) var(--transition-ease),
                background-color var(--transition-fast) var(--transition-ease);
  }
  .pp-pagination__btn:hover:not(:disabled) {
    border-color: var(--color-accent);
    background: var(--color-accent-soft);
  }
  .pp-pagination__btn:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .pp-pagination__btn--active {
    border-color: var(--color-accent);
    background: var(--color-accent);
    color: var(--color-accent-contrast);
    font-weight: 600;
  }
  .pp-pagination__indicator {
    color: var(--color-text-muted);
    font-size: var(--text-sm);
    padding: 0 var(--space-2);
  }
</style>