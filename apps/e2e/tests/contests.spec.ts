// Phase 31 spec: contests through the REAL UI — the lean lifecycle
// extension the phase spec asked for (create via the UI → add problem →
// publish → participate with REAL judging → standings → cancel). The
// API-level contract (the visibility rules, the edit rules, the tagging
// validation split, the FK stances, the leak pins, the standings
// aggregation + the live/final states + the opt-out rule + the F1 status
// guards) is pinned by apps/api/tests/phase31.rs + phase32.rs +
// apps/api/tests/schema.rs; this spec proves the USER-VISIBLE surface:
//
//   1. the /contests listing (the public nav link) + the create modal —
//      the schedule (datetime-local, local clock) + the draft landing on
//      the detail page;
//   2. the management surface: add the problem (slug form), publish
//      (the window is live — start in the past, end in 3h);
//   3. the statement page's "submit to this contest" offer (the live
//      contest includes the statement) → the submit page's tagging
//      checkbox (checked by default, ?contest= pre-selected) → a REAL
//      judged submission (100%);
//   4. the contest detail's participation count;
//   5. the STANDINGS (Phase 32): the LIVE board card (the Standings
//      heading + the Live badge + the caller's highlighted row + the
//      "Your rank: #1 — total 100.0%" strip) — checked in the UI AND at
//      the API layer (the F4 lesson: scoped to the run's contest, never
//      "the first row" on the shared volume — the board is
//      volume-independent: the contest is run-created, so the run user is
//      its only possible participant);
//   6. cancel (confirm) → the terminal badge — and the listing still
//      carries the (cancelled) contest for its creator.
//
// Plus the 375px check for the /contests routes (the practice-prefill
// spec's shape — API-seeded, no judging, fast).
//
// Isolation: the statement is run-created (publishStatementViaApi — the
// run-unique title/slug), the contest title is run-unique, and the
// identity is run-unique; every assertion is scoped to the run's
// statement/contest (never "the first row" on the shared volume — the
// stack persists data across runs). Judging is REAL (worker + sandbox)
// with the suite's generous budgets.
import { test, expect, type APIRequestContext, type Page } from '@playwright/test';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  ECHO_SOLUTION,
  loginViaUi,
  publishStatementViaApi,
  runSuffix
} from './helpers';

/** A Date → the `datetime-local` input's value (local time, no seconds —
 *  the same shape the create form's helper produces). */
function toLocalInput(d: Date): string {
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** Assert the page has no horizontal scroll at the current viewport (the
 *  ui-verification spec's shape, mirrored — the helper lives there, not in
 *  helpers.ts). */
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

test('contests: create → add problem → publish → participate → cancel', async ({
  page,
  request
}) => {
  const suffix = runSuffix();
  const statement = await publishStatementViaApi(suffix);
  // The publishStatementViaApi identity (mirrors its internals — the
  // suite's isolation contract: run-unique email/handle/password).
  const email = `e2e.browse.${suffix}@example.com`;
  const password = `e2e-password-${suffix}`;
  const contestTitle = `E2E Contest ${suffix}`;

  await loginViaUi(page, email, password);

  // ---- 1. the nav link + the listing ---------------------------------
  await expect(
    page
      .getByRole('navigation', { name: 'Primary' })
      .getByRole('link', { name: 'Contests' })
  ).toBeVisible();
  await page.goto('/contests');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Contests');

  // ---- 2. create via the UI (the window is LIVE right now: start in
  // the past, end in 3h — publishable + immediately open) --------------
  await page.getByRole('button', { name: 'Create contest' }).first().click();
  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeVisible();
  await dialog.getByLabel('Title').fill(contestTitle);
  await dialog
    .getByLabel('Starts at')
    .fill(toLocalInput(new Date(Date.now() - 5 * 60 * 1000)));
  await dialog
    .getByLabel('Ends at')
    .fill(toLocalInput(new Date(Date.now() + 3 * 60 * 60 * 1000)));
  await dialog.getByRole('button', { name: 'Create contest' }).click();

  // The new contest lands on its detail page (draft).
  await expect(page).toHaveURL(/\/contests\/[a-z0-9-]+$/);
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(contestTitle);
  await expect(page.locator('.contest-badges').getByText('Draft')).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Manage' })).toBeVisible();

  // ---- 3. the management surface: add the problem, publish ------------
  await page.getByLabel('Add a problem (statement slug)').fill(statement.slug);
  await page.getByRole('button', { name: 'Add problem' }).click();
  const problemRow = page.locator('.problem-row', { hasText: statement.title });
  await expect(problemRow).toBeVisible();
  await expect(page.locator('.contest-meta')).toContainText('1 problem');

  await page.getByRole('button', { name: 'Publish' }).click();
  await expect(page.locator('.contest-badges').getByText('Live')).toBeVisible();
  await expect(page.getByText('The window is open.')).toBeVisible();
  // The problem set + the window locked once published (the documented
  // edit rule — the add form is gone; the edit modal's window fields
  // disable).
  await expect(page.getByLabel('Add a problem (statement slug)')).toHaveCount(0);

  // ---- 4. the statement page offers the contest flow ------------------
  await page.goto(`/statements/${statement.slug}`);
  await expect(
    page.getByText('is live and includes this problem')
  ).toBeVisible();
  await page.getByRole('link', { name: `Submit to ${contestTitle}` }).click();
  await expect(page).toHaveURL(
    new RegExp(`/statements/${statement.slug}/submit\\?contest=`)
  );

  // The tagging checkbox (checked by default — the ?contest= param
  // pre-selected the contest) + the real judged upload.
  const tagCheckbox = page.getByLabel(
    /Count this submission toward the contest/
  );
  await expect(tagCheckbox).toBeChecked();
  const workdir = mkdtempSync(join(tmpdir(), 'prepass-e2e-'));
  try {
    const solutionPath = join(workdir, 'solution.py');
    writeFileSync(solutionPath, ECHO_SOLUTION);
    await page.setInputFiles('#source', solutionPath);
    await expect(page.getByText('Selected:')).toContainText('solution.py');
    await page.getByRole('button', { name: 'Submit for judging' }).click();

    // ---- 5. the results page polls to scored 100% (real judging) ------
    await expect(page).toHaveURL(/\/submissions\/[0-9a-f-]+$/);
    const statusBadge = page
      .locator('.results-head .pp-badge')
      .filter({ hasText: /^(scored|failed)$/ });
    await expect(statusBadge).toBeVisible({ timeout: 240_000 });
    await expect(statusBadge).toHaveText('scored');
    await expect(page.locator('.score-big')).toHaveText('100.0%');
  } finally {
    rmSync(workdir, { recursive: true, force: true });
  }

  // ---- 6. the contest detail carries the participation count ----------
  await page.goto('/contests');
  await page.getByRole('link', { name: contestTitle }).first().click();
  await expect(page).toHaveURL(/\/contests\/[a-z0-9-]+$/);
  await expect(page.getByText('your submissions: 1')).toBeVisible();

  // ---- 6b. the standings (Phase 32): the LIVE board + the caller's rank.
  // The UI card (the rendered surface): the Standings heading, the Live
  // badge, the caller's highlighted row + the "Your rank" strip.
  await expect(page.getByRole('heading', { name: 'Standings' })).toBeVisible();
  await expect(page.locator('.standings-card .pp-badge', { hasText: 'Live' })).toBeVisible();
  await expect(page.locator('.standings-card tr.row-you')).toBeVisible();
  await expect(page.locator('.your-rank')).toContainText('Your rank: #1');
  await expect(page.locator('.your-rank')).toContainText('100.0%');
  // The API layer (the F4 lesson — scoped to the RUN's contest, never "the
  // first row" on the shared volume): state live, the run user the only
  // participant at rank 1 with the real judged total (100.0). The `request`
  // fixture IS an APIRequestContext (the 375px test's pattern — baseURL
  // rides the config).
  const contestSlug = page.url().split('/contests/')[1].split(/[?#]/)[0];
  const loginRes = await request.post('/api/auth/login', {
    data: { email, password }
  });
  expect(loginRes.ok(), `login failed: ${await loginRes.text()}`).toBeTruthy();
  const { token } = await loginRes.json();
  const standingsRes = await request.get(`/api/contests/${contestSlug}/standings`, {
    headers: { Authorization: `Bearer ${token}` }
  });
  expect(standingsRes.ok(), `standings failed: ${await standingsRes.text()}`).toBeTruthy();
  const standings = await standingsRes.json();
  expect(standings.state).toBe('live');
  expect(standings.entries).toHaveLength(1);
  expect(standings.entries[0].rank).toBe(1);
  expect(standings.entries[0].total).toBe(100);
  expect(standings.entries[0].is_you).toBe(true);
  expect(standings.you.rank).toBe(1);
  expect(standings.you.total).toBe(100);
  expect(standings.participants).toBe(1);

  // ---- 7. cancel (confirm) → the terminal badge -----------------------
  page.once('dialog', (dialog) => void dialog.accept());
  await page.getByRole('button', { name: 'Cancel' }).click();
  await expect(page.locator('.contest-badges').getByText('Cancelled')).toBeVisible();
  // Terminal: the lifecycle controls are gone.
  await expect(page.getByRole('button', { name: 'Publish' })).toHaveCount(0);
  await expect(page.getByRole('heading', { name: 'Manage' })).toHaveCount(0);

  // ---- 8. the listing still carries the (cancelled) contest -----------
  await page.goto('/contests');
  const card = page.locator('.contest-card', { hasText: contestTitle });
  await expect(card).toBeVisible();
  await expect(card.locator('.pp-badge', { hasText: 'Cancelled' })).toBeVisible();
});

test('375px: /contests listing + detail render without horizontal scroll', async ({
  page,
  request
}) => {
  const suffix = runSuffix();
  const ctx: APIRequestContext = request;
  const statement = await publishStatementViaApi(suffix);

  // Seed a LIVE contest through the API (the page under test is the
  // 375px render, not the create flow — the main spec covers that).
  const email = `e2e.browse.${suffix}@example.com`;
  const password = `e2e-password-${suffix}`;
  const login = await ctx.post('/api/auth/login', { data: { email, password } });
  expect(login.ok(), `login failed: ${await login.text()}`).toBeTruthy();
  const { token } = await login.json();
  const authHeaders = { Authorization: `Bearer ${token}` };
  const contestTitle = `E2E Contest 375 ${suffix}`;
  const created = await ctx.post('/api/contests', {
    headers: authHeaders,
    data: {
      title: contestTitle,
      starts_at: new Date(Date.now() - 60 * 60 * 1000).toISOString(),
      ends_at: new Date(Date.now() + 2 * 60 * 60 * 1000).toISOString()
    }
  });
  expect(created.ok(), `create contest failed: ${await created.text()}`).toBeTruthy();
  const contest = await created.json();
  // The statement id: resolve via the public detail (publishStatementViaApi
  // returns {slug, title} only — the public detail 404s drafts/closed, so
  // the resolved id always satisfies the problems' visibility rule).
  const stmtDetail = await ctx
    .get(`/api/statements/${statement.slug}`)
    .then((r) => r.json());
  const added = await ctx.post(`/api/contests/${contest.slug}/problems`, {
    headers: authHeaders,
    data: { statement_id: stmtDetail.id }
  });
  expect(added.ok(), `add problem failed: ${await added.text()}`).toBeTruthy();
  const published = await ctx.post(`/api/contests/${contest.slug}/publish`, {
    headers: authHeaders
  });
  expect(published.ok(), `publish failed: ${await published.text()}`).toBeTruthy();

  await page.setViewportSize({ width: 375, height: 667 });
  await loginViaUi(page, email, password);

  // The listing — no horizontal page scroll.
  await page.goto('/contests');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Contests');
  await expect(page.getByRole('link', { name: contestTitle })).toBeVisible();
  await expectNoHorizontalScroll(page);

  // The detail (the manage card + the problem list + the window card are
  // the 375px risk surface here) — same check.
  await page.goto(`/contests/${contest.slug}`);
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(contestTitle);
  await expect(page.locator('.problem-row')).toContainText(statement.title);
  await expectNoHorizontalScroll(page);
});
