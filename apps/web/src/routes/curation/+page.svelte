<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { api, ApiError, getToken, isSessionRedirectStarted } from '#lib/api';
  import { me } from '#lib/auth';
  import type { AuthUser, CurationDecision, CurationRequest, Page } from '#lib/types';
  import {
    Alert,
    Badge,
    Card,
    EmptyState,
    Pagination,
    Skeleton,
    Tabs,
    type TabItem,
    type Tone
  } from '#lib/components/ui';

  const FILTERS: TabItem[] = [
    { id: 'pending', label: 'Pending' },
    { id: 'approved', label: 'Approved' },
    { id: 'rejected', label: 'Rejected' },
    { id: 'all', label: 'All' }
  ];

  let user = $state<AuthUser | null>(null);
  let unauthorized = $state(false);
  // Tabs binds a plain string; `filter` is the narrowed view.
  let tab = $state('pending');
  const filter = $derived(tab as CurationDecision | 'all');

  let pageData = $state<Page<CurationRequest> | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let pageNum = $state(1);
  const perPage = 20;

  const isCurator = (u: AuthUser | null) => !!u && (u.role === 'curator' || u.role === 'admin');

  async function load() {
    loading = true;
    error = null;
    try {
      pageData = await api<Page<CurationRequest>>(
        `/curation/requests?decision=${filter}&page=${pageNum}&per_page=${perPage}`
      );
    } catch (e) {
      if (e instanceof ApiError && e.status === 403) {
        unauthorized = true;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load curation requests';
      }
    } finally {
      loading = false;
    }
  }

  onMount(async () => {
    if (!getToken()) {
      goto('/login');
      return;
    }
    try {
      user = await me();
      if (!isCurator(user)) {
        unauthorized = true;
        loading = false;
        return;
      }
      await load();
    } catch {
      // A 401 already started the /login redirect in the api client — do
      // not race it with a client-side goto (would drop next/reason).
      if (!isSessionRedirectStarted()) goto('/login');
    }
  });

  function onTabChange(): void {
    pageNum = 1;
    load();
  }

  function goToPage(n: number) {
    pageNum = n;
    load();
  }

  const totalPages = $derived(pageData ? Math.max(1, Math.ceil(pageData.total / pageData.per_page)) : 1);

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }

  function autoCheckLabel(passed: boolean | null): string {
    if (passed === null) return 'auto-check running';
    return passed ? 'auto-check passed' : 'auto-check failed';
  }

  function decisionTone(decision: CurationDecision): Tone {
    return decision === 'pending' ? 'info' : decision === 'approved' ? 'success' : 'danger';
  }
</script>

<svelte:head><title>Curation review — Prepass</title></svelte:head>

{#if unauthorized}
  <h1>Curation review</h1>
  <Card>
    <h3>Not authorized</h3>
    <p class="muted">Only curators and admins can review curation requests.</p>
    <p><a href="/statements">Back to browse</a></p>
  </Card>
{:else}
  <h1>Curation review</h1>
  <p class="muted">
    User-created statements awaiting a curator's verdict. Approve to move one to the Curated
    category — the author remains the original uploader. Reject with a note for the author.
  </p>

  <Tabs tabs={FILTERS} bind:value={tab} onchange={onTabChange} ariaLabel="Curation request filters" />

  {#if error}
    <Alert tone="danger">{error}</Alert>
  {/if}

  {#if loading}
    <p class="sr-only" role="status">Loading…</p>
    <div class="card-list" aria-hidden="true">
      {#each [0, 1, 2] as i (i)}
        <div class="skel-card">
          <Skeleton width="50%" height="18px" />
          <Skeleton width="80%" height="12px" />
        </div>
      {/each}
    </div>
  {:else if !pageData || pageData.items.length === 0}
    <EmptyState
      title="Nothing here"
      message={`No {filter === 'all' ? 'curation' : filter} requests right now.`}
    />
  {:else}
    <div class="card-list">
      {#each pageData.items as req (req.id)}
        <a class="card-link" href={`/curation/${req.id}`}>
          <Card>
            <div class="req-head">
              <div>
                <h3>{req.statement_title}</h3>
                <p class="muted req-meta">
                  by {req.submitter_handle} · submitted {formatDate(req.created_at)}
                </p>
              </div>
              <Badge tone={decisionTone(req.decision)}>{req.decision}</Badge>
            </div>
            <p class="muted req-check">
              {autoCheckLabel(req.reference_solution_passed)}
              {#if req.reviewer_handle}· reviewed by {req.reviewer_handle}{/if}
            </p>
          </Card>
        </a>
      {/each}
    </div>

    <Pagination bind:page={pageNum} pageCount={totalPages} onchange={goToPage} label="Curation request pages" />
  {/if}
{/if}

<style>
  .skel-card {
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    padding: var(--space-4) var(--space-5);
    display: grid;
    gap: var(--space-2);
    justify-items: start;
  }
  .req-head {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .req-head h3 {
    margin: 0;
  }
  .req-meta {
    margin: 6px 0 0;
    font-size: 0.85rem;
  }
  .req-check {
    margin: var(--space-2) 0 0;
    font-size: 0.8rem;
  }
</style>