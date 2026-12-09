// Dark/light theme management (Phase 13 design system).
//
// Three pieces cooperate:
//  1. The no-flash inline script in `src/app.html` resolves the theme
//     (stored preference → prefers-color-scheme → light) and sets
//     `data-theme` on `<html>` BEFORE any stylesheet or paint. It must stay
//     plain inline JS — the API hashes every inline script for CSP
//     (`apps/api/src/csp.rs`), so it cannot import modules pre-boot and is
//     intentionally NOT duplicated from here.
//  2. This module is the runtime owner: it applies the resolved theme to
//     `<html>`, persists explicit user choices to localStorage, follows
//     OS-level changes while no preference is stored, and exposes a
//     subscribe-able store (`theme`) for components (the nav toggle).
//  3. `resolveTheme` is the pure resolution contract shared with the inline
//     script; it is unit-tested in `theme.test.ts` (the inline script itself
//     is browser bootstrap and is verified structurally in the built
//     index.html, behaviorally in the Phase 15 E2E suite).

import { writable } from 'svelte/store';

export type Theme = 'light' | 'dark';

/** localStorage key — MUST match the inline script in `src/app.html`. */
export const THEME_STORAGE_KEY = 'prepass-theme';

const DARK_QUERY = '(prefers-color-scheme: dark)';

/** Read the stored preference; `null` when unset, invalid, or unavailable. */
export function readStoredTheme(): Theme | null {
  try {
    const value = localStorage.getItem(THEME_STORAGE_KEY);
    return value === 'light' || value === 'dark' ? value : null;
  } catch {
    return null; // storage blocked (private mode etc.) — fall through to system.
  }
}

/** The OS-level preference; `false` when matchMedia is unavailable. */
export function systemPrefersDark(): boolean {
  try {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
      return false;
    }
    return window.matchMedia(DARK_QUERY).matches;
  } catch {
    return false;
  }
}

/**
 * Pure theme resolution — the contract the app.html inline script mirrors:
 * stored preference wins; otherwise follow the OS; light is the floor.
 */
export function resolveTheme(stored: Theme | null, prefersDark: boolean): Theme {
  return stored ?? (prefersDark ? 'dark' : 'light');
}

function applyToDom(theme: Theme): void {
  if (typeof document !== 'undefined') {
    document.documentElement.setAttribute('data-theme', theme);
  }
}

function persist(theme: Theme): void {
  try {
    localStorage.setItem(THEME_STORAGE_KEY, theme);
  } catch {
    // Storage blocked — the theme still applies for this session.
  }
}

function createThemeStore() {
  let current = resolveTheme(readStoredTheme(), systemPrefersDark());
  applyToDom(current);
  const store = writable<Theme>(current);

  // Internal (non-persisting) update — used when following OS changes.
  function apply(next: Theme): void {
    current = next;
    applyToDom(next);
    store.set(next);
  }

  // Follow OS-level changes while the user has no explicit preference.
  if (typeof window !== 'undefined' && typeof window.matchMedia === 'function') {
    try {
      const mql = window.matchMedia(DARK_QUERY);
      const onChange = (event: MediaQueryListEvent): void => {
        if (readStoredTheme() === null) {
          apply(event.matches ? 'dark' : 'light');
        }
      };
      if (typeof mql.addEventListener === 'function') {
        mql.addEventListener('change', onChange);
      }
    } catch {
      // matchMedia unavailable — static resolution only.
    }
  }

  return {
    subscribe: store.subscribe,
    /** Set an explicit user choice: apply, persist, notify. */
    set: (theme: Theme): void => {
      persist(theme);
      apply(theme);
    },
    /** Flip light/dark — the nav toggle's action. */
    toggle: (): void => {
      const next: Theme = current === 'dark' ? 'light' : 'dark';
      persist(next);
      apply(next);
    }
  };
}

/** The app-wide theme store. Subscribe with `$theme` in components. */
export const theme = createThemeStore();

/** Toggle helper exported for direct use (the nav button calls this). */
export function toggleTheme(): void {
  theme.toggle();
}