// Phase 13/14 deferred browser verifications (Phase 15 closes the loop —
// the Phase 14 tracker explicitly deferred these to the Playwright harness):
//
//   1. Unknown route → custom 404 (+error.svelte "Page not found" + home CTA).
//   2. 375px viewport: landing / browse / statement / results render with NO
//      horizontal page scroll; mobile nav hamburger opens, links show,
//      Escape closes (and refocuses the toggle), link click closes.
//   3. Dark mode: the nav toggle persists across reload (localStorage
//      `prepass-theme` + `data-theme` attribute + rendered background).
//   4. Modal focus trap in a real browser (the admin reset modal): focus
//      moves inside, Tab/Shift+Tab stay trapped, Escape closes. The
//      confirmation phase is opened and cancelled — no reset is ever
//      executed, so no shared/fixture user's password changes.
//   5. Tabs roving-tabindex keyboard navigation on the browse tabs
//      (ArrowLeft/Right move AND activate, Home/End jump).
//
// Fixture data (a scored submission for the 375px results check + a user row
// for the admin modal check) is created through the API in beforeAll — the
// UI flows themselves are the golden/curation specs' job; this file stays
// lean. All identities are run-unique.
import { test, expect, type Page } from '@playwright/test';
import {
  adminCredentials,
  createScoredFixtureViaApi,
  loginViaUi,
  runSuffix,
  type ApiFixture
} from './helpers';

let fixture: ApiFixture;

test.beforeAll(async () => {
  fixture = await createScoredFixtureViaApi(runSuffix());
});

/** Assert the page has no horizontal scroll at the current viewport. */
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

test('unknown route renders the custom 404 with a home CTA', async ({ page }) => {
  await page.goto(`/no-such-route-${runSuffix()}`);
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Page not found');
  await expect(page.getByText('404')).toBeVisible();
  const home = page.getByRole('link', { name: 'Back to home' });
  await expect(home).toBeVisible();
  await home.click();
  await expect(page).toHaveURL(/\/$/);
  await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
});

test('375px: no horizontal scroll on landing/browse/statement/results + mobile nav works', async ({
  page
}) => {
  await page.setViewportSize({ width: 375, height: 667 });
  // The results page is owner-only — boot the fixture user's session.
  await page.addInitScript((token) => {
    window.localStorage.setItem('prepass.token', token);
  }, fixture.token);

  // ---- no horizontal page scroll on the four golden pages ----------------
  const pages = [
    ['landing', '/'],
    ['browse', '/statements'],
    ['statement', `/statements/${fixture.slug}`],
    ['results', `/submissions/${fixture.submissionId}`]
  ] as const;
  for (const [name, path] of pages) {
    await page.goto(path);
    // Let the page settle (data-loaded state, not just the shell).
    await expect(page.locator('main')).toBeVisible();
    await expectNoHorizontalScroll(page);
  }

  // The results page really rendered its data (not a redirect/login bounce).
  await page.goto(`/submissions/${fixture.submissionId}`);
  await expect(page.locator('.results-head')).toContainText('scored');
  await expectNoHorizontalScroll(page);

  // ---- mobile nav: hamburger visible, opens, Escape closes + refocuses ----
  await page.goto('/');
  const burger = page.locator('.nav-burger');
  await expect(burger).toBeVisible();
  await expect(burger).toHaveAttribute('aria-expanded', 'false');

  await burger.click();
  await expect(burger).toHaveAttribute('aria-expanded', 'true');
  const menu = page.locator('#primary-nav');
  await expect(menu).toBeVisible();
  await expect(page.getByRole('link', { name: 'Browse', exact: true }).first()).toBeVisible();

  // Escape closes the menu and returns focus to the toggle.
  await page.keyboard.press('Escape');
  await expect(menu).toBeHidden();
  await expect(burger).toBeFocused();

  // Clicking a link closes the menu (and navigates).
  await burger.click();
  await expect(menu).toBeVisible();
  await page.getByRole('link', { name: 'Browse', exact: true }).first().click();
  await expect(page).toHaveURL(/\/statements$/);
  await expect(menu).toBeHidden();
});

test('dark mode: toggle persists across reload (storage + attribute + render)', async ({
  page
}) => {
  await page.goto('/');
  await expect(page.locator('main')).toBeVisible();

  const readTheme = () =>
    page.evaluate(() => ({
      attribute: document.documentElement.getAttribute('data-theme'),
      stored: window.localStorage.getItem('prepass-theme'),
      background: getComputedStyle(document.body).backgroundColor
    }));

  const initial = await readTheme();
  expect(['light', 'dark']).toContain(initial.attribute);
  const target = initial.attribute === 'dark' ? 'light' : 'dark';

  // The toggle's aria-label names the target theme.
  await page.getByRole('button', { name: `Switch to ${target} theme` }).click();

  await expect
    .poll(async () => (await readTheme()).attribute, { timeout: 10_000 })
    .toBe(target);
  const toggled = await readTheme();
  expect(toggled.stored).toBe(target);
  // Real rendering, not just the attribute: the body background token flips.
  // The body carries a 200ms background-color transition (app.css), so poll
  // through it instead of reading the computed value mid-transition.
  await expect
    .poll(async () => (await readTheme()).background !== initial.background, {
      timeout: 10_000
    })
    .toBe(true);

  // Persistence: a reload re-applies the stored choice (no-flash script).
  await page.reload();
  await expect(page.locator('main')).toBeVisible();
  const reloaded = await readTheme();
  expect(reloaded.attribute).toBe(target);
  expect(reloaded.stored).toBe(target);
});

test('admin reset modal: focus moves in, Tab is trapped, Escape closes', async ({ page }) => {
  // Log in as the seeded e2e admin and open the reset modal on the fixture
  // user's row. The confirmation phase is cancelled — no password is ever
  // reset, so the fixture user (and anyone else) keeps their session.
  const admin = adminCredentials();
  await loginViaUi(page, admin.email, admin.password);
  await page.goto('/admin');
  const row = page.locator('tbody tr', { hasText: fixture.handle }).first();
  await expect(row).toBeVisible();
  await row.getByRole('button', { name: 'Reset password' }).click();

  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeVisible();
  await expect(dialog).toHaveAttribute('aria-modal', 'true');
  await expect(dialog).toContainText(`Reset password for ${fixture.handle}?`);

  // Focus moved inside the dialog on open.
  const activeInsideDialog = () =>
    page.evaluate(() => {
      const el = document.querySelector('[role="dialog"]');
      return !!el && el.contains(document.activeElement);
    });
  await expect.poll(activeInsideDialog, { timeout: 10_000 }).toBe(true);

  // Tab (and Shift+Tab) cycles INSIDE the dialog — focus never escapes, no
  // matter how many times it is pressed (more than the focusable count).
  for (let i = 0; i < 8; i++) {
    await page.keyboard.press('Tab');
    expect(await activeInsideDialog(), `focus escaped on Tab press ${i + 1}`).toBe(true);
  }
  for (let i = 0; i < 4; i++) {
    await page.keyboard.press('Shift+Tab');
    expect(await activeInsideDialog(), `focus escaped on Shift+Tab press ${i + 1}`).toBe(true);
  }

  // Escape closes the dismissable modal.
  await page.keyboard.press('Escape');
  await expect(dialog).toHaveCount(0);
});

test('browse tabs: roving tabindex — arrows move and activate, Home/End jump', async ({
  page
}) => {
  await page.goto('/statements');
  const tablist = page.getByRole('tablist', { name: 'Statement categories' });
  const curated = tablist.getByRole('tab', { name: 'Curated' });
  const userCreated = tablist.getByRole('tab', { name: 'User-created' });

  // Initial state: the default selection carries tabindex 0, the other -1.
  await expect(curated).toHaveAttribute('aria-selected', 'true');
  await expect(curated).toHaveAttribute('tabindex', '0');
  await expect(userCreated).toHaveAttribute('tabindex', '-1');

  // ArrowRight moves focus AND activates (auto-activation tabs).
  await curated.focus();
  await page.keyboard.press('ArrowRight');
  await expect(userCreated).toHaveAttribute('aria-selected', 'true');
  await expect(userCreated).toBeFocused();
  await expect(userCreated).toHaveAttribute('tabindex', '0');
  await expect(curated).toHaveAttribute('tabindex', '-1');
  // Activation reloaded the panel: cards or the empty state render.
  await expect(page.locator('a.card-link, .pp-empty').first()).toBeVisible();

  // ArrowLeft moves back.
  await page.keyboard.press('ArrowLeft');
  await expect(curated).toHaveAttribute('aria-selected', 'true');
  await expect(curated).toBeFocused();
  await expect(page.locator('a.card-link, .pp-empty').first()).toBeVisible();

  // End/Home jump to the ends.
  await page.keyboard.press('End');
  await expect(userCreated).toHaveAttribute('aria-selected', 'true');
  await expect(userCreated).toBeFocused();
  await page.keyboard.press('Home');
  await expect(curated).toHaveAttribute('aria-selected', 'true');
  await expect(curated).toBeFocused();
});