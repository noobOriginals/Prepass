<script lang="ts">
  import '../app.css';
  import { page } from '$app/state';
  import { afterNavigate } from '$app/navigation';
  import type { AuthUser } from '#lib/types';
  import { getToken, me, signOut } from '#lib/auth';
  import ThemeToggle from '#lib/components/ThemeToggle.svelte';
  import { Button } from '#lib/components/ui';

  let { children } = $props();

  let user = $state<AuthUser | null>(null);
  let loading = $state(true);

  const isAuthed = $derived(!!user);
  const active = (path: string) => page.url.pathname.startsWith(path);

  // Mobile nav (Phase 14): the link/auth cluster collapses behind a
  // hamburger below 768px (CSS in app.css). Disclosure pattern — opening
  // does NOT steal focus; Escape closes and returns focus to the toggle;
  // navigating (or clicking any link) closes the menu.
  let menuOpen = $state(false);
  let burgerEl = $state<HTMLButtonElement | null>(null);

  function closeMenu(): void {
    menuOpen = false;
  }

  function onToggleMenu(): void {
    menuOpen = !menuOpen;
  }

  // Escape closes the collapsed menu and restores focus to the toggle.
  $effect(() => {
    if (!menuOpen) return;
    const onKey = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') {
        menuOpen = false;
        burgerEl?.focus();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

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
  // through /login immediately reflects in the nav. Navigation also closes
  // the mobile menu (same-page link clicks are handled by the link's own
  // onclick, since afterNavigate does not fire without a navigation).
  afterNavigate(() => {
    menuOpen = false;
    fetchUser();
  });

  function logout() {
    signOut();
    user = null;
    menuOpen = false;
  }
</script>

<a class="skip-link" href="#main">Skip to content</a>

<div class="site-nav">
  <div class="site-nav-inner">
    <a class="brand" href="/" aria-label="Prepass home">Pre<span>pass</span></a>

    <button
      type="button"
      class="nav-burger"
      bind:this={burgerEl}
      aria-expanded={menuOpen}
      aria-controls="primary-nav"
      aria-label="Menu"
      onclick={onToggleMenu}
    >
      {#if menuOpen}
        <!-- X: menu is open, click closes. -->
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
          <path d="M6 6l12 12M18 6L6 18" />
        </svg>
      {:else}
        <!-- Hamburger: menu is closed, click opens. -->
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
          <path d="M4 7h16M4 12h16M4 17h16" />
        </svg>
      {/if}
    </button>

    <div class="nav-menu" id="primary-nav" class:open={menuOpen}>
      <nav class="nav-links" aria-label="Primary">
        <a
          class="nav-link"
          class:active={active('/statements') && !active('/statements/new')}
          aria-current={active('/statements') && !active('/statements/new') ? 'page' : undefined}
          href="/statements"
          onclick={closeMenu}
        >Browse</a>
        <!-- Phase 26: collections — a PUBLIC surface (public + official
             collections list for everyone; the caller's own join in when
             authenticated), so the link sits outside the isAuthed block
             like Browse. The same nav-links block feeds the desktop bar
             AND the collapsed mobile menu. -->
        <a
          class="nav-link"
          class:active={active('/collections')}
          aria-current={active('/collections') ? 'page' : undefined}
          href="/collections"
          onclick={closeMenu}
        >Collections</a>
        <!-- Phase 29: leaderboards — a PUBLIC surface (the global board is
             public by default; the opt-out rule hides rows, not the page),
             so the link sits outside the isAuthed block like Browse +
             Collections. The same nav-links block feeds the desktop bar
             AND the collapsed mobile menu. -->
        <a
          class="nav-link"
          class:active={active('/leaderboards')}
          aria-current={active('/leaderboards') ? 'page' : undefined}
          href="/leaderboards"
          onclick={closeMenu}
        >Leaderboards</a>
        <!-- Phase 31: contests — a PUBLIC surface (the public contest
             listing is visibility-filtered: public contests for everyone,
             the caller's own + admins see more when authenticated), so the
             link sits outside the isAuthed block like Browse/Collections/
             Leaderboards. The same nav-links block feeds the desktop bar
             AND the collapsed mobile menu. -->
        <a
          class="nav-link"
          class:active={active('/contests')}
          aria-current={active('/contests') ? 'page' : undefined}
          href="/contests"
          onclick={closeMenu}
        >Contests</a>
        {#if isAuthed}
          <a
            class="nav-link"
            class:active={active('/author')}
            aria-current={active('/author') ? 'page' : undefined}
            href="/author/statements"
            onclick={closeMenu}
          >My statements</a>
          <a
            class="nav-link"
            class:active={active('/submissions')}
            aria-current={active('/submissions') ? 'page' : undefined}
            href="/submissions"
            onclick={closeMenu}
          >Submissions</a>
          <!-- Phase 30: practice — the session surface for authenticated
               users (sessions are private: the hub + the session pages 404/
               redirect without a token), so the link sits INSIDE the
               isAuthed block (unlike the public Browse/Collections/
               Leaderboards). The same nav-links block feeds the desktop bar
               AND the collapsed mobile menu. -->
          <a
            class="nav-link"
            class:active={active('/practice')}
            aria-current={active('/practice') ? 'page' : undefined}
            href="/practice"
            onclick={closeMenu}
          >Practice</a>
          {#if user && (user.role === 'curator' || user.role === 'admin')}
            <a
              class="nav-link"
              class:active={active('/curation')}
              aria-current={active('/curation') ? 'page' : undefined}
              href="/curation"
              onclick={closeMenu}
            >Review</a>
          {/if}
          {#if user && (user.role === 'moderator' || user.role === 'admin')}
            <a
              class="nav-link"
              class:active={active('/admin')}
              aria-current={active('/admin') ? 'page' : undefined}
              href="/admin"
              onclick={closeMenu}
            >Admin</a>
          {/if}
          <a
            class="nav-link"
            class:active={active('/statements/new')}
            aria-current={active('/statements/new') ? 'page' : undefined}
            href="/statements/new"
            onclick={closeMenu}
          >New statement</a>
          <!-- Phase 22: account self-service (profile, handle, password).
               The same nav-links block feeds the desktop bar AND the
               collapsed mobile menu — one link covers both. -->
          <a
            class="nav-link"
            class:active={active('/account')}
            aria-current={active('/account') ? 'page' : undefined}
            href="/account"
            onclick={closeMenu}
          >Account</a>
        {/if}
      </nav>

      <span class="spacer" aria-hidden="true"></span>

      <div class="nav-actions">
        <ThemeToggle />
        {#if isAuthed}
          <span class="handle">{user!.handle}</span>
          <Button variant="secondary" size="sm" onclick={logout}>Sign out</Button>
        {:else}
          {#if !loading}
            <Button variant="secondary" size="sm" href="/login">Sign in</Button>
            <Button size="sm" href="/login?mode=register">Create account</Button>
          {/if}
        {/if}
      </div>
    </div>
  </div>
</div>

<main class="container" id="main">
  {@render children()}
</main>