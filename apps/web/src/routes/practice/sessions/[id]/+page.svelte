<script lang="ts">
  // Practice session detail (Phase 30) — the canonical view of ONE session
  // in any state: active (problems + progress + End/Abandon), summarized
  // (the stored summary: per-problem bests, elapsed, totals), abandoned
  // (the record without a summary). The /practice hub links here; the
  // history rows link here.
  //
  // Route convention: onMount fetch (no load functions — the repo's
  // pattern). Owner-only: the API 404s strangers (existence hidden) — the
  // page renders that as the not-found card.
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { page } from '$app/state';
  import { api, ApiError, getToken } from '#lib/api';
  import PracticeSessionCard from '#lib/components/PracticeSessionCard.svelte';
  import type { PracticeSessionDetail } from '#lib/types';
  import { Alert, Button, Card, Skeleton } from '#lib/components/ui';

  let id = $derived(page.params.id as string);
  let session = $state<PracticeSessionDetail | null>(null);
  let loading = $state(true);
  let notFound = $state(false);
  let error = $state<string | null>(null);
  let actionError = $state<string | null>(null);
  let actionBusy = $state(false);

  onMount(async () => {
    if (!getToken()) {
      const { pathname, search } = window.location;
      goto(`/login?next=${encodeURIComponent(pathname + search)}`);
      return;
    }
    await load();
  });

  async function load(): Promise<void> {
    loading = true;
    error = null;
    try {
      session = await api<PracticeSessionDetail>(`/practice/sessions/${id}`);
      notFound = false;
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        notFound = true;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load the session';
      }
    } finally {
      loading = false;
    }
  }

  async function endSession(): Promise<void> {
    if (!session || actionBusy) return;
    actionBusy = true;
    actionError = null;
    try {
      session = await api<PracticeSessionDetail>(
        `/practice/sessions/${session.id}/end`,
        { method: 'POST' }
      );
    } catch (e) {
      actionError = e instanceof Error ? e.message : 'Failed to end the session';
      await load();
    } finally {
      actionBusy = false;
    }
  }

  async function abandonSession(): Promise<void> {
    if (!session || actionBusy) return;
    actionBusy = true;
    actionError = null;
    try {
      session = await api<PracticeSessionDetail>(
        `/practice/sessions/${session.id}/abandon`,
        { method: 'POST' }
      );
    } catch (e) {
      actionError = e instanceof Error ? e.message : 'Failed to abandon the session';
      await load();
    } finally {
      actionBusy = false;
    }
  }
</script>

<svelte:head><title>Practice session — Prepass</title></svelte:head>

<p class="back-link"><a href="/practice" class="muted">← Practice</a></p>

{#if loading}
  <Card><Skeleton /></Card>
{:else if notFound || !session}
  <Card>
    <h1>Not found</h1>
    <p class="muted">
      This practice session doesn't exist, or it isn't yours.
      <a href="/practice">Back to practice</a>.
    </p>
  </Card>
{:else if error}
  <Alert tone="danger">{error}</Alert>
{:else}
  {#if actionError}
    <Alert tone="danger">{actionError}</Alert>
  {/if}
  <PracticeSessionCard
    session={session}
    busy={actionBusy}
    onEnd={endSession}
    onAbandon={abandonSession}
  />
  {#if session.status !== 'active'}
    <div class="after-actions">
      <Button variant="secondary" href="/practice">Back to practice</Button>
    </div>
  {/if}
{/if}

<style>
  .back-link {
    margin: 0 0 4px;
  }
  .after-actions {
    margin-top: var(--space-4);
  }
</style>
