<script lang="ts">
  // FavouriteToggle (Phase 26) — the heart button on statement pages.
  //
  // PRESENTATIONAL: the page owns the state + the API call (the toggle is
  // server-authoritative — the button awaits the toggle response and renders
  // the state it returned; on failure the page reverts + surfaces the
  // error). `onclick` fires on every click; `pending` disables the button
  // while a toggle is in flight (no double-fire).
  //
  // Accessibility: a real <button> with aria-pressed (the pressed state IS
  // the favourite state) + a descriptive aria-label. The heart is an inline
  // SVG (no icon dependency — the repo has none): filled + danger-toned
  // when favourited, outlined + muted otherwise; both themes ride the
  // --color-danger token pair (app.css).
  import { cn } from './ui/cn';

  let {
    favourited = false,
    pending = false,
    onclick = undefined,
    class: className = ''
  }: {
    favourited?: boolean;
    pending?: boolean;
    onclick?: (event: MouseEvent) => void;
    class?: string;
  } = $props();

  // Kit convention: `class` merges via cn() (one attribute, no clash with
  // the state class).
  const classes = $derived(cn('favourite-toggle', favourited && 'favourited', className));
</script>

<button
  type="button"
  class={classes}
  aria-pressed={favourited}
  aria-label={favourited ? 'Remove from favourites' : 'Add to favourites'}
  title={favourited ? 'Remove from favourites' : 'Add to favourites'}
  disabled={pending}
  {onclick}
>
  <svg
    class="heart"
    viewBox="0 0 24 24"
    stroke-width="2"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
    focusable="false"
  >
    <path
      d="M19 14c1.49-1.46 3-3.21 3-5.5A5.5 5.5 0 0 0 16.5 3c-1.76 0-3 .5-4.5 2-1.5-1.5-2.74-2-4.5-2A5.5 5.5 0 0 0 2 8.5c0 2.3 1.5 4.05 3 5.5l7 7Z"
    />
  </svg>
  <span class="label">{favourited ? 'Favourited' : 'Favourite'}</span>
</button>

<style>
  .favourite-toggle {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) var(--space-3);
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-lg);
    color: var(--color-text-muted);
    font: inherit;
    font-size: 0.9rem;
    cursor: pointer;
    transition: color 120ms ease, border-color 120ms ease, background 120ms ease;
  }
  .favourite-toggle:hover:not(:disabled) {
    border-color: var(--color-border-strong);
    color: var(--color-text);
  }
  .favourite-toggle:focus-visible {
    outline: 2px solid var(--color-accent);
    outline-offset: 2px;
  }
  .favourite-toggle:disabled {
    opacity: 0.6;
    cursor: default;
  }
  .heart {
    width: 1.05rem;
    height: 1.05rem;
    fill: none;
    stroke: currentColor;
    flex-shrink: 0;
  }
  /* The favourited state: filled heart + danger tone (the token pair both
     themes define — no hardcoded colors). */
  .favourite-toggle.favourited {
    color: var(--color-danger);
    border-color: var(--color-danger-border);
    background: var(--color-danger-bg);
  }
  .favourite-toggle.favourited .heart {
    fill: currentColor;
  }
  .favourite-toggle.favourited:hover:not(:disabled) {
    color: var(--color-danger-hover);
  }
  @media (prefers-reduced-motion: reduce) {
    .favourite-toggle {
      transition: none;
    }
  }
</style>