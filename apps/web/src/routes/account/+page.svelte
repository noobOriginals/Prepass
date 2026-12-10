<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { api, getToken } from '#lib/api';
  import { me, signOut } from '#lib/auth';
  import type { AuthUser, UpdateMeRequest } from '#lib/types';
  import { Alert, Badge, Button, Card, Input } from '#lib/components/ui';

  // Phase 22: account self-service — profile info (read-only), change
  // handle, change password. The API is PATCH /api/me (Phase 2 endpoint;
  // Phase 10's auth_version bump on password change; Phase 22 pinned the
  // wrong-current-password answers to 400 so a typo never trips the
  // session-expired redirect).

  let user = $state<AuthUser | null>(null);
  let loading = $state(true);

  // Handle form.
  let handle = $state('');
  let handleBusy = $state(false);
  let handleError = $state<string | null>(null);
  let handleOk = $state(false);

  // Password form.
  let currentPassword = $state('');
  let newPassword = $state('');
  let passwordBusy = $state(false);
  let passwordError = $state<string | null>(null);

  // Phase 29: the leaderboard privacy switch (migration 0016) — account
  // settings surface (the documented location: alongside handle/password,
  // it IS account self-service). The checkbox is the INVERSE of the API's
  // `leaderboard_opt_out` (checked = shown on the PUBLIC boards).
  let showOnLeaderboards = $state(true);
  let optOutBusy = $state(false);
  let optOutError = $state<string | null>(null);
  let optOutOk = $state(false);

  // The registration handle rules (handlers/auth.rs `normalize_handle`):
  // 3-32 chars, letters/digits/underscores (lowercased server-side). The
  // server owns validity — this mirror only saves a round-trip.
  const HANDLE_PATTERN = /^[a-zA-Z0-9_]{3,32}$/;
  const PASSWORD_MIN_LEN = 8; // the seed/registration policy
  // The server's CAP (handlers/auth.rs PASSWORD_MAX_LEN — the argon2 crate's
  // hard limit; the server 400s above it). Phase 34: mirror it client-side so
  // the form never sends a payload the server is guaranteed to reject (the
  // ≥8 floor was already mirrored; the cap was the gap).
  const PASSWORD_MAX_LEN = 72;

  onMount(() => {
    if (!getToken()) {
      goto('/login?next=/account');
      return;
    }
    void refresh();
  });

  async function refresh(): Promise<void> {
    loading = true;
    try {
      user = await me();
      handle = user.handle;
      showOnLeaderboards = !user.leaderboard_opt_out;
    } catch {
      // A 401 on a token-carrying request already triggered the api.ts
      // session-expired redirect (Phase 10) — nothing else to do here.
    } finally {
      loading = false;
    }
  }

  async function submitHandle(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    handleError = null;
    handleOk = false;
    const trimmed = handle.trim();
    if (!HANDLE_PATTERN.test(trimmed)) {
      handleError = 'Handle must be 3-32 characters: letters, digits, underscores only';
      return;
    }
    handleBusy = true;
    try {
      const body: UpdateMeRequest = { handle: trimmed };
      await api<AuthUser>('/me', { method: 'PATCH', body });
      // Success updates the session's display — re-fetch `me` so the
      // profile (and this form) show the new handle.
      await refresh();
      handleOk = true;
    } catch (e) {
      // 409 "handle already taken" lands here with the server's message.
      handleError = e instanceof Error ? e.message : 'Failed to update handle';
    } finally {
      handleBusy = false;
    }
  }

  async function submitPassword(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    passwordError = null;
    if (newPassword.length < PASSWORD_MIN_LEN) {
      passwordError = `Password must be at least ${PASSWORD_MIN_LEN} characters`;
      return;
    }
    if (newPassword.length > PASSWORD_MAX_LEN) {
      passwordError = `Password must be at most ${PASSWORD_MAX_LEN} characters`;
      return;
    }
    passwordBusy = true;
    try {
      const body: UpdateMeRequest = {
        current_password: currentPassword,
        new_password: newPassword
      };
      await api<AuthUser>('/me', { method: 'PATCH', body });
      // The change bumped `auth_version` (Phase 10): EVERY outstanding
      // session — this one included — is now stale. Log out cleanly and
      // send the user to the login page with a notice + a return path
      // (the alternative — minting a fresh token here — would need a new
      // response shape; logout is the Phase 10 mechanism, unchanged).
      signOut();
      goto('/login?next=/account&reason=password_changed');
    } catch (e) {
      passwordError = e instanceof Error ? e.message : 'Failed to change password';
      passwordBusy = false;
    }
  }

  // Phase 29: save the leaderboard privacy switch. The PATCH response IS
  // the updated user (the same contract the handle form relies on) — no
  // second fetch needed; the checkbox re-syncs from it.
  async function submitOptOut(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    optOutError = null;
    optOutOk = false;
    optOutBusy = true;
    try {
      const body: UpdateMeRequest = { leaderboard_opt_out: !showOnLeaderboards };
      const updated = await api<AuthUser>('/me', { method: 'PATCH', body });
      showOnLeaderboards = !updated.leaderboard_opt_out;
      optOutOk = true;
    } catch (e) {
      optOutError = e instanceof Error ? e.message : 'Failed to update the setting';
    } finally {
      optOutBusy = false;
    }
  }

  function formatDate(iso: string): string {
    return new Date(iso).toLocaleDateString();
  }
</script>

<svelte:head><title>Account — Prepass</title></svelte:head>

<h1>Account</h1>

{#if loading && !user}
  <p class="muted" role="status">Loading…</p>
{:else if user}
  <div class="account-grid">
    <div class="stack-item">
      <Card>
        <h2>Profile</h2>
        <dl class="profile-list">
          <div class="profile-row">
            <dt>Email</dt>
            <dd>{user.email}</dd>
          </div>
          <div class="profile-row">
            <dt>Handle</dt>
            <dd>{user.handle}</dd>
          </div>
          <div class="profile-row">
            <dt>Role</dt>
            <dd><Badge tone="info">{user.role}</Badge></dd>
          </div>
          <div class="profile-row">
            <dt>Member since</dt>
            <dd>{formatDate(user.created_at)}</dd>
          </div>
        </dl>
        <p class="muted profile-note">Profile details are read-only — change your handle or password below.</p>
      </Card>
    </div>

    <div class="stack-item">
      <Card>
        <h2>Change handle</h2>
        <p class="muted form-note">
          3-32 characters: letters, digits, underscores. Your handle identifies you on
          statements and submissions — it must be unique.
        </p>
        {#if handleError}
          <Alert tone="danger">{handleError}</Alert>
        {/if}
        {#if handleOk}
          <Alert tone="success" title="Handle updated">Your handle is now <strong>{user.handle}</strong>.</Alert>
        {/if}
        <form onsubmit={submitHandle}>
          <Input
            bind:value={handle}
            label="Handle"
            type="text"
            required
            pattern={'[a-zA-Z0-9_]{3,32}'}
            title="3-32 characters: letters, digits, underscores"
            autocomplete="username"
            disabled={handleBusy}
          />
          <div class="form-actions">
            <Button type="submit" disabled={handleBusy}>
              {handleBusy ? 'Saving…' : 'Save handle'}
            </Button>
          </div>
        </form>
      </Card>
    </div>

    <div class="stack-item">
      <Card>
        <h2>Change password</h2>
        <p class="muted form-note">
          Changing your password signs you out everywhere — every session, including this
          one, is invalidated. Sign in again with the new password.
        </p>
        {#if passwordError}
          <Alert tone="danger">{passwordError}</Alert>
        {/if}
        <form onsubmit={submitPassword}>
          <Input
            bind:value={currentPassword}
            label="Current password"
            type="password"
            required
            autocomplete="current-password"
            disabled={passwordBusy}
          />
          <Input
            bind:value={newPassword}
            label="New password"
            type="password"
            required
            minlength={PASSWORD_MIN_LEN}
            maxlength={PASSWORD_MAX_LEN}
            autocomplete="new-password"
            disabled={passwordBusy}
          />
          <div class="form-actions">
            <Button type="submit" disabled={passwordBusy}>
              {passwordBusy ? 'Changing…' : 'Change password'}
            </Button>
          </div>
        </form>
      </Card>
    </div>

    <!-- Phase 29: the leaderboard privacy switch — account settings, so
         it lives here alongside the handle/password forms (the documented
         location). Leaderboards are PUBLIC by default; unchecking hides
         the user from the public boards (the self/admin-view exceptions
         are documented in the API handler + the tracker). -->
    <div class="stack-item">
      <Card>
        <h2>Leaderboards</h2>
        <p class="muted form-note">
          Leaderboards are public by default: your handle and scores appear on the
          per-statement and global leaderboards. Uncheck to hide them from the public
          boards — you will still see your own rank, and admins can still see everyone.
        </p>
        {#if optOutError}
          <Alert tone="danger">{optOutError}</Alert>
        {/if}
        {#if optOutOk}
          <Alert tone="success" title="Privacy setting saved">
            {showOnLeaderboards
              ? 'You are now visible on the public leaderboards.'
              : 'You are now hidden from the public leaderboards (your own rank stays visible to you).'}
          </Alert>
        {/if}
        <form onsubmit={submitOptOut}>
          <label class="optout-row">
            <input
              type="checkbox"
              bind:checked={showOnLeaderboards}
              disabled={optOutBusy}
            />
            <span>Show me on public leaderboards</span>
          </label>
          <div class="form-actions">
            <Button type="submit" disabled={optOutBusy}>
              {optOutBusy ? 'Saving…' : 'Save privacy setting'}
            </Button>
          </div>
        </form>
      </Card>
    </div>
  </div>
{/if}

<style>
  /* Token-driven; both themes come from the design tokens (app.css). The
     grid stacks on mobile (Phase 14 responsive patterns). */
  .account-grid {
    display: grid;
    gap: 0;
    max-width: 640px;
  }
  .stack-item {
    margin-top: var(--space-3);
  }
  .stack-item:first-child {
    margin-top: 0;
  }
  .profile-list {
    margin: var(--space-3) 0 0;
    display: grid;
    gap: var(--space-2);
  }
  .profile-row {
    display: flex;
    gap: var(--space-3);
    align-items: baseline;
    flex-wrap: wrap;
  }
  .profile-row dt {
    font-weight: 600;
    font-size: var(--text-sm);
    color: var(--color-text-muted);
    min-width: 110px;
  }
  .profile-row dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .profile-note {
    margin: var(--space-3) 0 0;
    font-size: 0.85rem;
  }
  .form-note {
    margin: 0 0 var(--space-3);
    font-size: 0.85rem;
  }
  .form-actions {
    margin-top: var(--space-3);
  }
  /* Stack the form fields (the kit Input is a block field). */
  form :global(.pp-field) + :global(.pp-field) {
    margin-top: var(--space-3);
  }
  /* Phase 29: the leaderboard privacy checkbox row (the kit has no Checkbox
     component — a native input with the token-driven label; the accent
     color rides the browser default + the focus ring from app.css). */
  .optout-row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    font-size: var(--text-sm);
    cursor: pointer;
  }
  .optout-row input[type='checkbox'] {
    width: 16px;
    height: 16px;
    accent-color: var(--color-accent);
    cursor: pointer;
  }
</style>