<script lang="ts">
  // Global leaderboard page (Phase 29) — the public global board: the sum
  // of per-statement bests (the formula is documented below AND in the
  // API handler's docs). PUBLIC surface (nav link, no auth) — anonymous
  // callers read the board and get the sign-in prompt for "your rank".
  //
  // The per-statement boards live on the statement pages
  // (StatementLeaderboard); this page is the cross-statement ranking.
  //
  // Opt-out (server-side): opted-out users never ride the public rows —
  // the API's self/admin exceptions mean the opted-out CALLER still sees
  // their own standing (the strip below + the explanatory note).
  //
  // Kit + tokens + both themes; the table scrolls horizontally on narrow
  // screens (the wrapper) — no page-level overflow.
  import { onMount } from 'svelte';
  import { api, ApiError, getToken } from '#lib/api';
  import { Alert, Badge, Button, Card, EmptyState, Table, type TableColumn, type Tone } from '#lib/components/ui';
  import type { GlobalLeaderboardResponse, UserRole } from '#lib/types';

  let board = $state<GlobalLeaderboardResponse | null>(null);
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
      // Best-effort auth: the stored token rides when present; the board
      // itself is public (anonymous callers get `you: null`).
      board = await api<GlobalLeaderboardResponse>('/leaderboards');
    } catch (e) {
      error = e instanceof ApiError ? e.message : 'Failed to load the leaderboard';
    } finally {
      loading = false;
    }
  }

  const columns: TableColumn[] = [
    { key: 'rank', label: '#' },
    { key: 'handle', label: 'User' },
    { key: 'total', label: 'Total', align: 'right' },
    { key: 'statements_scored', label: 'Statements', align: 'right' }
  ];

  function fmtScore(value: number): string {
    return `${value.toFixed(1)}%`;
  }

  const signedIn = $derived(getToken() !== null);
</script>

<svelte:head><title>Leaderboards — Prepass</title></svelte:head>

<h1>Leaderboards</h1>
<p class="muted page-note">
  The global ranking is the <strong>sum of your best scores</strong> across the published,
  open statements you have scored. Per-statement boards live on each statement's page.
  Ranked by total — ties go to the earlier best.
</p>

{#if loading}
  <p class="muted" role="status">Loading…</p>
{:else if error}
  <Alert tone="danger">{error}</Alert>
{:else if board}
  <div class="board-card">
  <Card>
    {#if board.entries.length === 0}
      <EmptyState
        title="No rankings yet"
        message="Nobody has a scored run on a published statement yet — solve something and claim the first spot."
      >
        <Button href="/statements">Browse statements</Button>
      </EmptyState>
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
            <td class="num-cell">{fmtScore(row.total)}</td>
            <td class="num-cell">{row.statements_scored}</td>
          {/snippet}
        </Table>
      </div>
    {/if}

    <p class="muted board-meta">
      {board.participants} {board.participants === 1 ? 'user' : 'users'} on the board ·
      scores from unpublished or closed statements never count
    </p>

    {#if board.you}
      <div class="your-rank" class:opted-out={board.you.opted_out}>
        <strong>
          Your rank: #{board.you.rank} — total {fmtScore(board.you.total)}
        </strong>
        <span class="muted">across {board.you.statements_scored}
          {board.you.statements_scored === 1 ? 'statement' : 'statements'}</span>
      </div>
      {#if board.you.opted_out}
        <Alert tone="info" title="You're opted out of public leaderboards">
          Only you can see this row — other users don't see your handle or scores on public
          boards. Manage this on your <a href="/account">account page</a>.
        </Alert>
      {/if}
    {:else if signedIn}
      <p class="muted your-rank">
        You don't have a scored run on a published statement yet —
        <a href="/statements">solve something</a> to get on the board.
      </p>
    {:else}
      <p class="muted your-rank">
        <a href="/login?mode=login">Sign in</a> to see your rank.
      </p>
    {/if}
  </Card>
  </div>
{/if}

<style>
  /* Token-driven; both themes come from the design tokens (app.css). The
     table wrapper scrolls horizontally on narrow screens instead of
     overflowing the page (Phase 14 mobile patterns). */
  .page-note {
    margin: 0 0 var(--space-4);
    max-width: 70ch;
  }
  .board-card {
    margin-top: var(--space-3);
  }
  .board-scroll {
    overflow-x: auto;
  }
  .board-user {
    font-weight: 600;
    text-decoration: none;
    margin-right: var(--space-2);
  }
  /* Custom-cell snippets render in THIS page's scope — the alignment
     class is local (the submissions page's `.score-cell` pattern). */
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