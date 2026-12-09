<script lang="ts">
  // Phase 25: the PUBLIC user profile (/u/{handle}) — reached from every
  // author link (browse cards, statement page, results, curation review).
  // Public surface only (the API's leak-scan test pins the shape): handle,
  // role badge, joined date, reputation, contribution history (published +
  // open statements with their curation badge) and submission COUNTS.
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { api, ApiError } from '#lib/api';
  import { Alert, Badge, Card, EmptyState, Table, type TableColumn, type Tone } from '#lib/components/ui';
  import type { UserProfile, UserProfileStatement, UserRole } from '#lib/types';

  let handle = $derived(page.params.handle as string);

  let profile = $state<UserProfile | null>(null);
  let loading = $state(true);
  let notFound = $state(false);
  let error = $state<string | null>(null);

  onMount(async () => {
    loading = true;
    try {
      // Public endpoint — no token, no auth gating (the page renders for
      // anonymous visitors exactly like the browse/statement pages).
      profile = await api<UserProfile>(`/users/${encodeURIComponent(handle)}/profile`);
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        notFound = true;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load profile';
      }
    }
    loading = false;
  });

  // Role badge tones (documented mapping — the role is public information;
  // the profile renders it per the Phase 25 spec): staff roles get the
  // louder tones, plain users the quiet one.
  function roleTone(role: UserRole): Tone {
    switch (role) {
      case 'admin':
        return 'warning';
      case 'curator':
        return 'info';
      case 'moderator':
      case 'author':
        return 'accent';
      default:
        return 'neutral';
    }
  }

  // The curation badge the statement would show in browse (the Phase 25
  // scope decision: published statements only, with their browse badge).
  function curationLabel(category: string): string {
    return category === 'curated' ? 'Curator-verified' : 'Not curator-verified';
  }

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }

  const HISTORY_COLUMNS: TableColumn[] = [
    { key: 'title', label: 'Statement' },
    { key: 'curation', label: 'Curation' },
    { key: 'published', label: 'Published' }
  ];
</script>

<svelte:head>
  <title>{profile ? `${profile.handle} — Prepass` : 'Profile — Prepass'}</title>
</svelte:head>

{#if loading}
  <p class="muted" role="status">Loading…</p>
{:else if error}
  <Alert tone="danger">{error}</Alert>
{:else if notFound || !profile}
  <Card>
    <h1>Not found</h1>
    <p class="muted">
      No user with the handle “{handle}”. They may have changed it, or the link is wrong.
      <a href="/statements">Browse all statements</a>.
    </p>
  </Card>
{:else}
  <div class="profile-head">
    <div>
      <h1>{profile.handle}</h1>
      <div class="profile-badges">
        <Badge tone={roleTone(profile.role)}>{profile.role}</Badge>
        <Badge tone="accent">Reputation {profile.reputation}</Badge>
      </div>
      <p class="muted profile-joined">Joined {formatDate(profile.joined_at)}</p>
    </div>
  </div>

  <p class="muted profile-subs">
    {profile.submissions.total} submission{profile.submissions.total === 1 ? '' : 's'} ·
    {profile.submissions.scored} scored
  </p>

  <h2>Contribution history</h2>
  {#if profile.statements.length === 0}
    <EmptyState
      title="No published statements yet"
      message="Statements this user publishes will appear here."
    />
  {:else}
    <Card padded={false}>
      <div class="table-scroll">
        <Table
          columns={HISTORY_COLUMNS}
          rows={profile.statements}
          rowKey={(s: UserProfileStatement) => s.slug}
        >
          {#snippet cell(stmt: UserProfileStatement)}
            <td>
              <a href={`/statements/${stmt.slug}`}>{stmt.title}</a>
            </td>
            <td>
              <Badge tone={stmt.category === 'curated' ? 'success' : 'warning'}>
                {curationLabel(stmt.category)}
              </Badge>
            </td>
            <td class="muted">{formatDate(stmt.created_at)}</td>
          {/snippet}
        </Table>
      </div>
    </Card>
    <p class="muted history-note">
      Published statements only — drafts are private and taken-down statements stay hidden.
    </p>
  {/if}
{/if}

<style>
  .profile-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-3);
    flex-wrap: wrap;
  }
  .profile-head h1 {
    margin: 0 0 var(--space-2);
    word-break: break-all;
  }
  .profile-badges {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
  .profile-joined {
    margin: var(--space-2) 0 0;
  }
  .profile-subs {
    margin: var(--space-3) 0 0;
  }
  h2 {
    margin: var(--space-5) 0 var(--space-3);
  }
  .history-note {
    margin-top: var(--space-2);
    font-size: 0.85rem;
  }
</style>