<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { api, ApiError, getToken, isSessionRedirectStarted } from '#lib/api';
  import { me } from '#lib/auth';
  import {
    Alert,
    Badge,
    Button,
    Card,
    Input,
    Modal,
    Pagination,
    Select,
    Tabs,
    Table,
    Textarea,
    type TableColumn,
    type TabItem,
    type Tone
  } from '#lib/components/ui';
  import type {
    AdminPasswordResetResponse,
    AdminStatementSummary,
    AdminStats,
    AuditEvent,
    AuthUser,
    CommentReport,
    CommentReportStatus,
    Page,
    RateLimitView,
    UserRole
  } from '#lib/types';

  const ROLES: UserRole[] = ['user', 'author', 'curator', 'moderator', 'admin'];

  const ROLE_FILTER_TABS: TabItem[] = [
    { id: 'all', label: 'All' },
    ...ROLES.map((r) => ({ id: r, label: r }))
  ];

  const RATE_LIMIT_COLUMNS: TableColumn[] = [
    { key: 'limit', label: 'limit' },
    { key: 'value', label: 'value' },
    { key: 'changed', label: 'last changed' }
  ];

  const USERS_COLUMNS: TableColumn[] = [
    { key: 'handle', label: 'handle' },
    { key: 'email', label: 'email' },
    { key: 'role', label: 'role' },
    { key: 'joined', label: 'joined' },
    { key: 'password', label: 'password' }
  ];

  const AUDIT_COLUMNS: TableColumn[] = [
    { key: 'time', label: 'time' },
    { key: 'actor', label: 'actor' },
    { key: 'action', label: 'action' },
    { key: 'target', label: 'target' },
    { key: 'detail', label: 'detail' }
  ];

  const STATEMENTS_COLUMNS: TableColumn[] = [
    { key: 'title', label: 'title' },
    { key: 'status', label: 'status' },
    { key: 'author', label: 'author' },
    { key: 'subs', label: 'subs', align: 'right' },
    { key: 'closed', label: 'closed' },
    { key: 'actions', label: 'actions' }
  ];

  // Comment-report queue columns (Phase 27).
  const REPORT_COLUMNS: TableColumn[] = [
    { key: 'reporter', label: 'reporter' },
    { key: 'comment', label: 'reported comment' },
    { key: 'statement', label: 'statement' },
    { key: 'reason', label: 'reason' },
    { key: 'status', label: 'status' },
    { key: 'actions', label: 'actions' }
  ];

  // Status filter for the Statements tooling — the API's `status` param:
  // draft | published (published AND open) | closed (closed_at IS NOT NULL).
  const STMT_STATUS_FILTERS = [
    { value: 'all', label: 'All statuses' },
    { value: 'draft', label: 'Draft' },
    { value: 'published', label: 'Published' },
    { value: 'closed', label: 'Closed' }
  ];

  // Status filter for the comment-report queue (Phase 27) — the API's
  // `status` param (pending default | resolved | dismissed | all).
  const REPORT_STATUS_FILTERS = [
    { value: 'pending', label: 'Pending' },
    { value: 'resolved', label: 'Resolved' },
    { value: 'dismissed', label: 'Dismissed' },
    { value: 'all', label: 'All' }
  ];

  let user = $state<AuthUser | null>(null);
  let unauthorized = $state(false);
  let stats = $state<AdminStats | null>(null);
  let rateLimits = $state<RateLimitView[]>([]);
  let users = $state<Page<AuthUser> | null>(null);
  let usersPage = $state(1);
  // Tabs binds a plain string; the filter state stays a string too.
  let usersRoleTab = $state('all');
  const usersRoleFilter = $derived(usersRoleTab as UserRole | 'all');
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

  // Statements tooling state (Phase 18 — admin + moderator).
  let statements = $state<Page<AdminStatementSummary> | null>(null);
  let stmtPage = $state(1);
  const stmtPerPage = 20;
  // Input value vs applied value — the search applies on Enter/Apply.
  let stmtSearchInput = $state('');
  let stmtSearch = $state('');
  let stmtStatusFilter = $state('all');
  let stmtBusyId = $state<string | null>(null);

  // Close-statement modal state.
  let closeTarget = $state<AdminStatementSummary | null>(null);
  let closeOpen = $state(false);
  let closeReason = $state('');
  let closeBusy = $state(false);
  let closeError = $state<string | null>(null);

  // Comment-report queue state (Phase 27 — moderator + admin).
  let commentReports = $state<Page<CommentReport> | null>(null);
  let reportPage = $state(1);
  const reportPerPage = 20;
  let reportStatusFilter = $state<'pending' | 'resolved' | 'dismissed' | 'all'>('pending');
  let reportBusyId = $state<string | null>(null);

  // Admin password-reset modal state.
  let resetTarget = $state<AuthUser | null>(null);
  let resetOpen = $state(false);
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
    curation_submit_per_user_hour: 'Curation submissions per user per hour',
    // Phase 20: on-demand statement validation (migration 0009).
    statement_validate_per_user_hour: 'Statement validations per user per hour',
    // Phase 23: test-generator runs + stress tests (migration 0010).
    statement_generate_per_user_hour: 'Generator runs per user per hour',
    // Phase 24: curation comments (migration 0011).
    curation_comment_per_user_hour: 'Curation comments per user per hour',
    // Phase 27: discussion comments (migration 0014). The cooldown key's
    // VALUE is its WINDOW (seconds between comments); the daily key's VALUE
    // is its budget (comments per day).
    discussion_comment_cooldown_sec: 'Discussion comment cooldown (seconds)',
    discussion_comment_per_day: 'Discussion comments per user per day'
  };

  async function loadAll() {
    loading = true;
    error = null;
    try {
      // NOTE (scope-adjacent fix): the Statements + Comment-reports results
      // are now CAPTURED — before Phase 27, `loadStatements()` fired inside
      // this Promise.all but its result was discarded, so the Statements
      // table only populated after a filter/page interaction (reloadStatements).
      // The queue (and the table) must render on first visit. Both endpoints
      // are admin+moderator, so a moderator is never 403'd here.
      const [statsRes, rateLimitRes, usersRes, statementsRes, commentReportsRes] =
        await Promise.all([
          api<AdminStats>('/admin/stats'),
          api<RateLimitView[]>('/admin/rate-limit'),
          loadUsers(),
          // Phase 18: the statements tooling is admin + moderator.
          loadStatements(),
          // Phase 27: the comment-report queue is admin + moderator.
          loadCommentReports()
        ]);
      stats = statsRes;
      rateLimits = rateLimitRes;
      rateLimitDrafts = Object.fromEntries(rateLimitRes.map((r) => [r.key, String(r.value)]));
      users = usersRes;
      roleDrafts = Object.fromEntries(usersRes.items.map((u) => [u.id, u.role]));
      statements = statementsRes;
      commentReports = commentReportsRes;
      // The audit trail is admin-only — a moderator loading it would 403
      // and (via the catch below) lock them out of the whole page.
      if (isAdmin) {
        await loadAuditEvents();
      }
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

  function onUsersPageChange(n: number) {
    usersPage = n;
    refreshUsers();
  }

  function onUsersRoleChange(): void {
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
    resetOpen = true;
    error = null;
    notice = null;
  }

  function closeReset() {
    resetTarget = null;
    resetResult = null;
    resetOpen = false;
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
    password_changed: 'Password changed',
    statement_closed: 'Statement closed',
    statement_reopened: 'Statement reopened',
    comment_report_resolved: 'Comment report resolved',
    comment_report_dismissed: 'Comment report dismissed'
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
      case 'statement_closed':
        return String(d.reason ?? '?');
      case 'statement_reopened':
        return d.closed_reason ? `cleared: ${String(d.closed_reason)}` : '—';
      case 'comment_report_resolved':
      case 'comment_report_dismissed':
        return `comment ${String(d.comment_id ?? '?').slice(0, 8)}…`;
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

  function onAuditPageChange(n: number) {
    auditPage = n;
    reloadAudit();
  }

  function applyAuditFilter() {
    auditPage = 1;
    reloadAudit();
  }

  // ---------------------------------------------------------------- statements tooling (Phase 18)

  async function loadStatements(): Promise<Page<AdminStatementSummary>> {
    const params = new URLSearchParams({ page: String(stmtPage), per_page: String(stmtPerPage) });
    if (stmtSearch.trim()) params.set('q', stmtSearch.trim());
    if (stmtStatusFilter !== 'all') params.set('status', stmtStatusFilter);
    return api<Page<AdminStatementSummary>>(`/admin/statements?${params.toString()}`);
  }

  async function reloadStatements() {
    try {
      statements = await loadStatements();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load statements';
    }
  }

  function applyStmtFilter() {
    stmtSearch = stmtSearchInput;
    stmtPage = 1;
    reloadStatements();
  }

  function onStmtStatusFilterChange(): void {
    stmtPage = 1;
    reloadStatements();
  }

  function onStmtPageChange(n: number) {
    stmtPage = n;
    reloadStatements();
  }

  function openClose(target: AdminStatementSummary) {
    closeTarget = target;
    closeReason = '';
    closeError = null;
    closeOpen = true;
  }

  function closeCloseModal() {
    closeTarget = null;
    closeReason = '';
    closeError = null;
    closeOpen = false;
  }

  async function doClose() {
    if (!closeTarget || closeBusy) return;
    const reason = closeReason.trim();
    if (!reason) {
      closeError = 'A reason is required — it is the moderation record for the takedown.';
      return;
    }
    if (reason.length > 500) {
      closeError = 'Reason must be at most 500 characters.';
      return;
    }
    closeBusy = true;
    closeError = null;
    try {
      await api(`/admin/statements/${closeTarget.id}/close`, {
        method: 'POST',
        body: { reason }
      });
      notice = `Statement “${closeTarget.title}” closed.`;
      closeCloseModal();
      await Promise.all([reloadStatements(), isAdmin ? reloadAudit() : Promise.resolve()]);
    } catch (e) {
      closeError = e instanceof Error ? e.message : 'Failed to close the statement';
    } finally {
      closeBusy = false;
    }
  }

  async function reopen(target: AdminStatementSummary) {
    if (!confirm(`Reopen “${target.title}”? It returns to the public surface immediately.`)) {
      return;
    }
    stmtBusyId = target.id;
    error = null;
    notice = null;
    try {
      await api(`/admin/statements/${target.id}/reopen`, { method: 'POST' });
      notice = `Statement “${target.title}” reopened.`;
      await Promise.all([reloadStatements(), isAdmin ? reloadAudit() : Promise.resolve()]);
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to reopen the statement';
    } finally {
      stmtBusyId = null;
    }
  }

  function stmtStatusTone(row: AdminStatementSummary): Tone {
    if (row.closed_at) return 'warning';
    return row.status === 'published' ? 'success' : 'neutral';
  }

  function stmtStatusLabel(row: AdminStatementSummary): string {
    if (row.closed_at) return 'Closed';
    return row.status;
  }

  // ---------------------------------------------------------------- comment reports (Phase 27)

  async function loadCommentReports(): Promise<Page<CommentReport>> {
    const params = new URLSearchParams({
      page: String(reportPage),
      per_page: String(reportPerPage),
      status: reportStatusFilter
    });
    return api<Page<CommentReport>>(`/admin/comment-reports?${params.toString()}`);
  }

  async function reloadCommentReports() {
    try {
      commentReports = await loadCommentReports();
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to load comment reports';
    }
  }

  function onReportStatusFilterChange(): void {
    reportPage = 1;
    void reloadCommentReports();
  }

  function onReportPageChange(n: number) {
    reportPage = n;
    void reloadCommentReports();
  }

  /** Act on a pending report. `resolve` = UPHELD (the API soft-deletes the
   *  reported comment); `dismiss` = REJECTED (the comment stays). Resolve is
   *  destructive (it removes a comment) → a confirm; dismiss is not. Both are
   *  audited (the admin-only audit trail reloads for admins). */
  async function actionReport(target: CommentReport, action: 'resolve' | 'dismiss') {
    if (action === 'resolve') {
      const ok = confirm(
        'Resolve this report? The reported comment will be soft-deleted (it will show as "[deleted]").'
      );
      if (!ok) return;
    }
    reportBusyId = target.id;
    error = null;
    notice = null;
    try {
      await api(`/admin/comment-reports/${target.id}/resolve`, {
        method: 'POST',
        body: { action }
      });
      notice =
        action === 'resolve'
          ? `Report resolved — the comment by ${target.comment_author_handle} was removed.`
          : `Report dismissed — the comment by ${target.comment_author_handle} stays.`;
      await Promise.all([
        reloadCommentReports(),
        isAdmin ? reloadAudit() : Promise.resolve()
      ]);
    } catch (e) {
      error = e instanceof Error ? e.message : 'Failed to action the report';
    } finally {
      reportBusyId = null;
    }
  }

  function reportStatusTone(status: CommentReportStatus): Tone {
    switch (status) {
      case 'pending':
        return 'warning';
      case 'resolved':
        return 'success';
      case 'dismissed':
        return 'neutral';
    }
  }

  /** A short preview of the reported comment body (the queue shows enough to
   *  act on; the full thread lives on the statement page). Soft-deleted
   *  comments render "[deleted]" (the API retracted the body). */
  function commentPreview(body: string | null): string {
    if (body === null) return '[deleted]';
    const trimmed = body.trim();
    return trimmed.length > 120 ? `${trimmed.slice(0, 120)}…` : trimmed;
  }

  const usersTotalPages = $derived(users ? Math.max(1, Math.ceil(users.total / users.per_page)) : 1);
  const auditTotalPages = $derived(
    auditEvents ? Math.max(1, Math.ceil(auditEvents.total / auditEvents.per_page)) : 1
  );

  // Users table columns depend on the role (password actions are admin-only).
  const visibleUserColumns = $derived(
    isAdmin ? USERS_COLUMNS : USERS_COLUMNS.filter((c) => c.key !== 'password')
  );

  const stmtTotalPages = $derived(
    statements ? Math.max(1, Math.ceil(statements.total / statements.per_page)) : 1
  );

  const reportTotalPages = $derived(
    commentReports ? Math.max(1, Math.ceil(commentReports.total / commentReports.per_page)) : 1
  );
</script>

<svelte:head><title>Admin — Prepass</title></svelte:head>

{#if unauthorized}
  <h1>Admin</h1>
  <Card>
    <h3>Not authorized</h3>
    <p class="muted">Only admins and moderators can see this page.</p>
    <p><a href="/statements">Back to browse</a></p>
  </Card>
{:else}
  <h1>Admin</h1>
  <p class="muted">
    Jobs/submissions overview, rate limits (audited), role management, password resets, statement
    moderation, the comment-report queue, and the recent-activity trail.
    {#if isModerator}Read-only — admin-only actions are hidden.{/if}
  </p>

  {#if error}
    <Alert tone="danger">{error}</Alert>
  {/if}
  {#if notice}
    <Alert tone="success">{notice}</Alert>
  {/if}

  {#if loading}
    <p class="muted" role="status">Loading…</p>
  {:else}
    {#if stats}
      <h2>Overview</h2>
      <div class="admin-grid">
        <Card>
          <h3>Users</h3>
          <p class="big-number">{stats.users}</p>
        </Card>
        <Card>
          <h3>Submissions</h3>
          <p class="big-number">{stats.submissions.total}</p>
          <p class="muted stat-note">
            {stats.submissions.scored} scored · {stats.submissions.failed} failed ·
            {stats.submissions.queued + stats.submissions.compiling + stats.submissions.running} in-flight
          </p>
        </Card>
        <Card>
          <h3>Throughput</h3>
          <p class="big-number">{stats.submissions.last_hour}</p>
          <p class="muted stat-note">last hour · {stats.submissions.last_24h} in 24h · {stats.submissions.last_7d} in 7d</p>
        </Card>
        <Card>
          <h3>Queue depth</h3>
          <p class="big-number">{stats.queue_depth === null ? '—' : stats.queue_depth}</p>
          <p class="muted stat-note">{stats.queue_depth === null ? 'queue unreachable / unconfigured' : 'jobs waiting'}</p>
        </Card>
        <Card>
          <h3>Processing</h3>
          <p class="big-number">{stats.processing_depth === null ? '—' : stats.processing_depth}</p>
          <p class="muted stat-note">{stats.processing_depth === null ? 'queue unreachable / unconfigured' : 'jobs claimed by workers'}</p>
        </Card>
        <Card>
          <h3>Judge runs</h3>
          <p class="big-number">{stats.judge_runs.total}</p>
          <p class="muted stat-note">last 24h: {stats.judge_runs.last_24h} · avg {formatDuration(stats.judge_runs.avg_duration_ms)}</p>
        </Card>
      </div>
    {/if}

    <h2>Rate limits</h2>
    {#if rateLimits.length === 0}
      <Card><p class="muted empty-note">No rate-limit keys configured.</p></Card>
    {:else}
      <Card>
        <div class="table-scroll">
          <Table columns={RATE_LIMIT_COLUMNS} rows={rateLimits} rowKey={(r) => r.key}>
            {#snippet cell(entry)}
              <td>
                <strong>{RATE_LIMIT_LABELS[entry.key] ?? entry.key}</strong>
                <div class="muted rate-key">{entry.key}</div>
              </td>
              <td>
                {#if isAdmin}
                  <span class="rate-edit">
                    <span class="rate-input">
                      <Input
                        type="number"
                        min="1"
                        max="1000"
                        bind:value={rateLimitDrafts[entry.key]}
                        disabled={rateLimitBusyKey === entry.key}
                        aria-label="{RATE_LIMIT_LABELS[entry.key] ?? entry.key} value"
                      />
                    </span>
                    <Button
                      size="sm"
                      disabled={rateLimitBusyKey === entry.key}
                      onclick={() => saveRateLimit(entry)}
                    >
                      {rateLimitBusyKey === entry.key ? 'Saving…' : 'Save'}
                    </Button>
                  </span>
                {:else}
                  <strong>{entry.value}</strong>
                {/if}
              </td>
              <td class="muted changed-cell">
                {#if entry.updated_by}
                  by {entry.updated_by.handle} · {new Date(entry.updated_at).toLocaleString()}
                {:else}
                  never changed since the default
                {/if}
              </td>
            {/snippet}
          </Table>
        </div>
        <p class="muted rate-footnote">
          Per-user budgets enforced on write endpoints; every edit is audited (docs/PLAN.md
          §1 decision 11/17). Changes take effect on the next request. Most keys are per-hour
          budgets; the Phase 27 discussion keys differ — <code>discussion_comment_cooldown_sec</code>
          is the cooldown WINDOW in seconds (at most one comment per window), and
          <code>discussion_comment_per_day</code> is the per-day budget.
        </p>
      </Card>
    {/if}

    <h2>Users</h2>
    <Tabs
      tabs={ROLE_FILTER_TABS}
      bind:value={usersRoleTab}
      onchange={onUsersRoleChange}
      ariaLabel="Filter users by role"
    />

    {#if users && users.items.length === 0}
      <Card><p class="muted empty-note">No users match this filter.</p></Card>
    {:else if users}
      <Card>
        <div class="table-scroll">
          <Table columns={visibleUserColumns} rows={users.items} rowKey={(u) => u.id}>
            {#snippet cell(u)}
              <td>{u.handle}</td>
              <td class="muted">{u.email}</td>
              <td>
                {#if isAdmin && u.id !== (user?.id ?? '')}
                  <span class="role-edit">
                    <Select
                      options={ROLES.map((r) => ({ value: r, label: r }))}
                      bind:value={roleDrafts[u.id]}
                      disabled={roleBusyId === u.id}
                      aria-label={`Role for ${u.handle}`}
                      onchange={() => saveRole(u)}
                    />
                    {#if roleBusyId === u.id}
                      <span class="muted saving-note">saving…</span>
                    {/if}
                  </span>
                {:else}
                  <Badge tone="neutral">{u.role}</Badge>
                {/if}
              </td>
              <td class="muted date-cell">{new Date(u.created_at).toLocaleDateString()}</td>
              {#if isAdmin}
                <td>
                  {#if u.id !== (user?.id ?? '')}
                    <Button variant="secondary" size="sm" onclick={() => openReset(u)}>
                      Reset password
                    </Button>
                  {:else}
                    <span class="muted saving-note">—</span>
                  {/if}
                </td>
              {/if}
            {/snippet}
          </Table>
        </div>
      </Card>

      <Pagination bind:page={usersPage} pageCount={usersTotalPages} onchange={onUsersPageChange} label="User pages" />
    {/if}

    <h2>Statements</h2>
    <p class="muted audit-intro">
      Moderation tooling: search, close (takedown) and reopen statements. Closing removes a
      statement from the public surface — owners keep their views and results. Every close/reopen
      is audited.
    </p>
    <div class="stmt-filter">
      <div class="stmt-filter-field">
        <Input
          bind:value={stmtSearchInput}
          label="Search by title"
          type="text"
          placeholder="e.g. two sums"
          onkeydown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              applyStmtFilter();
            }
          }}
        />
      </div>
      <div class="stmt-filter-field stmt-filter-status">
        <Select
          options={STMT_STATUS_FILTERS}
          bind:value={stmtStatusFilter}
          label="Status filter"
          onchange={onStmtStatusFilterChange}
        />
      </div>
      <Button variant="secondary" size="sm" onclick={applyStmtFilter}>Apply</Button>
    </div>

    {#if statements && statements.items.length === 0}
      <Card><p class="muted empty-note">No statements match this search/filter.</p></Card>
    {:else if statements}
      <Card>
        <div class="table-scroll">
          <Table columns={STATEMENTS_COLUMNS} rows={statements.items} rowKey={(s) => s.id}>
            {#snippet cell(s)}
              <td>
                {#if s.closed_at}
                  {s.title}
                  <div class="muted rate-key">{s.slug}</div>
                {:else}
                  <a href={`/statements/${s.slug}`}>{s.title}</a>
                  <div class="muted rate-key">{s.slug}</div>
                {/if}
              </td>
              <td>
                <span class="stmt-status-cell">
                  <Badge tone={stmtStatusTone(s)}>{stmtStatusLabel(s)}</Badge>
                  {#if s.curation_status === 'approved'}
                    <Badge tone="success">Curated</Badge>
                  {:else if s.curation_status === 'pending'}
                    <Badge tone="info">Pending</Badge>
                  {:else if s.curation_status === 'rejected'}
                    <Badge tone="danger">Rejected</Badge>
                  {/if}
                </span>
              </td>
              <td class="muted">{s.author_handle}</td>
              <td class="subs-cell">{s.submission_count}</td>
              <td class="muted small-cell">
                {#if s.closed_at}
                  {new Date(s.closed_at).toLocaleString()}
                  {#if s.closed_by_handle}· by {s.closed_by_handle}{/if}
                  {#if s.closed_reason}<div class="closed-reason">{s.closed_reason}</div>{/if}
                {:else}
                  —
                {/if}
              </td>
              <td>
                {#if s.closed_at}
                  <Button
                    variant="secondary"
                    size="sm"
                    disabled={stmtBusyId === s.id}
                    onclick={() => reopen(s)}
                  >
                    {stmtBusyId === s.id ? 'Reopening…' : 'Reopen'}
                  </Button>
                {:else}
                  <Button variant="danger" size="sm" onclick={() => openClose(s)}>Close</Button>
                {/if}
              </td>
            {/snippet}
          </Table>
        </div>
      </Card>

      <Pagination bind:page={stmtPage} pageCount={stmtTotalPages} onchange={onStmtPageChange} label="Statement pages" />
    {/if}

    <h2>Comment reports</h2>
    <p class="muted audit-intro">
      The community-moderation queue: users flag discussion comments; a moderator (or admin)
      resolves a report (the reported comment is soft-deleted — it shows as "[deleted]") or
      dismisses it (the comment stays). Every action is audited. The queue is oldest-first.
    </p>
    <div class="stmt-filter">
      <div class="stmt-filter-field stmt-filter-status">
        <Select
          options={REPORT_STATUS_FILTERS}
          bind:value={reportStatusFilter}
          label="Status filter"
          onchange={onReportStatusFilterChange}
        />
      </div>
    </div>

    {#if commentReports && commentReports.items.length === 0}
      <Card><p class="muted empty-note">No comment reports match this filter.</p></Card>
    {:else if commentReports}
      <Card>
        <div class="table-scroll">
          <Table columns={REPORT_COLUMNS} rows={commentReports.items} rowKey={(r) => r.id}>
            {#snippet cell(r)}
              <td>
                {r.reporter_handle}
                <div class="muted rate-key">{new Date(r.created_at).toLocaleString()}</div>
              </td>
              <td>
                <div class="report-comment-body">{commentPreview(r.comment_body)}</div>
                <div class="muted rate-key">by {r.comment_author_handle}</div>
              </td>
              <td>
                <!-- The statement link is deliberately NOT a link: a closed
                     statement's page is owner-only (the Phase 18 rule), so a
                     moderator clicking it would hit a 404. The title + slug
                     give the context; the Statements tab above owns the
                     statement lifecycle. -->
                {r.statement_title}
                <div class="muted rate-key">{r.statement_slug}</div>
              </td>
              <td>
                <div class="report-reason">{r.reason}</div>
              </td>
              <td>
                <Badge tone={reportStatusTone(r.status)}>{r.status}</Badge>
                {#if r.status !== 'pending' && r.resolved_by_handle}
                  <div class="muted rate-key">by {r.resolved_by_handle}</div>
                {/if}
              </td>
              <td>
                {#if r.status === 'pending'}
                  <span class="report-actions">
                    <Button
                      variant="danger"
                      size="sm"
                      disabled={reportBusyId === r.id}
                      onclick={() => actionReport(r, 'resolve')}
                    >
                      {reportBusyId === r.id ? 'Working…' : 'Resolve'}
                    </Button>
                    <Button
                      variant="secondary"
                      size="sm"
                      disabled={reportBusyId === r.id}
                      onclick={() => actionReport(r, 'dismiss')}
                    >
                      Dismiss
                    </Button>
                  </span>
                {:else}
                  <span class="muted saving-note">—</span>
                {/if}
              </td>
            {/snippet}
          </Table>
        </div>
      </Card>

      <Pagination bind:page={reportPage} pageCount={reportTotalPages} onchange={onReportPageChange} label="Comment report pages" />
    {/if}

    {#if isAdmin}
    <h2>Recent activity</h2>
    <p class="muted audit-intro">
      Privileged mutations: role changes, rate-limit edits, password resets, statement
      closes/reopens, and comment-report resolutions.
    </p>
    <div class="audit-filter">
      <div class="audit-filter-field">
        <Input
          bind:value={auditActionFilter}
          label="Filter by action"
          type="text"
          placeholder="e.g. role_changed"
          onkeydown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              applyAuditFilter();
            }
          }}
        />
      </div>
      <Button variant="secondary" size="sm" onclick={applyAuditFilter}>Apply</Button>
    </div>

    {#if auditEvents && auditEvents.items.length === 0}
      <Card><p class="muted empty-note">No audit events{auditActionFilter ? ' match this filter' : ' yet'}.</p></Card>
    {:else if auditEvents}
      <Card>
        <div class="table-scroll">
          <Table columns={AUDIT_COLUMNS} rows={auditEvents.items} rowKey={(e) => e.id}>
            {#snippet cell(event)}
              <td class="muted time-cell">
                {new Date(event.created_at).toLocaleString()}
              </td>
              <td>{event.actor_handle ?? 'system'}</td>
              <td><Badge tone="neutral">{actionLabel(event.action)}</Badge></td>
              <td class="muted small-cell">{targetLabel(event)}</td>
              <td class="muted small-cell">{detailSummary(event)}</td>
            {/snippet}
          </Table>
        </div>
      </Card>

      <Pagination bind:page={auditPage} pageCount={auditTotalPages} onchange={onAuditPageChange} label="Audit event pages" />
    {/if}
    {/if}
  {/if}

  {#if resetTarget}
    <Modal
      bind:open={resetOpen}
      title={resetPhase === 'confirm'
        ? `Reset password for ${resetTarget.handle}?`
        : `Temporary password for ${resetTarget.handle}`}
      dismissible={!resetBusy}
      onclose={closeReset}
    >
      {#if resetPhase === 'confirm'}
        <p class="muted reset-copy">
          A strong one-time temporary password will be generated server-side and shown once.
          All of {resetTarget.handle}'s current sessions are invalidated immediately — they must
          sign in with the temporary password and should change it right away.
        </p>
        <div class="reset-actions">
          <Button variant="secondary" onclick={closeReset} disabled={resetBusy}>Cancel</Button>
          <Button onclick={doReset} disabled={resetBusy}>
            {resetBusy ? 'Generating…' : 'Generate temporary password'}
          </Button>
        </div>
      {:else if resetResult}
        <p class="muted reset-copy">
          Shown <strong>once</strong> — only its Argon2id hash is stored; it is never kept in
          plaintext and never written to the audit log. Copy it now: closing this dialog loses it.
        </p>
        <div class="temp-row">
          <code class="temp-password">{resetResult.temp_password}</code>
          <Button variant="secondary" size="sm" onclick={copyTempPassword}>
            {resetCopied ? 'Copied ✓' : 'Copy'}
          </Button>
        </div>
        <div class="reset-actions reset-actions--end">
          <Button onclick={closeReset}>Done</Button>
        </div>
      {/if}
    </Modal>
  {/if}

  {#if closeTarget}
    <Modal
      bind:open={closeOpen}
      title={`Close “${closeTarget.title}”?`}
      dismissible={!closeBusy}
      onclose={closeCloseModal}
    >
      <p class="muted reset-copy">
        The statement disappears from browse, public detail and new submissions — the owner
        keeps their views and results. A moderator can reopen it at any time. This action is
        audited.
      </p>
      <Textarea
        bind:value={closeReason}
        label="Reason (required — recorded in the audit trail)"
        rows={3}
        placeholder="Why is this statement being taken down?"
        disabled={closeBusy}
      />
      {#if closeError}
        <Alert tone="danger">{closeError}</Alert>
      {/if}
      <div class="reset-actions">
        <Button variant="secondary" onclick={closeCloseModal} disabled={closeBusy}>Cancel</Button>
        <Button variant="danger" onclick={doClose} disabled={closeBusy}>
          {closeBusy ? 'Closing…' : 'Close statement'}
        </Button>
      </div>
    </Modal>
  {/if}
{/if}

<style>
  .admin-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(180px, 1fr));
    gap: var(--space-3);
  }
  .big-number {
    font-size: var(--text-2xl);
    font-weight: 700;
    margin: var(--space-1) 0 2px;
  }
  .stat-note {
    margin: 0;
    font-size: var(--text-xs);
  }
  .empty-note {
    margin: 0;
  }
  .rate-key {
    font-size: 0.78rem;
  }
  .rate-edit {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .rate-input {
    width: 90px;
  }
  .changed-cell {
    font-size: 0.82rem;
  }
  .rate-footnote {
    margin: 10px 0 0;
    font-size: 0.8rem;
  }
  .role-edit {
    display: flex;
    gap: var(--space-2);
    align-items: center;
    flex-wrap: wrap;
  }
  .saving-note {
    font-size: 0.8rem;
  }
  .date-cell {
    white-space: nowrap;
  }
  .audit-intro {
    font-size: 0.85rem;
  }
  .audit-filter {
    display: flex;
    gap: var(--space-2);
    align-items: flex-end;
    flex-wrap: wrap;
    margin-bottom: 10px;
  }
  .audit-filter-field {
    max-width: 220px;
    flex: 1;
  }
  .stmt-filter {
    display: flex;
    gap: var(--space-2);
    align-items: flex-end;
    flex-wrap: wrap;
    margin-bottom: 10px;
  }
  .stmt-filter-field {
    max-width: 220px;
    flex: 1;
  }
  .stmt-filter-status {
    max-width: 180px;
  }
  .stmt-status-cell {
    display: flex;
    gap: 6px;
    align-items: center;
    flex-wrap: wrap;
  }
  .closed-reason {
    margin-top: 2px;
    max-width: 260px;
  }
  .report-comment-body {
    max-width: 260px;
    overflow-wrap: anywhere;
  }
  .report-reason {
    max-width: 220px;
    overflow-wrap: anywhere;
  }
  .report-actions {
    display: flex;
    gap: 6px;
    flex-wrap: wrap;
  }
  .subs-cell {
    text-align: right;
  }
  .time-cell {
    font-size: 0.82rem;
    white-space: nowrap;
  }
  .small-cell {
    font-size: 0.82rem;
  }
  .reset-copy {
    font-size: 0.85rem;
    margin-top: 0;
  }
  .reset-actions {
    display: flex;
    gap: var(--space-2);
    justify-content: flex-end;
    margin-top: var(--space-4);
    flex-wrap: wrap;
  }
  .temp-row {
    display: flex;
    gap: var(--space-2);
    align-items: center;
    margin: var(--space-3) 0;
    flex-wrap: wrap;
  }
  .temp-password {
    flex: 1;
    min-width: 0;
    padding: 10px 12px;
    border: 1px solid var(--color-border);
    border-radius: var(--radius-xl);
    font-size: 1rem;
    word-break: break-all;
    background: var(--color-subtle-bg);
    color: var(--color-text);
    font-family: var(--font-mono);
  }
</style>