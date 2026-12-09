import { svelte } from '@sveltejs/vite-plugin-svelte';
import { defineConfig } from 'vitest/config';

// Phase 13 vitest gate — unit tests for the frontend infrastructure
// (markdown sanitization, theme resolution) plus jsdom-mount component
// tests (Modal). DOM tests run under jsdom: DOMPurify needs a
// spec-compliant DOM, and jsdom is its reference implementation
// (happy-dom's DOMParser mis-parses inputs for DOMPurify — tags get
// unwrapped instead of sanitized, which would silently pass nothing).
// The svelte plugin compiles .svelte files for the mount tests; pure-TS
// tests are unaffected. Run via `make web-test` (pnpm --dir apps/web
// test) — wired into `make check`, the pre-push hook, and CI `web`.
export default defineConfig({
  plugins: [svelte()],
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