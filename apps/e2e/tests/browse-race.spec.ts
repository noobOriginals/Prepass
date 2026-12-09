// Phase 22 review — browse URL-state race regressions.
//
// Two defects in the browse page's URL-state machinery (statements/
// +page.svelte), both traced to URL writes that escape the component's
// control state / lifecycle:
//
//  1. TAB/FILTER RACE (observed as a ui-verification.spec.ts failure under
//     suite load; mechanism traced in code). While a self-initiated goto
//     is IN FLIGHT, `page.url` lags the controls: syncUrl's no-op guard
//     compares against the STALE url, so a second selection inside the
//     window never reaches the URL — and when the first goto completes,
//     the fetch effect re-syncs the controls FROM the stale URL, silently
//     reverting the user's latest selection (it stays reverted — nothing
//     re-triggers). Test 1 below presses ArrowRight+ArrowLeft back-to-back
//     under CPU throttle and pins the contract: the LAST selection wins,
//     the URL converges, and the panel reloads for the settled state.
//
//  2. ORPHANED DEBOUNCE TIMER HIJACK (deterministic — reproduced 3/3
//     pre-fix). The search debounce timer is not cleaned up on component
//     destroy: type into the search box, click a statement card within
//     300 ms → the timer fires AFTER the component unmounted →
//     applySearch → syncUrl → goto(REPLACE) yanks the user from the
//     statement page back to /statements?q=… — and the replace entry
//     means BACK cannot return to the page they clicked.
//
// The fixes (the onDestroy + card-click timer cancel; the
// createBrowseUrlSync self-write guard) are pinned by the three tests
// below: test 2 failed deterministically pre-fix; test 3 exercises the
// cleanup for NON-card navigation; test 1 pins the convergence contract.
//
// Fresh-volume independence (CI fix): tests 1 + 3 accept the empty state
// (`.pp-empty`), so they need no data. Test 2 NEEDS a card — it
// self-provisions one through the API (`publishStatementViaApi`) instead
// of relying on ambient statements: CI wipes the production volume
// (`down -v`), and this spec runs alphabetically before any spec that
// creates a statement.
import { test, expect } from '@playwright/test';
import { publishStatementViaApi, runSuffix } from './helpers';

test('browse tabs: rapid ArrowRight+ArrowLeft — the last selection wins (no stale-URL revert)', async ({
  page
}) => {
  // Widen the navigation window: the original failure surfaced only under
  // suite load (a slow same-route goto). A 20x CPU throttle makes the
  // in-flight window deterministic for the keypress pair. (Chromium-only
  // CDP; the suite is chromium-only.)
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Emulation.setCPUThrottlingRate', { rate: 20 });

  await page.goto('/statements');
  const tablist = page.getByRole('tablist', { name: 'Statement categories' });
  const curated = tablist.getByRole('tab', { name: 'Curated' });
  const userCreated = tablist.getByRole('tab', { name: 'User-created' });

  await expect(curated).toHaveAttribute('aria-selected', 'true');

  // Two selections inside ONE navigation window — no await between them.
  await curated.focus();
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('ArrowLeft');
  // The race is over (both handlers ran inside the throttled window);
  // restore full speed so the convergence assertions stay snappy.
  await cdp.send('Emulation.setCPUThrottlingRate', { rate: 1 });

  // The last selection (Curated) must win and STAY selected; the URL must
  // converge to the default view (the search-free /statements).
  await expect(curated, 'Curated must end up selected').toHaveAttribute('aria-selected', 'true');
  await expect(userCreated, 'User-created must not be left selected').toHaveAttribute(
    'aria-selected',
    'false'
  );
  await expect(curated).toBeFocused();
  await expect(page).toHaveURL(/\/statements$/);
  // The panel must reload for the settled state (cards or empty state).
  await expect(page.locator('a.card-link, .pp-empty').first()).toBeVisible();
});

test('browse search: typing then clicking a card within the debounce window is not hijacked', async ({
  page
}) => {
  // Self-contained on a FRESH volume: publish a statement through the API
  // so browse is guaranteed ≥1 card (CI wipes the volume; this spec must
  // not depend on ambient data). The card is scoped to the fixture's
  // unique title — the suite's isolation contract, never "the first row".
  const fixture = await publishStatementViaApi(runSuffix());

  await page.goto('/statements');
  // API-created statements are user-created — switch to that tab.
  await page.getByRole('tab', { name: 'User-created' }).click();
  const firstCard = page
    .locator('a.card-link')
    .filter({ hasText: fixture.title })
    .first();
  await expect(firstCard, 'the API-published fixture must appear in browse').toBeVisible({
    timeout: 15_000
  });
  const href = (await firstCard.getAttribute('href')) as string; // captured BEFORE typing

  await firstCard.focus(); // pre-warm the click target
  await page.getByLabel('Search').fill('zzz-no-match-xyz'); // starts the 300 ms timer
  await firstCard.click({ force: true, timeout: 3000 }); // lands INSIDE the debounce window
  await page.waitForTimeout(1500); // the orphaned timer + any hijack goto must have landed

  // The user clicked a statement — they must STAY on it. (Pre-fix this
  // fails: the URL is yanked back to /statements?q=zzz-no-match-xyz by the
  // post-unmount timer's replace-goto.)
  expect(page.url(), `yanked back? url=${page.url()} wanted=…${href}`).toContain(href);
});

test('browse: typing then clicking ANY nav link is not hijacked (pins the onDestroy cleanup)', async ({
  page
}) => {
  // The card-link onclick cancel covers CARD links only; this pins the
  // onDestroy cleanup for NON-card navigation: the timer must not outlive
  // the component. On an idle machine the nav-link navigation lands well
  // inside the debounce remainder, so the timer fires POST-unmount — if the
  // onDestroy cleanup were removed, it would hijack this navigation too
  // (the same supersede-goto mechanism as the card hijack above).
  await page.goto('/statements');
  await page.waitForSelector('a.card-link, .pp-empty', { timeout: 15000 });

  await page.getByLabel('Search').fill('zzz-no-match-xyz'); // starts the 300 ms timer
  await page.locator('.brand').click({ force: true, timeout: 3000 });
  await page.waitForTimeout(1500); // the timer + any hijack goto must have landed

  // Base-URL agnostic: the landing must be the site root, never browse.
  expect(new URL(page.url()).pathname, `hijacked? url=${page.url()}`).toBe('/');
});