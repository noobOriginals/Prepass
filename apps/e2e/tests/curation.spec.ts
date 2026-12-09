// Curation-path spec (Phase 15): author submits for curation → the worker's
// auto-check runs the reference solution → the seeded admin promotes the
// author to curator through /admin → the (now-curator) author opens the
// curation inbox, approves → the statement flips to Curated everywhere.
//
// Actor decision (documented in the Phase 15 report): the AUTHOR approves
// their own request after being promoted to curator. The API deliberately
// does not exclude self-approval (Phase 6: curator/admin, pending-only,
// approve blocked until the auto-check passed) — and this flow is exactly
// what the phase scope asks to exercise: the role-change UI, the role-gated
// Review nav link, the curation inbox, and the approve flip. The seeded
// admin is only used to log in and change the role of a run-created user;
// nothing shared is mutated.
//
// Isolation: fresh author + unique slug/title per run; the review-page
// assertions are scoped to the run's request/statement.
import { test, expect } from '@playwright/test';
import {
  adminCredentials,
  authorViaUi,
  curationIdentity,
  loginViaUi,
  promoteToCuratorViaAdminUi,
  publishViaUi,
  registerViaUi,
  runSuffix
} from './helpers';

test('curation path: submit → auto-check → admin promotes → approve → Curated', async ({
  page,
  browser
}) => {
  const suffix = runSuffix();
  const identity = curationIdentity(suffix);

  // ---- 1. author registers + authors + publishes (with reference solution)
  await registerViaUi(page, identity);
  // The Review nav link is role-gated (curator/admin) — not yet for a plain
  // registered user; it must appear after the promotion below.
  await expect(page.getByRole('link', { name: 'Review' })).toHaveCount(0);

  await authorViaUi(page, { identity, withReferenceSolution: true });
  await publishViaUi(page);

  // ---- 2. submit for curation from the edit page's Curation panel --------
  await expect(page.getByRole('heading', { name: 'Curation', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Submit for curation' }).click();
  // The panel flips to a pending state immediately: auto-check running (the
  // worker hasn't reported yet) or already passed ("Under curator review.").
  // Scoped to the curation panel — the edit page's sibling panels (Phase 20
  // validation, Phase 23 generator) render their own alerts.
  await expect(page.locator('.curation-panel .pp-alert--info')).toContainText(
    /Auto-check running|Under curator review/
  );

  // ---- 3. seeded admin promotes the author to curator via /admin UI ------
  // A second browser context = an isolated session (own localStorage), so
  // the author stays logged in on `page` while the admin acts here.
  const adminCtx = await browser.newContext();
  try {
    const adminPage = await adminCtx.newPage();
    const admin = adminCredentials();
    await loginViaUi(adminPage, admin.email, admin.password);
    await promoteToCuratorViaAdminUi(adminPage, identity.handle);
  } finally {
    await adminCtx.close();
  }

  // ---- 4. the role change took effect for the author: Review link appears -
  await page.goto('/statements');
  await expect(page.getByRole('link', { name: 'Review' })).toBeVisible();

  // ---- 5. open the curation inbox → this run's request --------------------
  await page.getByRole('link', { name: 'Review' }).click();
  await expect(page).toHaveURL(/\/curation$/);
  const requestCard = page.locator('a.card-link').filter({ hasText: identity.title }).first();
  await expect(requestCard).toBeVisible();
  await requestCard.click();
  await expect(page).toHaveURL(/\/curation\/[0-9a-f-]+$/);

  // ---- 6. auto-check gate -------------------------------------------------
  // The review page snapshots the request on load (no polling), so the first
  // observation is a consistent snapshot: IF the auto-check is still running,
  // Approve must be disabled (the API enforces the same rule with 409 —
  // `reference_solution_passed != true`). The worker may also have finished
  // already; the hard assertions below cover the settled state either way.
  const autoCheckCard = page.locator('.pp-card').filter({ hasText: 'Auto-check' }).first();
  const approveButton = page.getByRole('button', { name: /Approve/ });
  const firstSnapshot = await autoCheckCard.innerText();
  if (firstSnapshot.includes('Running')) {
    await expect(approveButton).toBeDisabled();
  }

  // Wait for the auto-check verdict. The page doesn't poll — reload to
  // refresh the snapshot. A FAILED auto-check rejects the request outright
  // (Phase 6), so "Passed." is the only acceptable outcome for a correct
  // reference solution; fail loudly with the detail if it isn't.
  await expect
    .poll(
      async () => {
        await page.reload();
        const text = await autoCheckCard.innerText();
        if (text.includes('Failed.')) {
          throw new Error(`auto-check failed — the reference solution should pass: ${text}`);
        }
        return text.includes('Passed.');
      },
      { timeout: 240_000, intervals: [3_000] }
    )
    .toBe(true);
  await expect(approveButton).toBeEnabled();

  // ---- 7. approve ----------------------------------------------------------
  await page.getByLabel('Note to the author').fill('E2E curation approve — looks good.');
  await approveButton.click();

  // The decision closes: read-only "Approved" state + the statement header
  // badge flips to Curator-verified (category flip, Phase 6).
  await expect(page.locator('.pp-alert--success').filter({ hasText: 'Approved' })).toBeVisible();
  await expect(page.locator('.req-head')).toContainText('Curator-verified');

  // ---- 8. the public statement page reflects the flip ----------------------
  await page.goto(`/statements/${identity.slug}`);
  await expect(page.locator('.stmt-head')).toContainText('Curator-verified');
  await expect(page.getByText('assume no liability')).toHaveCount(0);

  // ---- 9. browse: Curated tab has it; User-created tab no longer does -----
  await page.goto('/statements');
  await page.getByRole('tab', { name: 'Curated' }).click();
  const curatedCard = page
    .locator('a.card-link')
    .filter({ hasText: identity.title })
    .first();
  await expect(curatedCard).toBeVisible();
  await expect(curatedCard).toContainText('Curator-verified');

  await page.getByRole('tab', { name: 'User-created' }).click();
  // The category flip removes it from the user-uploaded filter entirely —
  // deterministic regardless of what else the shared stack holds.
  await expect(
    page.locator('a.card-link').filter({ hasText: identity.title })
  ).toHaveCount(0);

  // ---- 10. the author's curation panel shows the approved outcome ---------
  await page.goto(`/author/statements/${identity.slug}/edit`);
  await expect(
    page.locator('.pp-alert--success').filter({ hasText: 'Curator-verified' })
  ).toBeVisible();
});