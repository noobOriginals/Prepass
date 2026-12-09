<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { login, register, getToken } from '#lib/auth';
  import { Alert, Button, Card, Input, Tabs } from '#lib/components/ui';

  // Mode lives in a plain string state (Tabs binds a string); `mode` is the
  // narrowed view the form logic uses.
  let tab = $state('login');
  const mode = $derived<'login' | 'register'>(tab === 'register' ? 'register' : 'login');

  let email = $state('');
  let password = $state('');
  let handle = $state('');
  let error = $state<string | null>(null);
  let busy = $state(false);

  // Session-expired UX (Phase 10): /login?next=<path>&reason=expired.
  // Phase 22 adds reason=password_changed — the account page logs the user
  // out after a successful password change (the change bumps auth_version,
  // so every session — including the caller's — is stale) and lands here.
  let nextPath = $state<string | null>(null);
  let sessionExpired = $state(false);
  let passwordChanged = $state(false);

  // Accept only in-app relative paths — never an absolute URL or a
  // protocol-relative one (no open redirect). Backslashes are rejected
  // because some parsers normalize them to `/`.
  function safeNext(raw: string | null): string | null {
    if (!raw) return null;
    if (!raw.startsWith('/')) return null;
    if (raw.startsWith('//') || raw.startsWith('/\\')) return null;
    if (raw.includes('\\') || /[\u0000-\u001f\s]/.test(raw)) return null;
    return raw;
  }

  onMount(() => {
    const params = new URLSearchParams(page.url.search);
    if (params.get('mode') === 'register') tab = 'register';
    if (params.get('reason') === 'expired') sessionExpired = true;
    if (params.get('reason') === 'password_changed') passwordChanged = true;
    nextPath = safeNext(params.get('next'));
    if (getToken()) goto(nextPath ?? '/statements');
  });

  async function submit() {
    error = null;
    busy = true;
    try {
      if (mode === 'login') {
        await login(email, password);
      } else {
        if (!handle.trim()) {
          error = 'Handle is required';
          return;
        }
        await register(email, password, handle);
      }
      goto(nextPath ?? '/statements');
    } catch (e) {
      error = e instanceof Error ? e.message : 'Something went wrong';
    } finally {
      busy = false;
    }
  }
</script>

<svelte:head><title>Sign in — Prepass</title></svelte:head>

<div class="login-wrap">
  <Card>
    <h1 class="login-title">{mode === 'login' ? 'Sign in' : 'Create account'}</h1>

    {#if sessionExpired}
      <Alert tone="info">
        Your session expired — please sign in again{nextPath ? ` to continue where you left off` : ''}.
      </Alert>
    {/if}

    {#if passwordChanged}
      <Alert tone="info">
        Your password was changed — please sign in with your new password{nextPath ? ` to continue where you left off` : ''}.
      </Alert>
    {/if}

    <Tabs
      tabs={[
        { id: 'login', label: 'Sign in' },
        { id: 'register', label: 'Register' }
      ]}
      bind:value={tab}
      ariaLabel="Authentication mode"
    />

    {#if error}
      <Alert tone="danger">{error}</Alert>
    {/if}

    <form onsubmit={(e) => { e.preventDefault(); submit(); }}>
      <Input
        bind:value={email}
        label="Email"
        type="email"
        required
        autocomplete="email"
      />

      {#if mode === 'register'}
        <Input
          bind:value={handle}
          label="Handle"
          type="text"
          required
          pattern={'[a-zA-Z0-9_]{3,32}'}
          title="3-32 characters: letters, digits, underscores"
          autocomplete="username"
        />
      {/if}

      <Input
        bind:value={password}
        label="Password"
        type="password"
        required
        minlength={8}
        autocomplete="current-password"
      />

      <div class="login-submit">
        <Button type="submit" disabled={busy} class="btn-block">
          {busy ? 'Please wait…' : mode === 'login' ? 'Sign in' : 'Create account'}
        </Button>
      </div>
    </form>

    <p class="muted login-switch">
      {#if mode === 'login'}
        New here?
        <Button variant="ghost" size="sm" onclick={() => (tab = 'register')}>Create an account</Button>
      {:else}
        Already have an account?
        <Button variant="ghost" size="sm" onclick={() => (tab = 'login')}>Sign in</Button>
      {/if}
    </p>
  </Card>
</div>

<style>
  .login-wrap {
    max-width: 440px;
    margin: 30px auto;
  }
  .login-title {
    font-size: 1.4rem;
    margin-bottom: var(--space-3);
  }
  /* Kit components carry their own scope, so field spacing is applied from
     the wrapper with :global() rather than per-instance classes. */
  .login-wrap form :global(.pp-field) {
    margin-top: var(--space-3);
  }
  .login-submit {
    margin-top: var(--space-5);
  }
  .login-switch {
    font-size: 0.8rem;
    margin-top: var(--space-4);
    margin-bottom: 0;
    display: flex;
    align-items: center;
    gap: var(--space-2);
    flex-wrap: wrap;
  }
</style>