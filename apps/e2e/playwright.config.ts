import { fileURLToPath } from 'node:url';
import { defineConfig, devices } from '@playwright/test';

// Browser location: `make e2e-browser` (and scripts/e2e.sh) install chromium
// into apps/e2e/.playwright-browsers — sandboxed dev machines cannot write
// the default ~/.cache / ~/Library/Caches locations. Default the registry at
// that directory when the caller hasn't set PLAYWRIGHT_BROWSERS_PATH
// (an explicit env value always wins). The registry resolves the path
// lazily at browser launch, so setting it here (before any launch) applies.
process.env.PLAYWRIGHT_BROWSERS_PATH ??= fileURLToPath(
  new URL('./.playwright-browsers', import.meta.url)
);

// Prepass browser E2E (Phase 15).
//
// Drives the REAL production stack (deploy/docker-compose.yml) through the
// real UI — no mocks, no dev server. The stack is SHARED across specs, so:
//   - workers: 1 + fullyParallel: false — one browser at a time. The specs
//     still isolate themselves (unique emails/slugs/subtask payloads per
//     run, own users, no global mutations), but serial execution keeps the
//     shared Postgres/Redis/Docker load — and the failure logs — sane.
//   - Generous timeouts: judging is REAL (worker + Docker sandbox, ~1-5 s
//     per subtask; the python image is pulled on demand on a cold host).
//
// Run it via `make e2e` (full lifecycle: renders deploy/.env if missing,
// deploy-up, seeds the e2e admin, tests, tears down) or point it at an
// already-running stack with E2E_BASE_URL.
//
// Env:
//   E2E_BASE_URL       stack base URL (default http://127.0.0.1:8080)
//   E2E_ADMIN_EMAIL    seeded e2e admin email (default e2e-admin@prepass.local)
//   E2E_ADMIN_PASSWORD seeded e2e admin password (default: throwaway — see
//                      scripts/e2e.sh; override for non-throwaway stacks)

const BASE_URL = process.env.E2E_BASE_URL ?? 'http://127.0.0.1:8080';

export default defineConfig({
  testDir: './tests',
  fullyParallel: false,
  workers: 1,
  forbidOnly: !!process.env.CI,
  // No retries on purpose: a red E2E run is a signal (the suite is
  // deterministic by design — unique per-run identities, real judging with
  // generous budgets). Retries would mask regressions.
  retries: 0,
  // One golden-path test = register → author → publish → submit → judged →
  // asserted; judging (incl. a cold sandbox image pull) owns most of it.
  timeout: 420_000,
  expect: {
    // Web-first assertions retry; the results/curation pages poll while the
    // worker judges, so assertions get real headroom (per-assertion override
    // where needed).
    timeout: 20_000
  },
  reporter: [
    ['list'],
    ['html', { open: 'never', outputFolder: 'playwright-report' }]
  ],
  outputDir: 'test-results',
  use: {
    baseURL: BASE_URL,
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
    actionTimeout: 30_000,
    navigationTimeout: 60_000
  },
  projects: [
    {
      name: 'chromium',
      use: {
        ...devices['Desktop Chrome'],
        // Use the full Chromium binary in new-headless mode instead of the
        // bundled headless-shell build. The headless shell produces NO
        // animation frames in some environments (observed on sandboxed
        // macOS/OrbStack hosts: requestAnimationFrame never fires, not even
        // on about:blank) — and every Playwright click waits for the target
        // to be "stable" across two rAF ticks, so with the headless shell
        // every click deadlocks until timeout. The new-headless Chromium
        // fires rAF in every environment tested; pinning it keeps local, CI
        // and debugging runs identical. (Verified: rAF FIRED on channel
        // 'chromium', TIMEOUT on the headless shell default.)
        channel: 'chromium'
      }
    }
  ],
  globalSetup: './tests/global-setup.ts'
});