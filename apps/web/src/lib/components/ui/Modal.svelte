<script lang="ts">
  // Modal (Phase 13 UI kit).
  //
  // Controlled dialog: `open` is two-way bindable; `onclose` fires on EVERY
  // true→false transition of `open` — internal paths (Escape, backdrop
  // click) and caller-driven external `open = false` alike (pinned by
  // Modal.mount.test.ts). Accessibility/focus:
  //  - role="dialog" + aria-modal + aria-labelledby (title);
  //  - on open, focus moves to the first focusable element inside (or the
  //    dialog itself) and the previously focused element is remembered;
  //  - Tab / Shift+Tab are trapped inside the dialog while open;
  //  - on close, focus returns to the remembered element.
  // Escape and the Tab trap listen on `document` while open, so they work
  // even when focus is on the backdrop. One modal at a time (nested modals
  // would both trap) — not a supported pattern.
  //
  // Visual pattern continues the Phase 10 admin modal (backdrop + card).
  //
  // `dismissible` (Phase 14, default true): when false, the INTERNAL close
  // paths (Escape, backdrop click) are inert — for dialogs that must not be
  // dismissed mid-operation (e.g. the admin password-reset modal while a
  // reset request is in flight). An external `open = false` still closes and
  // still fires `onclose` (the pinned contract above is unaffected).
  import type { Snippet } from 'svelte';
  import { tick } from 'svelte';
  import { cn } from './cn';
  import { uniqueId } from './ids';

  let {
    open = $bindable(false),
    title = undefined,
    dismissible = true,
    onclose = undefined,
    class: className = '',
    children
  }: {
    open?: boolean;
    title?: string;
    dismissible?: boolean;
    onclose?: () => void;
    class?: string;
    children?: Snippet;
  } = $props();

  const titleId = uniqueId('pp-modal-title');
  let dialogEl = $state<HTMLElement | null>(null);

  const FOCUSABLE =
    'a[href], button:not([disabled]), textarea:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])';

  function close(): void {
    // No onclose here — the transition effect below fires it for EVERY
    // close path (internal and external) exactly once.
    open = false;
  }

  // onclose on every true→false transition of `open`. `wasOpen` is a plain
  // (non-reactive) variable and the effect body only reads `open`, so the
  // effect can never loop on its own write; external callers flipping
  // `open` to false get the same notification as Escape/backdrop closes.
  let wasOpen = false;
  $effect(() => {
    const nowOpen = open;
    if (wasOpen && !nowOpen) {
      onclose?.();
    }
    wasOpen = nowOpen;
  });

  function onBackdropClick(event: MouseEvent): void {
    // Only when the backdrop itself is clicked — not clicks inside the card
    // that bubble up. Inert while `dismissible = false`.
    if (!dismissible) return;
    if (event.target === event.currentTarget) close();
  }

  function onDocumentKeydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') {
      if (!dismissible) return;
      event.stopPropagation();
      close();
      return;
    }
    if (event.key !== 'Tab' || !dialogEl) return;

    // Focus trap: cycle Tab/Shift+Tab within the dialog.
    const focusables = Array.from(dialogEl.querySelectorAll<HTMLElement>(FOCUSABLE));
    if (focusables.length === 0) {
      event.preventDefault();
      return;
    }
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    const active = document.activeElement;
    if (event.shiftKey) {
      if (active === first || active === dialogEl) {
        event.preventDefault();
        last.focus();
      }
    } else if (active === last) {
      event.preventDefault();
      first.focus();
    }
  }

  // Focus management: on open remember the trigger + move focus inside;
  // on close restore focus. The effect re-runs when `open` flips; its
  // cleanup is the restore step.
  $effect(() => {
    if (!open) return;
    const previouslyFocused = document.activeElement as HTMLElement | null;
    document.addEventListener('keydown', onDocumentKeydown);
    tick().then(() => {
      const target = dialogEl?.querySelector<HTMLElement>(FOCUSABLE) ?? dialogEl;
      target?.focus();
    });
    return () => {
      document.removeEventListener('keydown', onDocumentKeydown);
      previouslyFocused?.focus();
    };
  });
</script>

{#if open}
  <!-- role=presentation: the backdrop is a presentational click surface; the
       dialog inside carries the semantics. Keyboard support (Escape, Tab
       trap) is global via the document keydown listener while open. -->
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <div class="pp-modal-backdrop" role="presentation" onclick={onBackdropClick}>
    <div
      bind:this={dialogEl}
      class={cn('pp-modal', className)}
      role="dialog"
      aria-modal="true"
      aria-labelledby={title !== undefined ? titleId : undefined}
      tabindex="-1"
    >
      {#if title !== undefined}
        <h2 class="pp-modal__title" id={titleId}>{title}</h2>
      {/if}
      {@render children?.()}
    </div>
  </div>
{/if}

<style>
  .pp-modal-backdrop {
    position: fixed;
    inset: 0;
    background: var(--color-backdrop);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-5);
    z-index: var(--z-modal);
  }
  .pp-modal {
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    box-shadow: var(--shadow-lg);
    padding: var(--space-5);
    width: 100%;
    max-width: 30rem;
    max-height: calc(100vh - 2 * var(--space-5));
    overflow-y: auto;
  }
  .pp-modal:focus-visible {
    outline: none; /* programmatic focus target — no visible ring needed */
  }
  .pp-modal__title {
    margin: 0 0 var(--space-3);
    font-size: var(--text-xl);
  }
</style>