// Phase 15 review — +error.svelte status-wiring coverage.
//
// Pins the Phase 15 fix: the page reads status/error from the `$app/state`
// page store. SvelteKit 3.5's client runtime (src/runtime/components/
// root.svelte) forwards only {data, form, params, error} to route components
// — there is no `status` prop — so the previous prop-based read left the
// 404 branch dead (undefined === 404 is never true).
//
// The 404 branch is ALSO proven end-to-end by the E2E suite (apps/e2e
// ui-verification spec: unknown route → "Page not found" + CTAs). This file
// pins what E2E cannot reach against the production stack — the 500-class
// render-error branches and the status-line fallback — so neither branch can
// rot unnoticed again.
//
// Mounted under jsdom via Svelte 5's `mount()`, same pattern as the Modal
// tests. `$app/state` is a kit virtual module (no kit vite plugin under
// vitest) — vitest.config.ts resolves it to an inert mutable stub, so the
// test imports the SAME module instance the component gets and sets the
// fields before each mount ($derived evaluates at first render).
import { mount, tick, unmount } from 'svelte';
import { afterEach, describe, expect, it } from 'vitest';
import { page } from '$app/state';

// The stub is a bare `{}` at runtime; under svelte-check `$app/state` has
// kit's real types. The double cast keeps both views happy.
const pageState = page as unknown as {
  status?: number;
  error?: Error | null;
};

import ErrorPage from './+error.svelte';

let mounted: unknown = null;
let target: HTMLElement | null = null;

async function mountPage(): Promise<HTMLElement> {
  target = document.createElement('div');
  document.body.append(target);
  mounted = mount(ErrorPage, { target });
  await tick(); // let mount-time effects run
  return target;
}

function text(el: HTMLElement, selector: string): string {
  return el.querySelector(selector)?.textContent?.trim() ?? '';
}

afterEach(() => {
  if (mounted !== null) {
    unmount(mounted as Parameters<typeof unmount>[0]);
    mounted = null;
  }
  target?.remove();
  target = null;
  delete pageState.status;
  delete pageState.error;
});

describe('+error.svelte ($app/state wiring)', () => {
  it('renders the 404 branch for page.status 404', async () => {
    pageState.status = 404;
    pageState.error = null;
    const el = await mountPage();
    expect(text(el, 'h1')).toBe('Page not found');
    expect(text(el, '.error-page__status')).toBe('404');
    expect(text(el, '.muted')).toContain('may have been moved');
  });

  it('renders the render-error branch with the error message (500)', async () => {
    pageState.status = 500;
    pageState.error = new Error('boom during render');
    const el = await mountPage();
    expect(text(el, 'h1')).toBe('Something went wrong');
    expect(text(el, '.error-page__status')).toBe('500');
    expect(text(el, '.muted')).toBe('boom during render');
  });

  it('falls back to the generic message when the error carries none', async () => {
    pageState.status = 500;
    pageState.error = null;
    const el = await mountPage();
    expect(text(el, 'h1')).toBe('Something went wrong');
    expect(text(el, '.error-page__status')).toBe('500');
    expect(text(el, '.muted')).toBe(
      'An unexpected error occurred while rendering this page.'
    );
  });

  it('shows "Error" when the page store carries no status', async () => {
    // no status set — the status line must fall back to "Error"
    const el = await mountPage();
    expect(text(el, '.error-page__status')).toBe('Error');
    expect(text(el, 'h1')).toBe('Something went wrong');
  });

  it('renders both CTAs (home + browse)', async () => {
    pageState.status = 404;
    const el = await mountPage();
    const hrefs = Array.from(el.querySelectorAll('a')).map((a) =>
      a.getAttribute('href')
    );
    expect(hrefs).toContain('/');
    expect(hrefs).toContain('/statements');
  });
});