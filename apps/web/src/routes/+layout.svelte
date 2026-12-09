<script lang="ts">
  import '../app.css';
  import { page } from '$app/state';
  import { afterNavigate } from '$app/navigation';
  import type { AuthUser } from '#lib/types';
  import { getToken, me, signOut } from '#lib/auth';
  import ThemeToggle from '#lib/components/ThemeToggle.svelte';

  let { children } = $props();

  let user = $state<AuthUser | null>(null);
  let loading = $state(true);

  const isAuthed = $derived(!!user);
  const active = (path: string) => page.url.pathname.startsWith(path);

  async function fetchUser() {
    loading = true;
    if (getToken()) {
      try {
        user = await me();
      } catch {
        user = null;
      }
    } else {
      user = null;
    }
    loading = false;
  }

  // Refresh the user on mount and after every navigation, so logging in
  // through /login immediately reflects in the nav.
  afterNavigate(() => {
    fetchUser();
  });

  function logout() {
    signOut();
    user = null;
  }
</script>

<div class="site-nav">
  <div class="site-nav-inner">
    <a class="brand" href="/">Pre<span>pass</span></a>
    <a class="nav-link" class:active={active('/statements') && !active('/statements/new')} href="/statements">Browse</a>
    {#if isAuthed}
      <a class="nav-link" class:active={active('/author')} href="/author/statements">My statements</a>
      <a class="nav-link" class:active={active('/submissions')} href="/submissions">Submissions</a>
      {#if user && (user.role === 'curator' || user.role === 'admin')}
        <a class="nav-link" class:active={active('/curation')} href="/curation">Review</a>
      {/if}
      {#if user && (user.role === 'moderator' || user.role === 'admin')}
        <a class="nav-link" class:active={active('/admin')} href="/admin">Admin</a>
      {/if}
      <a class="nav-link" class:active={active('/statements/new')} href="/statements/new">New statement</a>
      <span class="spacer"></span>
      <ThemeToggle />
      <span class="handle">{user!.handle}</span>
      <button class="btn secondary btn-sm" onclick={logout}>Sign out</button>
    {:else}
      <span class="spacer"></span>
      <ThemeToggle />
      {#if !loading}
        <a class="btn secondary btn-sm" href="/login">Sign in</a>
        <a class="btn btn-sm" href="/login?mode=register">Create account</a>
      {/if}
    {/if}
  </div>
</div>

<main class="container">
  {@render children()}
</main>
