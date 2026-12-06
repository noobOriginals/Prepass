<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { api, ApiError, getToken } from '#lib/api';
  import { me } from '#lib/auth';
  import type { AdminStats, AuthUser, Page, RateLimitView, UserRole } from '#lib/types';

  const ROLES: UserRole[] = ['user', 'author', 'curator', 'moderator', 'admin'];

  let user = $state<AuthUser | null>(null);
  let unauthorized = $state(false);
  let stats = $state<AdminStats | null>(null);
  let rateLimit = $state<RateLimitView | null>(null);
  let users = $state<Page<AuthUser> | null>(null);
  let usersPage = $state(1);
  let usersRoleFilter = $state<UserRole | 'all'>('all');
  const usersPerPage = 20;
  let loading = $state(true);
  let error = $state<string | null>(null);
  let notice = $state<string | null>(null);

  // Rate limit editor state.
  let rateLimitDraft = $state('');
  let rateLimitBusy = $state(false);

  // Role editor state (per row).
  let roleDrafts = $state<Record<string, UserRole>>({});
  let roleBusyId = $state<string | null>(null);

  const isAdmin = $derived(!!user && user.role === 'admin');
  const isModerator = $derived(!!user && user.role === 'moderator');

  async function loadAll() {
    loading = true;
    error = null;
    try {
      const [statsRes, rateLimitRes, usersRes] = await Promise.all([
        api<AdminStats>('/admin/stats'),
        api<RateLimitView>('/admin/rate-limit'),
        loadUsers()
      ]);
      stats = statsRes;
      rateLimit = rateLimitRes;
      rateLimitDraft = String(rateLimitRes.value);
      users = usersRes;
      roleDrafts = Object.fromEntries(usersRes.items.map((u) => [u.id, u.role]));
    } catch (e) {
      if (e instanceof ApiError && e.status === 403) {
        unauthorized = true;
      } else {
        error = e instanceof Error ? e.message : 'Failed to load admin data';
      }
    } finally {
      loading = false;
    }
  }

  async function loadUsers(): Promise<Page<AuthUser>> {
    const role = usersRoleFilter === 'all' ? '' : `&role=${usersRoleFilter}`;
    return api<Page<AuthUser>>(`/users?page=${usersPage}&per_page=${usersPerPage}${role}`);
  }

  onMount(async () => {
    if (!getToken()) {
      goto('/login');
      return;
    }
    try {
      user = await me();
      if (!isAdmin && !isModerator) {
        unauthorized = true;
        loading = false;
        return;
      }
      await loadAll();
    } catch {
      goto('/login');
    }
  });

  async function refreshUsers() {
    try {
      users = await loadUsers();
      roleDrafts = Object.fromEntries(users.items.map((u) => [u.id, u.role]));
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load users';
    }
  }

  function goToUsersPage(n: number) {
    usersPage = n;
    refreshUsers();
  }

  function setUsersRoleFilter(r: UserRole | 'all') {
    usersRoleFilter = r;
    usersPage = 1;
    refreshUsers();
  }

  async function saveRateLimit() {
    const value = Number(rateLimitDraft);
    if (!Number.isInteger(value) || value < 1 || value > 1000) {
      error = 'Enter a whole number between 1 and 1000.';
      return;
    }
    rateLimitBusy = true;
    error = null;
    notice = null;
    try {
      rateLimit = await api<RateLimitView>('/admin/rate-limit', {
        method: 'PUT',
        body: { value }
      });
      rateLimitDraft = String(rateLimit.value);
      notice = `Rate limit set to ${rateLimit.value} per user per hour.`;
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to update rate limit';
    } finally {
      rateLimitBusy = false;
    }
  }

  async function saveRole(target: AuthUser) {
    const role = roleDrafts[target.id];
    if (!role || role === target.role) return;
    roleBusyId = target.id;
    error = null;
    notice = null;
    try {
      const updated = await api<AuthUser>(`/admin/users/${target.id}/role`, {
        method: 'PATCH',
        body: { role }
      });
      users = users
        ? { ...users, items: users.items.map((u) => (u.id === target.id ? updated : u)) }
        : users;
      roleDrafts = { ...roleDrafts, [target.id]: updated.role };
      notice = `${target.handle} is now ${role}.`;
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to change role';
      roleDrafts = { ...roleDrafts, [target.id]: target.role };
    } finally {
      roleBusyId = null;
    }
  }

  function formatDuration(ms: number | null): string {
    if (ms === null) return '—';
    if (ms < 1000) return `${ms} ms`;
    if (ms < 60_000) return `${(ms / 1000).toFixed(1)} s`;
    return `${Math.round(ms / 60_000)} min`;
  }

  const usersTotalPages = $derived(users ? Math.max(1, Math.ceil(users.total / users.per_page)) : 1);
</script>

<svelte:head><title>Admin — Prepass</title></svelte:head>

{#if unauthorized}
  <h1>Admin</h1>
  <div class="card">
    <h3>Not authorized</h3>
    <p class="muted">Only admins and moderators can see this page.</p>
    <p><a href="/statements">Back to browse</a></p>
  </div>
{:else}
  <h1>Admin</h1>
  <p class="muted">
    Jobs/submissions overview, the global submission rate limit (audited), and role management.
    {#if isModerator}Read-only — admin-only actions are hidden.{/if}
  </p>

  {#if error}
    <div class="error-box">{error}</div>
  {/if}
  {#if notice}
    <div class="notice-box">{notice}</div>
  {/if}

  {#if loading}
    <p class="muted">Loading…</p>
  {:else}
    {#if stats}
      <h2>Overview</h2>
      <div class="admin-grid">
        <div class="card">
          <h3>Users</h3>
          <p class="big-number">{stats.users}</p>
        </div>
        <div class="card">
          <h3>Submissions</h3>
          <p class="big-number">{stats.submissions.total}</p>
          <p class="muted">
            {stats.submissions.scored} scored · {stats.submissions.failed} failed ·
            {stats.submissions.queued + stats.submissions.compiling + stats.submissions.running} in-flight
          </p>
        </div>
        <div class="card">
          <h3>Throughput</h3>
          <p class="big-number">{stats.submissions.last_hour}</p>
          <p class="muted">last hour · {stats.submissions.last_24h} in 24h · {stats.submissions.last_7d} in 7d</p>
        </div>
        <div class="card">
          <h3>Queue depth</h3>
          <p class="big-number">{stats.queue_depth === null ? '—' : stats.queue_depth}</p>
          <p class="muted">{stats.queue_depth === null ? 'queue unreachable / unconfigured' : 'jobs waiting'}</p>
        </div>
        <div class="card">
          <h3>Judge runs</h3>
          <p class="big-number">{stats.judge_runs.total}</p>
          <p class="muted">last 24h: {stats.judge_runs.last_24h} · avg {formatDuration(stats.judge_runs.avg_duration_ms)}</p>
        </div>
      </div>
    {/if}

    {#if rateLimit}
      <h2>Rate limit</h2>
      <div class="card">
        <p style="display:flex; justify-content: space-between; align-items: center; gap: 12px; flex-wrap: wrap; margin: 0 0 12px;">
          <span>
            <strong>{rateLimit.value}</strong> submissions / user / hour
          </span>
          <span class="muted" style="font-size: 0.82rem;">
            {#if rateLimit.updated_by}
              last set by {rateLimit.updated_by.handle} · {new Date(rateLimit.updated_at).toLocaleString()}
            {:else}
              never changed since the default
            {/if}
          </span>
        </p>
        {#if isAdmin}
          <form
            style="display:flex; gap: 8px; align-items: center; flex-wrap: wrap;"
            onsubmit={(e) => { e.preventDefault(); saveRateLimit(); }}
          >
            <label for="rate-limit-value">Submissions per user per hour</label>
            <input
              id="rate-limit-value"
              type="number"
              min="1"
              max="1000"
              bind:value={rateLimitDraft}
              style="width: 110px;"
            />
            <button class="btn btn-sm" type="submit" disabled={rateLimitBusy}>
              {rateLimitBusy ? 'Saving…' : 'Save'}
            </button>
          </form>
          <p class="muted" style="margin: 8px 0 0; font-size: 0.8rem;">
            Global, admin-configurable (docs/PLAN.md §1 decision 11/17). Changes take effect on the next submission.
          </p>
        {:else}
          <p class="muted" style="margin: 0; font-size: 0.82rem;">Read-only — admins can change this.</p>
        {/if}
      </div>
    {/if}

    <h2>Users</h2>
    <div class="tabs">
      {#each ['all', ...ROLES] as r (r)}
        <button class:active={usersRoleFilter === r} type="button" onclick={() => setUsersRoleFilter(r as UserRole | 'all')}>
          {r === 'all' ? 'All' : r}
        </button>
      {/each}
    </div>

    {#if users && users.items.length === 0}
      <div class="card"><p class="muted">No users match this filter.</p></div>
    {:else if users}
      <div class="card" style="overflow-x: auto;">
        <table class="results-table">
          <thead>
            <tr><th>handle</th><th>email</th><th>role</th><th>joined</th></tr>
          </thead>
          <tbody>
            {#each users.items as u (u.id)}
              <tr>
                <td>{u.handle}</td>
                <td class="muted">{u.email}</td>
                <td>
                  {#if isAdmin && u.id !== (user?.id ?? '')}
                    <select
                      bind:value={roleDrafts[u.id]}
                      disabled={roleBusyId === u.id}
                      onchange={() => saveRole(u)}
                    >
                      {#each ROLES as r (r)}
                        <option value={r}>{r}</option>
                      {/each}
                    </select>
                    {#if roleBusyId === u.id}
                      <span class="muted" style="font-size: 0.8rem;">saving…</span>
                    {/if}
                  {:else}
                    <span class="badge status">{u.role}</span>
                  {/if}
                </td>
                <td class="muted">{new Date(u.created_at).toLocaleDateString()}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>

      {#if usersTotalPages > 1}
        <div class="pagination">
          <button class="btn secondary btn-sm" onclick={() => goToUsersPage(usersPage - 1)} disabled={usersPage <= 1}>Previous</button>
          <span class="muted">Page {users.page} of {usersTotalPages}</span>
          <button class="btn secondary btn-sm" onclick={() => goToUsersPage(usersPage + 1)} disabled={usersPage >= usersTotalPages}>Next</button>
        </div>
      {/if}
    {/if}
  {/if}
{/if}
