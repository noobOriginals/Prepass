<script lang="ts">
  // SvelteKit error page (Phase 14; status wiring fixed in Phase 15). Unknown
  // routes hit the adapter-static SPA fallback (the API serves index.html for
  // unmatched non-API paths — apps/api/src/lib.rs fallback_service), the client
  // router cannot match them, and this page renders with status 404. Real render
  // errors surface here with their status/message too (500 etc.).
  import { page } from '$app/state';
  import { Button } from '#lib/components/ui';

  // Read the status/error from the page store, NOT from props: SvelteKit 3.5's
  // client runtime (src/runtime/components/root.svelte) passes only
  // {data, form, params, error} to route components — there is no `status`
  // prop — so a `status` prop is always undefined and the 404 branch below was
  // dead (Phase 15 E2E finding). $page.status/$page.error carry the handled
  // error's status + message (e.g. 404 "Not Found" for unknown routes).
  const notFound = $derived(page.status === 404);
  const message = $derived(
    notFound
      ? "That page doesn't exist — it may have been moved, or the link is wrong."
      : page.error?.message || 'An unexpected error occurred while rendering this page.'
  );
</script>

<svelte:head>
  <title>{notFound ? 'Not found' : 'Something went wrong'} — Prepass</title>
</svelte:head>

<div class="error-page">
  <p class="error-page__status" aria-hidden="true">{page.status || 'Error'}</p>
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