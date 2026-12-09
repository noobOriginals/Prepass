// Phase 13 review (optional ii) — drift guard for the documented duplication
// between the no-flash inline theme script (src/app.html) and #lib/theme.ts.
//
// The inline script cannot import modules pre-boot, so the resolution logic
// is duplicated by necessity (stored → prefers-color-scheme → light). These
// assertions pin the contract so the two can never drift silently:
//  - same localStorage key as theme.ts's THEME_STORAGE_KEY,
//  - same resolution order (storage read BEFORE matchMedia, light as floor),
//  - the script applies the result to <html data-theme> and sits in <head>
//    before %sveltekit.head% (where stylesheets land) — the no-flash proof.
import { describe, expect, it } from 'vitest';
import appHtml from '../app.html?raw';
import { THEME_STORAGE_KEY, resolveTheme } from '#lib/theme';

/** The inline theme bootstrap from app.html (the source file's ONLY inline
 *  <script> — the SvelteKit boot script is injected at build time). */
function inlineThemeScript(): string {
  const re = /<script>([\s\S]*?)<\/script>/g;
  const matches: string[] = [];
  let m: RegExpExecArray | null;
  while ((m = re.exec(appHtml)) !== null) matches.push(m[1]);
  expect(matches.length, 'app.html should contain exactly one inline script').toBe(1);
  return matches[0];
}

describe('app.html theme bootstrap ↔ #lib/theme.ts sync', () => {
  it('uses the same storage key as the theme module', () => {
    const script = inlineThemeScript();
    expect(script).toContain(`localStorage.getItem('${THEME_STORAGE_KEY}')`);
  });

  it('resolves in the same order: stored → prefers-color-scheme → light', () => {
    const script = inlineThemeScript();
    const storedPos = script.indexOf('localStorage.getItem');
    const osPos = script.indexOf('matchMedia');
    // The LAST 'light' is the final fallback in `dark ? 'dark' : 'light'`
    // (the first occurrence is the validity guard `theme !== 'light'`).
    const fallbackPos = script.lastIndexOf("'light'");
    expect(storedPos).toBeGreaterThanOrEqual(0);
    expect(osPos).toBeGreaterThan(storedPos); // storage read first
    expect(fallbackPos).toBeGreaterThan(osPos); // light is the last resort

    // The module's pure contract (theme.test.ts pins its behaviour) agrees
    // with the order the inline script implements.
    expect(resolveTheme('dark', false)).toBe('dark');
    expect(resolveTheme(null, true)).toBe('dark');
    expect(resolveTheme(null, false)).toBe('light');
  });

  it('applies the result to <html data-theme> before any stylesheet', () => {
    const script = inlineThemeScript();
    expect(script).toContain('document.documentElement.setAttribute');
    expect(script).toContain('data-theme');

    // Structural no-flash proof: the script precedes %sveltekit.head%,
    // which is where the built stylesheets are injected.
    const scriptPos = appHtml.indexOf('<script>');
    const headSlotPos = appHtml.indexOf('%sveltekit.head%');
    expect(scriptPos).toBeGreaterThanOrEqual(0);
    expect(headSlotPos).toBeGreaterThan(scriptPos);
  });
});