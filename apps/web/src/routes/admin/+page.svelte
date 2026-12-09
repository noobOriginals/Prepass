<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { api, ApiError, getToken, isSessionRedirectStarted } from '#lib/api';
  import { me } from '#lib/auth';
  import type {
    AdminPasswordResetResponse,
    AdminStats,
    AuditEvent,
    AuthUser,
    Page,
    RateLimitView,
    UserRole
  } from '#lib/types';

  const ROLES: UserRole[] = ['user', 'author', 'curator', 'moderator', 'admin'];

  let user = $state<AuthUser | null>(null);
  let unauthorized = $state(false);
  let stats = $state<AdminStats | null>(null);
  let rateLimits = $state<RateLimitView[]>([]);
  let users = $state<Page<AuthUser> | null>(null);
  let usersPage = $state(1);
  let usersRoleFilter = $state<UserRole | 'all'>('all');
  const usersPerPage = 20;
  let loading = $state(true);
  let error = $state<string | null>(null);
  let notice = $state<string | null>(null);

  // Rate limit editor state: one draft value per key.
  let rateLimitDrafts = $state<Record<string, string>>({});
  let rateLimitBusyKey = $state<string | null>(null);

  // Role editor state (per row).
  let roleDrafts = $state<Record<string, UserRole>>({});
  let roleBusyId = $state<string | null>(null);

  // Audit trail state.
  let auditEvents = $state<Page<AuditEvent> | null>(null);
  let auditPage = $state(1);
  let auditActionFilter = $state('');
  const auditPerPage = 20;

  // Admin password-reset modal state.
  let resetTarget = $state<AuthUser | null>(null);
  let resetPhase = $state<'confirm' | 'done'>('confirm');
  let resetResult = $state<AdminPasswordResetResponse | null>(null);
  let resetBusy = $state(false);
  let resetCopied = $state(false);

  const isAdmin = $derived(!!user && user.role === 'admin');
  const isModerator = $derived(!!user && user.role === 'moderator');

  /// Friendly label for a rate-limit key (unknown keys show as-is).
  const RATE_LIMIT_LABELS: Record<string, string> = {
    submission_per_user_hour: 'Submissions per user per hour',
    statement_create_per_user_hour: 'Statement creations per user per hour',
    curation_submit_per_user_hour: 'Curation submissions per user per hour'
  };

  async function loadAll() {
    loading = true;
    error = null;
    try {
      const [statsRes, rateLimitRes, usersRes] = await Promise.all([
        api<AdminStats>('/admin/stats'),
        api<RateLimitView[]>('/admin/rate-limit'),
        loadUsers()
      ]);
      stats = statsRes;
      rateLimits = rateLimitRes;
      rateLimitDrafts = Object.fromEntries(rateLimitRes.map((r) => [r.key, String(r.value)]));
      users = usersRes;
      roleDrafts = Object.fromEntries(usersRes.items.map((u) => [u.id, u.role]));
      await loadAuditEvents();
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

  async function loadAuditEvents(): Promise<void> {
    const action = auditActionFilter.trim()
      ? `&action=${encodeURIComponent(auditActionFilter.trim())}`
      : '';
    auditEvents = await api<Page<AuditEvent>>(
      `/admin/audit-events?page=${auditPage}&per_page=${auditPerPage}${action}`
    );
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
      // A 401 already started the /login redirect in the api client — do
      // not race it with a client-side goto (would drop next/reason).
      if (!isSessionRedirectStarted()) goto('/login');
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

  async function saveRateLimit(entry: RateLimitView) {
    const value = Number(rateLimitDrafts[entry.key]);
    if (!Number.isInteger(value) || value < 1 || value > 1000) {
      error = 'Enter a whole number between 1 and 1000.';
      return;
    }
    rateLimitBusyKey = entry.key;
    error = null;
    notice = null;
    try {
      const updated = await api<RateLimitView>(`/admin/rate-limit/${entry.key}`, {
        method: 'PUT',
        body: { value }
      });
      rateLimits = rateLimits.map((r) => (r.key === updated.key ? updated : r));
      rateLimitDrafts = { ...rateLimitDrafts, [updated.key]: String(updated.value) };
      notice = `${RATE_LIMIT_LABELS[updated.key] ?? updated.key} set to ${updated.value}.`;
      await loadAuditEvents();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to update rate limit';
      rateLimitDrafts = { ...rateLimitDrafts, [entry.key]: String(entry.value) };
    } finally {
      rateLimitBusyKey = null;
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
      await loadAuditEvents();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to change role';
      roleDrafts = { ...roleDrafts, [target.id]: target.role };
    } finally {
      roleBusyId = null;
    }
  }

  // ---------------------------------------------------------------- password reset

  function openReset(target: AuthUser) {
    resetTarget = target;
    resetPhase = 'confirm';
    resetResult = null;
    resetCopied = false;
    error = null;
    notice = null;
  }

  function closeReset() {
    resetTarget = null;
    resetResult = null;
  }

  async function doReset() {
    if (!resetTarget) return;
    resetBusy = true;
    error = null;
    try {
      resetResult = await api<AdminPasswordResetResponse>(
        `/admin/users/${resetTarget.id}/reset-password`,
        { method: 'POST' }
      );
      resetPhase = 'done';
      notice = `Temporary password generated for ${resetTarget.handle} — their sessions are invalidated.`;
      await loadAuditEvents();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to reset password';
      closeReset();
    } finally {
      resetBusy = false;
    }
  }

  async function copyTempPassword() {
    if (!resetResult) return;
    try {
      await navigator.clipboard.writeText(resetResult.temp_password);
      resetCopied = true;
      setTimeout(() => (resetCopied = false), 2000);
    } catch {
      error = 'Clipboard unavailable — select and copy the password manually.';
    }
  }

  // ---------------------------------------------------------------- audit formatting

  const AUDIT_ACTION_LABELS: Record<string, string> = {
    role_changed: 'Role change',
    rate_limit_updated: 'Rate limit updated',
    admin_password_reset: 'Password reset (admin)',
    password_changed: 'Password changed'
  };

  function actionLabel(action: string): string {
    return AUDIT_ACTION_LABELS[action] ?? action.replace(/_/g, ' ');
  }

  function detailSummary(event: AuditEvent): string {
    const d = event.detail ?? {};
    switch (event.action) {
      case 'role_changed':
        return `${String(d.from ?? '?')} → ${String(d.to ?? '?')}`;
      case 'rate_limit_updated':
        return `${String(d.key ?? '?')}: ${String(d.old_value ?? '?')} → ${String(d.new_value ?? '?')}`;
      case 'admin_password_reset':
        return 'temporary password issued (shown once)';
      case 'password_changed':
        return String(d.method ?? 'changed');
      default: {
        const text = JSON.stringify(d);
        return text === '{}' || text === 'null' ? '—' : text;
      }
    }
  }

  function targetLabel(event: AuditEvent): string {
    if (!event.target_type) return '—';
    const id = event.target_id ? ` ${event.target_id.slice(0, 8)}…` : '';
    return `${event.target_type}${id}`;
  }

  function formatDuration(ms: number | null): string {
    if (ms === null) return '—';
    if (ms < 1000) return `${ms} ms`;
    if (ms < 60_000) return `${(ms / 1000).toFixed(1)} s`;
    return `${Math.round(ms / 60_000)} min`;
  }

  async function reloadAudit() {
    try {
      await loadAuditEvents();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load audit events';
    }
  }

  function goToAuditPage(n: number) {
    auditPage = n;
    reloadAudit();
  }

  function applyAuditFilter() {
    auditPage = 1;
    reloadAudit();
  }

  const usersTotalPages = $derived(users ? Math.max(1, Math.ceil(users.total / users.per_page)) : 1);
  const auditTotalPages = $derived(
    auditEvents ? Math.max(1, Math.ceil(auditEvents.total / auditEvents.per_page)) : 1
  );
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
    Jobs/submissions overview, rate limits (audited), role management, password resets, and the
    recent-activity trail.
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
          <h3>Processing</h3>
          <p class="big-number">{stats.processing_depth === null ? '—' : stats.processing_depth}</p>
          <p class="muted">{stats.processing_depth === null ? 'queue unreachable / unconfigured' : 'jobs claimed by workers'}</p>
        </div>
        <div class="card">
          <h3>Judge runs</h3>
          <p class="big-number">{stats.judge_runs.total}</p>
          <p class="muted">last 24h: {stats.judge_runs.last_24h} · avg {formatDuration(stats.judge_runs.avg_duration_ms)}</p>
        </div>
      </div>
    {/if}

    <h2>Rate limits</h2>
    {#if rateLimits.length === 0}
      <div class="card"><p class="muted">No rate-limit keys configured.</p></div>
    {:else}
      <div class="card" style="overflow-x: auto;">
        <table class="results-table">
          <thead>
            <tr>
              <th>limit</th>
              <th>value</th>
              <th>last changed</th>
              {#if isAdmin}<th></th>{/if}
            </tr>
          </thead>
          <tbody>
            {#each rateLimits as entry (entry.key)}
              <tr>
                <td>
                  <strong>{RATE_LIMIT_LABELS[entry.key] ?? entry.key}</strong>
                  <div class="muted" style="font-size: 0.78rem;">{entry.key}</div>
                </td>
                <td>
                  {#if isAdmin}
                    <span style="display:flex; gap: 6px; align-items: center;">
                      <input
                        type="number"
                        min="1"
                        max="1000"
                        bind:value={rateLimitDrafts[entry.key]}
                        disabled={rateLimitBusyKey === entry.key}
                        style="width: 90px;"
                        aria-label="{RATE_LIMIT_LABELS[entry.key] ?? entry.key} value"
                      />
                      <button
                        class="btn btn-sm"
                        type="button"
                        disabled={rateLimitBusyKey === entry.key}
                        onclick={() => saveRateLimit(entry)}
                      >
                        {rateLimitBusyKey === entry.key ? 'Saving…' : 'Save'}
                      </button>
                    </span>
                  {:else}
                    <strong>{entry.value}</strong>
                  {/if}
                </td>
                <td class="muted" style="font-size: 0.82rem;">
                  {#if entry.updated_by}
                    by {entry.updated_by.handle} · {new Date(entry.updated_at).toLocaleString()}
                  {:else}
                    never changed since the default
                  {/if}
                </td>
                {#if isAdmin}<td></td>{/if}
              </tr>
            {/each}
          </tbody>
        </table>
        <p class="muted" style="margin: 10px 0 0; font-size: 0.8rem;">
          Per-user per-hour budgets enforced on write endpoints; every edit is audited (docs/PLAN.md
          §1 decision 11/17). Changes take effect on the next request.
        </p>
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
            <tr><th>handle</th><th>email</th><th>role</th><th>joined</th>{#if isAdmin}<th>password</th>{/if}</tr>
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
                {#if isAdmin}
                  <td>
                    {#if u.id !== (user?.id ?? '')}
                      <button class="btn secondary btn-sm" type="button" onclick={() => openReset(u)}>
                        Reset password
                      </button>
                    {:else}
                      <span class="muted" style="font-size: 0.8rem;">—</span>
                    {/if}
                  </td>
                {/if}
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

    <h2>Recent activity</h2>
    <p class="muted" style="font-size: 0.85rem;">
      Privileged mutations: role changes, rate-limit edits, password resets.
    </p>
    <div style="display:flex; gap: 8px; align-items: center; flex-wrap: wrap; margin-bottom: 10px;">
      <label for="audit-action-filter" class="muted" style="font-size: 0.85rem;">Filter by action</label>
      <input
        id="audit-action-filter"
        type="text"
        placeholder="e.g. role_changed"
        bind:value={auditActionFilter}
        onkeydown={(e) => { if (e.key === 'Enter') { e.preventDefault(); applyAuditFilter(); } }}
        style="max-width: 220px;"
      />
      <button class="btn secondary btn-sm" type="button" onclick={applyAuditFilter}>Apply</button>
    </div>

    {#if auditEvents && auditEvents.items.length === 0}
      <div class="card"><p class="muted">No audit events{auditActionFilter ? ' match this filter' : ' yet'}.</p></div>
    {:else if auditEvents}
      <div class="card" style="overflow-x: auto;">
        <table class="results-table">
          <thead>
            <tr><th>time</th><th>actor</th><th>action</th><th>target</th><th>detail</th></tr>
          </thead>
          <tbody>
            {#each auditEvents.items as event (event.id)}
              <tr>
                <td class="muted" style="font-size: 0.82rem; white-space: nowrap;">
                  {new Date(event.created_at).toLocaleString()}
                </td>
                <td>{event.actor_handle ?? 'system'}</td>
                <td><span class="badge status">{actionLabel(event.action)}</span></td>
                <td class="muted" style="font-size: 0.82rem;">{targetLabel(event)}</td>
                <td class="muted" style="font-size: 0.82rem;">{detailSummary(event)}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>

      {#if auditTotalPages > 1}
        <div class="pagination">
          <button class="btn secondary btn-sm" onclick={() => goToAuditPage(auditPage - 1)} disabled={auditPage <= 1}>Previous</button>
          <span class="muted">Page {auditEvents.page} of {auditTotalPages}</span>
          <button class="btn secondary btn-sm" onclick={() => goToAuditPage(auditPage + 1)} disabled={auditPage >= auditTotalPages}>Next</button>
        </div>
      {/if}
    {/if}
  {/if}

  {#if resetTarget}
    <div
      class="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label="Reset password for {resetTarget.handle}"
      tabindex="-1"
      onclick={(e) => {
        if (e.target === e.currentTarget && !resetBusy) closeReset();
      }}
      onkeydown={(e) => {
        if (e.key === 'Escape' && !resetBusy) closeReset();
      }}
    >
      <div class="card modal-card" style="max-width: 480px;">
        {#if resetPhase === 'confirm'}
          <h3>Reset password for {resetTarget.handle}?</h3>
          <p class="muted">
            A strong one-time temporary password will be generated server-side and shown once.
            All of {resetTarget.handle}'s current sessions are invalidated immediately — they must
            sign in with the temporary password and should change it right away.
          </p>
          <div style="display:flex; gap: 8px; justify-content: flex-end; margin-top: 14px;">
            <button class="btn secondary" type="button" onclick={closeReset} disabled={resetBusy}>Cancel</button>
            <button class="btn" type="button" onclick={doReset} disabled={resetBusy}>
              {resetBusy ? 'Generating…' : 'Generate temporary password'}
            </button>
          </div>
        {:else if resetResult}
          <h3>Temporary password for {resetTarget.handle}</h3>
          <p class="muted" style="font-size: 0.85rem;">
            Shown <strong>once</strong> — only its Argon2id hash is stored; it is never kept in
            plaintext and never written to the audit log. Copy it now: closing this dialog loses it.
          </p>
          <div style="display:flex; gap: 8px; align-items: center; margin: 12px 0;">
            <code
              style="flex: 1; padding: 10px 12px; border: 1px solid var(--color-border); border-radius: var(--radius-xl);
                     font-size: 1rem; word-break: break-all; background: var(--color-subtle-bg); color: var(--color-text);"
            >{resetResult.temp_password}</code>
            <button class="btn secondary btn-sm" type="button" onclick={copyTempPassword}>
              {resetCopied ? 'Copied ✓' : 'Copy'}
            </button>
          </div>
          <div style="display:flex; justify-content: flex-end;">
            <button class="btn" type="button" onclick={closeReset}>Done</button>
          </div>
        {/if}
      </div>
    </div>
  {/if}
{/if}