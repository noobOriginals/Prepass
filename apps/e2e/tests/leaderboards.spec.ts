// Phase 29 spec: leaderboards through the REAL UI — the lean extension the
// phase spec asked for (a fixture-driven card + page check, no new UI flow
// machinery). The API-level contract (best/latest tracking, the opt-out
// rule, the formula, the tie-breaks, the leak pins) is pinned by
// apps/api/tests/phase29.rs + apps/worker/tests/leaderboard.rs; this spec
// proves the USER-VISIBLE surface:
//
//   1. a scored fixture (register → author → publish → submit → REAL
//      judging → scored, all through the API — the ui-verification
//      fixture helper) puts a row on the statement page's Leaderboard
//      card: the user's handle links to their profile, the best/latest
//      cells render, and the "Your rank" strip highlights them;
//   2. the /leaderboards page (the nav link is a PUBLIC surface) renders +
//      the rank-agnostic "Your rank" strip carries the documented global
//      total (the sum of per-statement bests = 100.0% here — their only
//      scored statement); the ROW + the formula are asserted at the API
//      layer (GET /api/leaderboards?limit=50) — see the F4 note below;
//   3. the opt-out round-trip through the REAL /account checkbox: after
//      opting out, the user STILL sees their own row + rank on the
//      statement page (the self view) with the explanatory note, while an
//      ANONYMOUS visitor sees the board empty (the run-unique statement
//      has no other participants — decisive even on a shared volume) AND
//      the opted-out user is absent from the public global board (the API
//      check — decisive on any volume).
//
// Isolation: the fixture helper's identity is run-unique (runSuffix) and
// the statement is run-created, so the statement-board assertions are
// deterministic; the GLOBAL board is shared-volume-safe — every assertion
// is scoped to the run's handle (never "the first row").
//
// F4 (Phase 31 review carry-over — fixed here): the page's table renders
// the top 10 ONLY (the API's DEFAULT_LIMIT), and the fixture scores LAST
// among 100.0-ties (the earliest-achieved tie-break) — on a PERSISTENT
// local volume (10+ accumulated tied users) the fixture's row can fall
// OUTSIDE the rendered rows (CI wipes the volume, so CI was green; local
// `make e2e` failed deterministically). The row + formula checks therefore
// live at the API layer with ?limit=50 (MAX_LIMIT — the fixture is
// included regardless of how many tied users accumulated), and the UI
// keeps the rank-agnostic "Your rank: #N" strip (the caller's standing
// rides the DTO regardless of the cutoff). The spec is now
// volume-independent: it passes on fresh AND persistent volumes.
import { test, expect, type APIRequestContext } from '@playwright/test';
import {
  baseUrl,
  createScoredFixtureViaApi,
  goldenIdentity,
  loginViaUi,
  runSuffix
} from './helpers';

// The local apiJson shape — the same convention collections.spec.ts /
// discussions.spec.ts / practice-prefill.spec.ts use (helpers.ts keeps its
// own private copy).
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

// The global-board response shape (the fields this spec asserts — keep in
// sync with apps/web/src/lib/types.ts `GlobalLeaderboardResponse`).
interface GlobalBoardEntry {
  rank: number;
  handle: string;
  total: number;
  statements_scored: number;
  is_you: boolean;
}
interface GlobalBoard {
  entries: GlobalBoardEntry[];
  you: { rank: number; total: number } | null;
  participants: number;
}

test('leaderboards: statement card + /leaderboards page + the opt-out round-trip', async ({
  page,
  request
}) => {
  const suffix = runSuffix();
  const fixture = await createScoredFixtureViaApi(suffix);
  const identity = goldenIdentity(suffix);

  // The fixture was created through a bare API context — sign in through
  // the REAL UI first so every page below loads authenticated (the
  // "your rank" strip needs the caller's token; the opt-out round-trip
  // then runs on the same session).
  await loginViaUi(page, identity.email, identity.password);

  // ---- 1. the statement page carries the leaderboard card -------------
  await page.goto(`/statements/${fixture.slug}`);
  const card = page.locator('.stmt-card', { has: page.getByRole('heading', { name: 'Leaderboard' }) });
  await expect(card).toBeVisible();
  // The fixture user's row: handle → profile link, best/latest cells.
  const row = card.locator('tr', { hasText: fixture.handle });
  await expect(row).toBeVisible();
  await expect(row.locator('a', { hasText: fixture.handle })).toHaveAttribute(
    'href',
    `/u/${fixture.handle}`
  );
  await expect(row).toContainText('100.0%');
  // The "your rank" strip (the caller IS the top — and only — participant).
  await expect(card.getByText(/Your rank: #1 — best 100\.0%/)).toBeVisible();

  // ---- 2. the /leaderboards page (public nav surface) ------------------
  await expect(page.getByRole('navigation', { name: 'Primary' }).getByRole('link', { name: 'Leaderboards' })).toBeVisible();
  await page.goto('/leaderboards');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Leaderboards');
  // The rank-agnostic "your rank" strip — the caller's standing rides the
  // DTO regardless of the top-N cutoff (volume-independent; the F4 fix
  // keeps this UI check and moves the ROW/formula checks to the API).
  await expect(page.getByText(/Your rank: #\d+ — total 100\.0%/)).toBeVisible();

  // The ROW + the formula, at the API layer (the F4 fix): the page's table
  // renders the top 10 only, and the fixture scores LAST among 100.0-ties
  // (earliest-achieved) — on a persistent volume the fixture's row can fall
  // outside the rendered rows. ?limit=50 (MAX_LIMIT) includes the fixture
  // regardless of how many tied users accumulated — the assertion is
  // volume-independent.
  const board = await apiJson<GlobalBoard>(
    request,
    'GET',
    '/api/leaderboards?limit=50'
  );
  const entry = board.entries.find((e) => e.handle === fixture.handle);
  expect(
    entry,
    `the fixture must be on the global board (limit=50, participants=${board.participants})`
  ).toBeTruthy();
  // The documented formula: the sum of per-statement bests — the fixture
  // user's only scored statement is a published+open 100%.
  expect(Math.abs(entry!.total - 100.0)).toBeLessThan(1e-9);
  expect(entry!.statements_scored).toBe(1);
  expect(entry!.rank).toBeGreaterThanOrEqual(1);

  // ---- 3. the opt-out round-trip through the REAL /account page --------
  // (the same session — the login above already carried us in.)
  await page.goto('/account');
  const checkbox = page.getByLabel('Show me on public leaderboards');
  await expect(checkbox).toBeChecked();
  await checkbox.uncheck();
  await page.getByRole('button', { name: 'Save privacy setting' }).click();
  await expect(page.getByText('Privacy setting saved')).toBeVisible();
  await expect(checkbox).not.toBeChecked();

  // SELF VIEW: the opted-out user still sees their own row + rank, with
  // the explanatory note (their own data — the documented exception).
  await page.goto(`/statements/${fixture.slug}`);
  const selfRow = page.locator('.stmt-card tr', { hasText: fixture.handle });
  await expect(selfRow).toBeVisible();
  await expect(
    page.getByText("You're opted out of public leaderboards")
  ).toBeVisible();

  // PUBLIC VIEW: an anonymous visitor sees the board EMPTY — the opted-out
  // user is excluded and the run-unique statement has no other
  // participants (decisive on any volume).
  await page.evaluate(() => localStorage.clear());
  await page.goto(`/statements/${fixture.slug}`);
  await expect(page.getByText('No scores yet')).toBeVisible();

  // The opt-out also hides the user from the global board — the UI row
  // check (the rendered public surface) AND the API check at limit=50
  // (decisive on any volume: the opted-out user is absent from the public
  // board regardless of how many tied users accumulated — the same F4
  // reasoning as step 2).
  await page.goto('/leaderboards');
  await expect(page.locator('tr', { hasText: fixture.handle })).toHaveCount(0);
  const boardAfterOptOut = await apiJson<GlobalBoard>(
    request,
    'GET',
    '/api/leaderboards?limit=50'
  );
  expect(
    boardAfterOptOut.entries.find((e) => e.handle === fixture.handle),
    'the opted-out user must be absent from the public global board (limit=50)'
  ).toBeUndefined();
});
