// Phase 13 gate: theme resolution/persistence logic (#lib/theme.ts).
// The no-flash inline script in app.html is browser bootstrap that cannot
// import modules — it is verified structurally (built index.html head
// ordering) and behaviorally in the Phase 15 E2E suite. What IS testable
// here: the pure resolution contract, storage handling, the store, and the
// OS-follow behaviour.
import { beforeEach, describe, expect, it, vi } from 'vitest';

const STORAGE_KEY = 'prepass-theme';

// Controllable matchMedia stub — happy-dom's own implementation is not
// deterministic enough for these assertions. Returns the captured "change"
// listeners so tests can simulate OS-level theme flips.
function stubMatchMedia(matches: boolean): {
  listeners: Array<(event: { matches: boolean }) => void>;
} {
  const listeners: Array<(event: { matches: boolean }) => void> = [];
  const mql = {
    matches,
    media: '(prefers-color-scheme: dark)',
    onchange: null,
    addEventListener: vi.fn(
      (type: string, fn: (event: { matches: boolean }) => void) => {
        if (type === 'change') listeners.push(fn);
      }
    ),
    removeEventListener: vi.fn(),
    dispatchEvent: vi.fn(() => true)
  };
  Object.defineProperty(window, 'matchMedia', {
    configurable: true,
    writable: true,
    value: vi.fn(() => mql)
  });
  return { listeners };
}

// Fresh module instance per test (the store is a module singleton created
// at import time, reading storage/matchMedia then).
async function loadThemeModule(): Promise<typeof import('#lib/theme')> {
  vi.resetModules();
  return await import('#lib/theme');
}

function currentValue(mod: typeof import('#lib/theme')): string | undefined {
  let value: string | undefined;
  const unsubscribe = mod.theme.subscribe((v) => {
    value = v;
  });
  unsubscribe();
  return value;
}

beforeEach(() => {
  localStorage.clear();
  document.documentElement.removeAttribute('data-theme');
});

describe('resolveTheme (pure contract — mirrored by the app.html inline script)', () => {
  it('stored preference wins over the OS', async () => {
    const { resolveTheme } = await loadThemeModule();
    expect(resolveTheme('dark', false)).toBe('dark');
    expect(resolveTheme('light', true)).toBe('light');
  });

  it('follows the OS when nothing is stored', async () => {
    const { resolveTheme } = await loadThemeModule();
    expect(resolveTheme(null, true)).toBe('dark');
    expect(resolveTheme(null, false)).toBe('light');
  });
});

describe('readStoredTheme', () => {
  it('returns valid stored values and null otherwise', async () => {
    const { readStoredTheme } = await loadThemeModule();
    expect(readStoredTheme()).toBe(null);
    localStorage.setItem(STORAGE_KEY, 'dark');
    expect(readStoredTheme()).toBe('dark');
    localStorage.setItem(STORAGE_KEY, 'banana');
    expect(readStoredTheme()).toBe(null);
  });
});

describe('theme store', () => {
  it('initializes from a stored preference and applies data-theme to <html>', async () => {
    localStorage.setItem(STORAGE_KEY, 'dark');
    stubMatchMedia(false);
    const mod = await loadThemeModule();
    expect(currentValue(mod)).toBe('dark');
    expect(document.documentElement.getAttribute('data-theme')).toBe('dark');
  });

  it('follows prefers-color-scheme when no preference is stored', async () => {
    stubMatchMedia(true);
    const mod = await loadThemeModule();
    expect(currentValue(mod)).toBe('dark');
    expect(document.documentElement.getAttribute('data-theme')).toBe('dark');
  });

  it('defaults to light when there is neither preference nor OS signal', async () => {
    stubMatchMedia(false);
    const mod = await loadThemeModule();
    expect(currentValue(mod)).toBe('light');
    expect(document.documentElement.getAttribute('data-theme')).toBe('light');
  });

  it('toggleTheme flips the theme, persists it, and updates <html>', async () => {
    localStorage.setItem(STORAGE_KEY, 'light');
    stubMatchMedia(false);
    const mod = await loadThemeModule();
    mod.toggleTheme();
    expect(currentValue(mod)).toBe('dark');
    expect(localStorage.getItem(STORAGE_KEY)).toBe('dark');
    expect(document.documentElement.getAttribute('data-theme')).toBe('dark');
    mod.toggleTheme();
    expect(currentValue(mod)).toBe('light');
    expect(localStorage.getItem(STORAGE_KEY)).toBe('light');
  });

  it('theme.set persists an explicit choice (overriding the OS preference)', async () => {
    stubMatchMedia(true); // OS says dark…
    const mod = await loadThemeModule();
    expect(currentValue(mod)).toBe('dark');
    mod.theme.set('light');
    expect(currentValue(mod)).toBe('light');
    expect(localStorage.getItem(STORAGE_KEY)).toBe('light');
    expect(document.documentElement.getAttribute('data-theme')).toBe('light');
  });

  it('follows OS changes while no preference is stored — without persisting', async () => {
    const { listeners } = stubMatchMedia(false);
    const mod = await loadThemeModule();
    expect(currentValue(mod)).toBe('light');

    // OS flips to dark → the store follows, but nothing is written to
    // localStorage (the user never made an explicit choice).
    for (const fn of listeners) fn({ matches: true });
    expect(currentValue(mod)).toBe('dark');
    expect(document.documentElement.getAttribute('data-theme')).toBe('dark');
    expect(localStorage.getItem(STORAGE_KEY)).toBe(null);
  });

  it('ignores OS changes once the user has an explicit preference', async () => {
    const { listeners } = stubMatchMedia(false);
    const mod = await loadThemeModule();
    mod.theme.set('light'); // explicit choice recorded

    for (const fn of listeners) fn({ matches: true });
    expect(currentValue(mod)).toBe('light');
    expect(document.documentElement.getAttribute('data-theme')).toBe('light');
    expect(localStorage.getItem(STORAGE_KEY)).toBe('light');
  });
});