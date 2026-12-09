import { svelte } from '@sveltejs/vite-plugin-svelte';
import type { Plugin } from 'vite';
import { defineConfig } from 'vitest/config';

// Kit virtual modules ($app/*) only resolve under the kit vite plugin, which
// this config deliberately does NOT use (plain svelte() keeps the unit-test
// pipeline lean — see below). This tiny plugin resolves `$app/state` to an
// inert, MUTABLE stub so unit tests can render kit-dependent components
// (e.g. src/routes/+error.svelte) without the full kit pipeline: tests
// `import { page } from '$app/state'` (same module instance the component
// gets), set the fields they need, then mount. No existing test imports
// $app/* — the plugin is inert for them.
const appStateStub: Plugin = {
  name: 'prepass-app-state-stub',
  resolveId(id) {
    if (id === '$app/state') return '\0prepass-app-state-stub';
    return null;
  },
  load(id) {
    if (id === '\0prepass-app-state-stub') {
      return 'export const page = {};\n';
    }
    return null;
  }
};

// Phase 13 vitest gate — unit tests for the frontend infrastructure
// (markdown sanitization, theme resolution) plus jsdom-mount component
// tests (Modal, +error). DOM tests run under jsdom: DOMPurify needs a
// spec-compliant DOM, and jsdom is its reference implementation
// (happy-dom's DOMParser mis-parses inputs for DOMPurify — tags get
// unwrapped instead of sanitized, which would silently pass nothing).
// The svelte plugin compiles .svelte files for the mount tests; pure-TS
// tests are unaffected. Run via `make web-test` (pnpm --dir apps/web
// test) — wired into `make check`, the pre-push hook, and CI `web`.
export default defineConfig({
  plugins: [appStateStub, svelte()],
  // Svelte 5's `mount()` lives in the CLIENT build of the package; vitest's
  // module runner resolves through the SSR pipeline, which would pick the
  // server build (where mount throws lifecycle_function_unavailable). The
  // browser condition steers export resolution to the client build.
  resolve: {
    conditions: ['browser']
  },
  ssr: {
    resolve: {
      conditions: ['browser']
    }
  },
  test: {
    environment: 'jsdom',
    include: ['src/**/*.test.ts']
  }
});