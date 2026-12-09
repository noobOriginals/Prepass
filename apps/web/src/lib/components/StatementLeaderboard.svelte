<script lang="ts">
  // StatementLeaderboard (Phase 29) — the per-statement leaderboard card on
  // the statement page. A NEW component (the Phase 27 DiscussionThread
  // pattern): the board is a self-contained public surface with its own
  // fetch + empty/error states.
  //
  // What it renders (the API contract is pinned by apps/api/tests/
  // phase29.rs):
  //   * the top N by BEST score (kit Table: rank / user / best / latest /
  //     best-achieved date) — the opt-out rule is SERVER-SIDE (opted-out
  //     users never ride the public rows; the API documents the
  //     self/admin exceptions), so the component just renders what it
  //     gets;
  //   * the caller's "your rank" strip from the `you` object — present for
  //     authenticated callers with a score, EVEN WHEN OPTED OUT (the self
  //     view: their own data) or outside the top N. The caller's row is
  //     highlighted in the table when they ARE on it (`is_you`).
  //   * anonymous callers (or the unscored): the sign-in prompt / a
  //     "score to get on the board" hint (`you` is null in both cases —
  //     getToken() tells them apart client-side).
  //   * the opted-out caller sees an explanatory note (their row is hidden
  //     from others; the setting lives on /account).
  //   * EmptyState when nobody has scored yet.
  //
  // Role badges: only NON-`user` roles render a badge (the rows stay
  // compact; the tone mapping mirrors the profile page's documented one).
  // Handles link to the public profile (/u/{handle}).
  //
  // Kit + tokens + both themes; the table scrolls horizontally on narrow
  // screens (the wrapper) — no page-level overflow.
  import { onMount } from 'svelte';
  import { api, ApiError, getToken } from '#lib/api';
  import { Alert, Badge, EmptyState, Table, type TableColumn, type Tone } from '#lib/components/ui';
  import type { StatementLeaderboardResponse, UserRole } from '#lib/types';

  let { slug }: { slug: string } = $props();

  let board = $state<StatementLeaderboardResponse | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);

  // Role badge tones (the profile page's documented mapping — staff roles
  // get the louder tones; plain users render no badge here at all).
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

  onMount(load);

  async function load(): Promise<void> {
    loading = true;
    error = null;
    try {
      // Best-effort auth: the API attaches the stored token when present;
      // a public board never 401s (anonymous callers simply get `you: null`).
      board = await api<StatementLeaderboardResponse>(`/statements/${slug}/leaderboard`);
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        // Closed statement viewed by a non-owner (stale page state) or a
        // vanished statement — the board simply does not render.
        board = null;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load the leaderboard';
      }
    } finally {
      loading = false;
    }
  }

  const columns: TableColumn[] = [
    { key: 'rank', label: '#' },
    { key: 'handle', label: 'User' },
    { key: 'best_score', label: 'Best', align: 'right' },
    { key: 'latest_score', label: 'Latest', align: 'right' },
    { key: 'best_achieved_at', label: 'Best achieved' }
  ];

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }

  function fmtScore(value: number): string {
    return `${value.toFixed(1)}%`;
  }

  const signedIn = $derived(getToken() !== null);
</script>

{#if loading}
  <p class="muted" role="status">Loading…</p>
{:else if error}
  <Alert tone="danger">{error}</Alert>
{:else if board}
  {#if board.entries.length === 0}
    <EmptyState
      title="No scores yet"
      message="Nobody has scored this statement yet — be the first to put a run on the board."
    />
  {:else}
    <div class="board-scroll">
      <Table
        columns={columns}
        rows={board.entries}
        rowKey={(row) => String(row.rank)}
        rowClass={(row) => (row.is_you ? 'row-you' : '')}
      >
        {#snippet cell(row)}
          <td>{row.rank}</td>
          <td>
            <a class="board-user" href={`/u/${row.handle}`}>{row.handle}</a>
            {#if row.role !== 'user'}
              <Badge tone={roleTone(row.role)}>{row.role}</Badge>
            {/if}
          </td>
          <td class="num-cell">{fmtScore(row.best_score)}</td>
          <td class="num-cell">{fmtScore(row.latest_score)}</td>
          <td>{formatDate(row.best_achieved_at)}</td>
        {/snippet}
      </Table>
    </div>
  {/if}

  <p class="muted board-meta">
    {board.participants} {board.participants === 1 ? 'participant' : 'participants'} ·
    ranked by best score (earliest achievement wins ties)
  </p>

  {#if board.you}
    <div class="your-rank" class:opted-out={board.you.opted_out}>
      <strong>
        Your rank: #{board.you.rank} — best {fmtScore(board.you.best_score)}
      </strong>
      <span class="muted">(latest {fmtScore(board.you.latest_score)})</span>
    </div>
    {#if board.you.opted_out}
      <Alert tone="info" title="You're opted out of public leaderboards">
        Only you can see this row — other users don't see your handle or scores on public
        boards. Manage this on your <a href="/account">account page</a>.
      </Alert>
    {/if}
  {:else if signedIn}
    <p class="muted your-rank">You haven't scored yet — submit a solution to get on the board.</p>
  {:else}
    <p class="muted your-rank">
      <a href="/login?mode=login">Sign in</a> to see your rank.
    </p>
  {/if}
{/if}

<style>
  /* Token-driven; both themes come from the design tokens (app.css). The
     table wrapper scrolls horizontally on narrow screens instead of
     overflowing the page (Phase 14 mobile patterns). */
  .board-scroll {
    overflow-x: auto;
  }
  .board-user {
    font-weight: 600;
    text-decoration: none;
    margin-right: var(--space-2);
  }
  /* Custom-cell snippets render in THIS component's scope — the alignment
     class is local (the submissions page's `.score-cell` pattern), not the
     kit's scoped `pp-table__right`. */
  .num-cell {
    text-align: right;
    white-space: nowrap;
  }
  .board-meta {
    margin: var(--space-2) 0 0;
    font-size: var(--text-xs);
  }
  .your-rank {
    margin-top: var(--space-3);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--color-accent);
    border-radius: var(--radius-md);
    background: var(--color-accent-soft);
    display: flex;
    gap: var(--space-2);
    align-items: baseline;
    flex-wrap: wrap;
  }
  .your-rank.opted-out {
    border-color: var(--color-border);
    background: var(--color-subtle-bg);
  }
  :global(tr.row-you) td {
    background: var(--color-accent-soft);
  }
</style>