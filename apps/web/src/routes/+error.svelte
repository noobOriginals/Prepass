<script lang="ts">
  // SvelteKit error page (Phase 14). Unknown routes hit the adapter-static
  // SPA fallback (the API serves index.html for unmatched non-API paths —
  // apps/api/src/lib.rs fallback_service), the client router cannot match
  // them, and this page renders with status 404. Real render errors surface
  // here with their status/message too (500 etc.).
  import { Button } from '#lib/components/ui';

  // Kit passes the failed render's status + error; annotate explicitly —
  // there is no generated +error prop type.
  let { status, error }: { status: number; error: Error | null } = $props();

  const notFound = $derived(status === 404);
  const message = $derived(
    notFound
      ? "That page doesn't exist — it may have been moved, or the link is wrong."
      : error?.message || 'An unexpected error occurred while rendering this page.'
  );
</script>

<svelte:head>
  <title>{notFound ? 'Not found' : 'Something went wrong'} — Prepass</title>
</svelte:head>

<div class="error-page">
  <p class="error-page__status" aria-hidden="true">{status || 'Error'}</p>
  <h1>{notFound ? 'Page not found' : 'Something went wrong'}</h1>
  <p class="muted">{message}</p>
  <div class="error-page__actions">
    <Button href="/">Back to home</Button>
    <Button href="/statements" variant="secondary">Browse problems</Button>
  </div>
</div>

<style>
  .error-page {
    text-align: center;
    padding: var(--space-16) var(--space-4);
    max-width: 52ch;
    margin: 0 auto;
  }
  .error-page__status {
    font-size: var(--text-3xl);
    font-weight: 700;
    line-height: 1;
    color: var(--color-accent);
    margin: 0 0 var(--space-4);
    font-family: var(--font-mono);
  }
  .error-page h1 {
    margin: 0 0 var(--space-3);
  }
  .error-page .muted {
    margin: 0 auto;
  }
  .error-page__actions {
    margin-top: var(--space-6);
    display: flex;
    gap: var(--space-2);
    justify-content: center;
    flex-wrap: wrap;
  }
</style>