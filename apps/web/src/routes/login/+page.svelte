<script lang="ts">
  import { onMount } from 'svelte';
  import { page } from '$app/state';
  import { goto } from '$app/navigation';
  import { login, register, getToken } from '#lib/auth';

  let mode = $state<'login' | 'register'>('login');
  let email = $state('');
  let password = $state('');
  let handle = $state('');
  let error = $state<string | null>(null);
  let busy = $state(false);

  onMount(() => {
    const params = new URLSearchParams(page.url.search);
    if (params.get('mode') === 'register') mode = 'register';
    if (getToken()) goto('/statements');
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
      goto('/statements');
    } catch (e) {
      error = e instanceof Error ? e.message : 'Something went wrong';
    } finally {
      busy = false;
    }
  }
</script>

<svelte:head><title>Sign in — Prepass</title></svelte:head>

<div class="card" style="max-width: 440px; margin: 30px auto;">
  <h1 style="font-size: 1.4rem;">{mode === 'login' ? 'Sign in' : 'Create account'}</h1>

  <div class="tabs" style="border-bottom: 1px solid var(--border);">
    <button type="button" class:active={mode === 'login'} onclick={() => (mode = 'login')}>Sign in</button>
    <button type="button" class:active={mode === 'register'} onclick={() => (mode = 'register')}>Register</button>
  </div>

  {#if error}
    <div class="error-box">{error}</div>
  {/if}

  <form onsubmit={(e) => { e.preventDefault(); submit(); }}>
    <label for="email">Email</label>
    <input type="email" id="email" bind:value={email} required autocomplete="email" />

    {#if mode === 'register'}
      <label for="handle">Handle</label>
      <input
        type="text"
        id="handle"
        bind:value={handle}
        required
        pattern={'[a-zA-Z0-9_]{3,32}'}
        title="3-32 characters: letters, digits, underscores"
        autocomplete="username"
      />
    {/if}

    <label for="password">Password</label>
    <input type="password" id="password" bind:value={password} required minlength={8} autocomplete="current-password" />

    <button class="btn" style="width: 100%; margin-top: 18px;" disabled={busy} type="submit">
      {busy ? 'Please wait…' : mode === 'login' ? 'Sign in' : 'Create account'}
    </button>
  </form>

  <p class="muted" style="font-size: 0.8rem; margin-top: 14px;">
    {#if mode === 'login'}
      New here? <button class="btn ghost btn-sm" type="button" onclick={() => (mode = 'register')}>Create an account</button>
    {:else}
      Already have an account? <button class="btn ghost btn-sm" type="button" onclick={() => (mode = 'login')}>Sign in</button>
    {/if}
  </p>
</div>
