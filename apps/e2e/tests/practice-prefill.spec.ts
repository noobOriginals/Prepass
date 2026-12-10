// Phase 30 supplementary spec (added at review time): the TWO verification
// gaps the phase's own spec + the ui-verification spec left open:
//
//   1. the `?collection=` PREFILL path of the /practice start form — the
//      main practice.spec.ts drives the search-pick path only, so the
//      collection pages' "Practice these problems" button (the prefill) had
//      no browser-level coverage. This spec seeds a collection through the
//      API, opens the hub with the prefill parameter, and starts the session
//      from the PREFILLED problems (the API is authoritative — a broken
//      prefill would fail the start with 400/404 here);
//   2. the /practice routes at 375px — ui-verification.spec.ts predates the
//      phase, so the hub + the session detail get the suite's horizontal-
//      scroll check (the same `expectNoHorizontalScroll` shape).
//
// Isolation: run-unique identity + statement + collection (never ambient
// data; every assertion is scoped to the run's titles). NO judging here
// (session start is API-only — no upload, no worker needed), so this spec
// stays fast and flake-free.
import { test, expect, type APIRequestContext, type Page } from '@playwright/test';
import { baseUrl, loginViaUi, runSuffix, STATEMENT_MD } from './helpers';

// The local apiJson shape — the same convention collections.spec.ts /
// discussions.spec.ts use (helpers.ts keeps its own private copy).
async function apiJson<T>(
  ctx: APIRequestContext,
  method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE',
  path: string,
  options: { data?: unknown; token?: string } = {}
): Promise<T> {
  const headers: Record<string, string> = {};
  if (options.token) headers['Authorization'] = `Bearer ${options.token}`;
  const res = await ctx.fetch(`${baseUrl()}${path}`, {
    method,
    data: options.data as never,
    headers
  });
  const text = await res.text();
  if (!res.ok()) {
    throw new Error(`${method} ${path} → HTTP ${res.status}: ${text.slice(0, 300)}`);
  }
  return (text ? JSON.parse(text) : null) as T;
}

// The ui-verification.spec.ts horizontal-scroll check (same rule).
async function expectNoHorizontalScroll(page: Page): Promise<void> {
  const metrics = await page.evaluate(() => ({
    scrollWidth: document.documentElement.scrollWidth,
    innerWidth: window.innerWidth
  }));
  expect(
    metrics.scrollWidth,
    `horizontal page scroll: scrollWidth ${metrics.scrollWidth} > innerWidth ${metrics.innerWidth}`
  ).toBeLessThanOrEqual(metrics.innerWidth);
}

/** Register + publish ONE statement through the API (the suite's isolation
 *  contract — a run-unique identity + statement per test). Returns the
 *  credentials + the statement's slug/id/title. */
async function setupRunUser(ctx: APIRequestContext, suffix: string, kind: string) {
  const email = `e2e.${kind}.${suffix}@example.com`;
  const handle = `e2e${kind}_${suffix}`;
  const password = `e2e-password-${suffix}`;
  const title = `E2E ${kind} ${suffix}`;
  const slug = `e2e-${kind}-${suffix}`;

  const registered = await apiJson<{ token: string }>(ctx, 'POST', '/api/auth/register', {
    data: { email, password, handle }
  });
  const token = registered.token;
  const subtask = (input: string) => ({
    is_example: false,
    weight: 1,
    time_target_ms: 1000,
    time_limit_ms: 5000,
    memory_limit_mb: 256,
    comparison: 'exact',
    input_text: input,
    expected_output: input
  });
  const created = await apiJson<{ id: string; slug: string }>(ctx, 'POST', '/api/statements', {
    token,
    data: {
      title,
      statement_md: STATEMENT_MD,
      language: 'python',
      io_mode: 'stdin',
      subtasks: [
        { ...subtask(`example-${slug}`), is_example: true },
        subtask(`hidden-${slug}`)
      ]
    }
  });
  await apiJson(ctx, 'POST', `/api/author/statements/${created.slug}/publish`, { token });
  return { email, password, token, statementId: created.id, slug: created.slug, title };
}

test('practice: the ?collection= prefill seeds the start form and starts the session', async ({
  page,
  request
}) => {
  const suffix = runSuffix();
  const ctx: APIRequestContext = request;
  const user = await setupRunUser(ctx, suffix, 'prefill');

  // A collection over the run's statement (the API path — the same endpoints
  // the collection pages drive).
  const collection = await apiJson<{ slug: string }>(ctx, 'POST', '/api/collections', {
    token: user.token,
    data: { title: `E2E Prefill Pack ${suffix}` }
  });
  await apiJson(ctx, 'POST', `/api/collections/${collection.slug}/items`, {
    token: user.token,
    data: { statement_id: user.statementId }
  });

  // ---- the hub WITH the prefill parameter -------------------------------
  await loginViaUi(page, user.email, user.password);
  await page.goto(`/practice?collection=${encodeURIComponent(collection.slug)}`);

  // The start form (no active session) + the prefill landed in the picker.
  await expect(page.getByRole('heading', { name: 'Start a practice session' })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Pick problems (1/20)' })).toBeVisible();
  await expect(page.locator('.picked-list')).toContainText(user.title);

  // ---- starting works from the PREFILLED problems ------------------------
  // (the API validates the picked slugs — a broken prefill would 400/404
  // here and the form would keep showing its error alert.)
  await page.getByRole('button', { name: 'Start session' }).click();
  await expect(page).toHaveURL(/\/practice\/sessions\/[0-9a-f-]+$/);
  await expect(page.getByRole('heading', { name: 'Practice session' })).toBeVisible();
  await expect(page.locator('.ps-item')).toContainText(user.title);
});

test('375px: /practice hub + session detail render without horizontal scroll', async ({
  page,
  request
}) => {
  const suffix = runSuffix();
  const ctx: APIRequestContext = request;
  const user = await setupRunUser(ctx, suffix, 'practice375');

  // A session to render (started through the API — the page under test is
  // the DETAIL view; the hub shows the same card for the active session).
  const session = await apiJson<{ id: string }>(ctx, 'POST', '/api/practice/sessions', {
    token: user.token,
    data: { time_budget_minutes: 30, statement_slugs: [user.slug] }
  });

  await page.setViewportSize({ width: 375, height: 667 });
  await loginViaUi(page, user.email, user.password);

  // The hub (the active-session card) — no horizontal page scroll.
  await page.goto('/practice');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Practice');
  await expect(page.locator('.ps-item')).toContainText(user.title);
  await expectNoHorizontalScroll(page);

  // The session detail — same check (the summary table only exists once
  // summarized; the active card is the 375px risk surface here).
  await page.goto(`/practice/sessions/${session.id}`);
  await expect(page.getByRole('heading', { name: 'Practice session' })).toBeVisible();
  await expect(page.locator('.ps-item')).toContainText(user.title);
  await expectNoHorizontalScroll(page);
});