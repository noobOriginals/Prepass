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
//   2. the /leaderboards page (the nav link is a PUBLIC surface) lists
//     the user with the documented global total (the sum of per-statement
//     bests = 100.0% here — their only scored statement);
//   3. the opt-out round-trip through the REAL /account checkbox: after
//     opting out, the user STILL sees their own row + rank on the
//     statement page (the self view) with the explanatory note, while an
//     ANONYMOUS visitor sees the board empty (the run-unique statement
//     has no other participants — decisive even on a shared volume).
//
// Isolation: the fixture helper's identity is run-unique (runSuffix) and
// the statement is run-created, so the statement-board assertions are
// deterministic; the GLOBAL board is shared-volume-safe — every assertion
// is scoped to the run's handle (never "the first row").
import { test, expect } from '@playwright/test';
import {
  createScoredFixtureViaApi,
  goldenIdentity,
  loginViaUi,
  runSuffix
} from './helpers';

test('leaderboards: statement card + /leaderboards page + the opt-out round-trip', async ({
  page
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
  const globalRow = page.locator('tr', { hasText: fixture.handle });
  await expect(globalRow).toBeVisible();
  // The documented formula: the sum of per-statement bests — the fixture
  // user's only scored statement is a published+open 100%.
  await expect(globalRow).toContainText('100.0%');
  await expect(page.getByText(/Your rank: #\d+ — total 100\.0%/)).toBeVisible();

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

  // The opt-out also hides the user from the global board (public view).
  await page.goto('/leaderboards');
  await expect(page.locator('tr', { hasText: fixture.handle })).toHaveCount(0);
});