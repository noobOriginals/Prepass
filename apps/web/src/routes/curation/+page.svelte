<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { api, ApiError, getToken, isSessionRedirectStarted } from '#lib/api';
  import { me } from '#lib/auth';
  import type { AuthUser, CurationDecision, CurationRequest, Page } from '#lib/types';

  const FILTERS: { value: CurationDecision | 'all'; label: string }[] = [
    { value: 'pending', label: 'Pending' },
    { value: 'approved', label: 'Approved' },
    { value: 'rejected', label: 'Rejected' },
    { value: 'all', label: 'All' }
  ];

  let user = $state<AuthUser | null>(null);
  let unauthorized = $state(false);
  let filter = $state<CurationDecision | 'all'>('pending');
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

  function setFilter(f: CurationDecision | 'all') {
    filter = f;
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
</script>

<svelte:head><title>Curation review — Prepass</title></svelte:head>

{#if unauthorized}
  <h1>Curation review</h1>
  <div class="card">
    <h3>Not authorized</h3>
    <p class="muted">Only curators and admins can review curation requests.</p>
    <p><a href="/statements">Back to browse</a></p>
  </div>
{:else}
  <h1>Curation review</h1>
  <p class="muted">
    User-created statements awaiting a curator's verdict. Approve to move one to the Curated
    category — the author remains the original uploader. Reject with a note for the author.
  </p>

  <div class="tabs">
    {#each FILTERS as tab (tab.value)}
      <button class:active={filter === tab.value} type="button" onclick={() => setFilter(tab.value)}>
        {tab.label}
      </button>
    {/each}
  </div>

  {#if error}
    <div class="error-box">{error}</div>
  {/if}

  {#if loading}
    <p class="muted">Loading…</p>
  {:else if !pageData || pageData.items.length === 0}
    <div class="card">
      <h3>Nothing here</h3>
      <p class="muted">No {filter === 'all' ? 'curation' : filter} requests right now.</p>
    </div>
  {:else}
    <div class="cards">
      {#each pageData.items as req (req.id)}
        <a class="card" href={`/curation/${req.id}`} style="display:block; text-decoration:none; color:inherit;">
          <div style="display:flex; justify-content: space-between; align-items:flex-start; gap: 12px; flex-wrap: wrap;">
            <div>
              <h3 style="margin:0;">{req.statement_title}</h3>
              <p class="muted" style="margin: 6px 0 0; font-size: 0.85rem;">
                by {req.submitter_handle} · submitted {formatDate(req.created_at)}
              </p>
            </div>
            <span class="badge {req.decision === 'pending' ? 'pending' : req.decision}">
              {req.decision}
            </span>
          </div>
          <p class="muted" style="margin: 8px 0 0; font-size: 0.8rem;">
            {autoCheckLabel(req.reference_solution_passed)}
            {#if req.reviewer_handle}· reviewed by {req.reviewer_handle}{/if}
          </p>
        </a>
      {/each}
    </div>

    {#if totalPages > 1}
      <div class="pagination">
        <button class="btn secondary btn-sm" onclick={() => goToPage(pageNum - 1)} disabled={pageNum <= 1}>Previous</button>
        <span class="muted">Page {pageData.page} of {totalPages}</span>
        <button class="btn secondary btn-sm" onclick={() => goToPage(pageNum + 1)} disabled={pageNum >= totalPages}>Next</button>
      </div>
    {/if}
  {/if}
{/if}
