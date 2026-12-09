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
//
// Phase 25 extension (step 8b): after the approval, the author link on the
// statement page leads to the public profile — which carries the two
// reputation awards (first publish +1, curator-accepted +10 = 11), the
// promoted role badge and the curated statement in the contribution history.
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

  // ---- 8b. Phase 25: the author link leads to the public profile ----------
  // The statement page's meta line links the author handle to /u/{handle};
  // the profile carries the reputation the two award paths produced:
  // first publish (+1, step 1) + curator-accepted approval (+10, step 7)
  // = 11 — and the role badge reflects the promotion (the author is now a
  // curator). The contribution history shows the run's statement with the
  // curated badge it carries in browse.
  const authorLink = page.locator(`.stmt-meta a[href="/u/${identity.handle}"]`);
  await expect(authorLink).toBeVisible();
  await authorLink.click();
  await expect(page).toHaveURL(new RegExp(`/u/${identity.handle}$`));
  await expect(page.locator('h1')).toHaveText(identity.handle);
  // Scoped to the header badges — the history's "Curator-verified" badge
  // also contains "curator" (a bare hasText would match both).
  await expect(page.locator('.profile-badges .pp-badge', { hasText: 'curator' })).toBeVisible();
  await expect(page.locator('.profile-badges .pp-badge', { hasText: 'Reputation' })).toContainText(
    '11'
  );
  const historyRow = page.locator('tbody tr').filter({ hasText: identity.title });
  await expect(historyRow).toBeVisible();
  await expect(historyRow).toContainText('Curator-verified');

  // ---- 9. browse: Curated tab has it; User-created tab no longer does -----
  await page.goto('/statements');
  await page.getByRole('tab', { name: 'Curated' }).click();
  const curatedCard = page
    .locator('a.card-link')
    .filter({ hasText: identity.title })
    .first();
  await expect(curatedCard).toBeVisible();
  // Phase 25: the badge lives on the card container (the anchor is the
  // title — the stretched-link card restructure).
  await expect(
    page.locator('.card-item').filter({ hasText: identity.title }).first()
  ).toContainText('Curator-verified');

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

// Curation v2 (Phase 24): the two-way comment thread (curator comments →
// the author sees it in their panel → replies → the curator sees the reply)
// + the structured rejection path (checklist with a failed item → reject →
// the author sees WHICH items failed and why). Sanitization rides along:
// the curator's comment carries a markdown feature AND an XSS vector — the
// thread renders the markdown and the script never executes.
//
// Isolation: same contract as the approve spec above — fresh identities
// (author + a SECOND user promoted to curator), unique slug/title per run,
// assertions scoped to the run's request/statement.
test('curation v2: comment exchange + structured rejection', async ({ page, browser }) => {
  const suffix = runSuffix();
  const identity = curationIdentity(suffix);
  // A SEPARATOR user — the curator is NOT the author (the thread is a
  // two-party conversation between distinct people).
  const curator = {
    email: `e2e.curator2.${suffix}@example.com`,
    handle: `e2ecur2_${suffix}`,
    password: `e2e-password-${suffix}`,
    slug: `e2e-unused-${suffix}`,
    title: `E2E Unused ${suffix}`
  };

  // ---- 1. the author registers + authors + publishes + submits -------------
  await registerViaUi(page, identity);
  await authorViaUi(page, { identity, withReferenceSolution: true });
  await publishViaUi(page);
  await expect(page.getByRole('heading', { name: 'Curation', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Submit for curation' }).click();
  await expect(page.locator('.curation-panel .pp-alert--info')).toContainText(
    /Auto-check running|Under curator review/
  );

  // ---- 2. the SEPARATOR user registers, and the admin promotes them -------
  const curatorCtx = await browser.newContext();
  try {
    const curatorPage = await curatorCtx.newPage();
    await registerViaUi(curatorPage, curator);

    const adminCtx = await browser.newContext();
    try {
      const adminPage = await adminCtx.newPage();
      const admin = adminCredentials();
      await loginViaUi(adminPage, admin.email, admin.password);
      await promoteToCuratorViaAdminUi(adminPage, curator.handle);
    } finally {
      await adminCtx.close();
    }

    // ---- 3. the curator opens the review page --------------------------------
    await curatorPage.goto('/curation');
    const requestCard = curatorPage
      .locator('a.card-link')
      .filter({ hasText: identity.title })
      .first();
    await expect(requestCard).toBeVisible();
    await requestCard.click();
    await expect(curatorPage).toHaveURL(/\/curation\/[0-9a-f-]+$/);

    // The quality panel renders for the reviewer (validation + lint +
    // revision-diff sections; this run never validated, so the validation
    // section shows the "not yet run" state).
    await expect(curatorPage.locator('.quality-panel')).toBeVisible();
    await expect(curatorPage.locator('.quality-panel')).toContainText('Validation');
    await expect(curatorPage.locator('.quality-panel')).toContainText('Quality lint');
    await expect(curatorPage.locator('.quality-panel')).toContainText(
      'Changes since the reviewed version'
    );

    // ---- 4. the curator posts a comment (markdown + an XSS vector) ---------
    const thread = curatorPage.locator('.comment-thread');
    await expect(thread).toBeVisible();
    const malicious =
      '**curation e2e comment** <script>window.__e2e_pwned = 1</script>';
    await thread.getByLabel('Comment (markdown supported)').fill(malicious);
    await thread.getByRole('button', { name: 'Post comment' }).click();
    // The markdown renders through the sanitized renderer...
    await expect(thread.locator('.markdown strong')).toContainText('curation e2e comment');
    // ...and the script NEVER executes (the Phase 13 renderer is the XSS
    // boundary — no raw-HTML path in the thread component).
    await expect
      .poll(async () =>
        curatorPage.evaluate(() => (window as unknown as Record<string, unknown>).__e2e_pwned)
      )
      .toBeUndefined();
    await expect(thread).toContainText('1 comment');

    // ---- 5. the AUTHOR sees the comment in their panel + replies -----------
    await page.goto(`/author/statements/${identity.slug}/edit`);
    const panel = page.locator('.curation-panel');
    const commentsButton = panel.getByRole('button', { name: /^Comments/ });
    await expect(commentsButton).toContainText('1'); // the badge count
    await commentsButton.click();
    const authorThread = panel.locator('.comment-thread');
    await expect(authorThread.locator('.markdown strong')).toContainText('curation e2e comment');
    await authorThread.getByLabel('Comment (markdown supported)').fill('Thanks — noted!');
    await authorThread.getByRole('button', { name: 'Post comment' }).click();
    await expect(authorThread).toContainText('2 comments');

    // ---- 6. the curator sees the reply (with the "new" badge) --------------
    await curatorPage.reload();
    await expect(curatorPage.locator('.comment-thread')).toContainText('Thanks — noted!');
    await expect(curatorPage.locator('.comment-thread')).toContainText('1 new');

    // ---- 7. the structured rejection ---------------------------------------
    // Mark ONE checklist item as failed (the live-save PUT rides along; the
    // decision also carries the checklist), leave the note EMPTY (Phase 24:
    // the note is optional — the failed items are the structured core).
    const exampleItem = curatorPage
      .locator('.checklist-item')
      .filter({ hasText: 'Example quality' })
      .first();
    await exampleItem.getByRole('button', { name: 'Fail' }).click();
    await expect(exampleItem).toContainText('failed');
    await curatorPage.getByRole('button', { name: 'Reject', exact: true }).click();
    // The rejection succeeds WITHOUT a note (and would 400 with zero failed
    // items — the API enforces "rejections must be actionable").
    await expect(
      curatorPage.locator('.pp-alert--danger').filter({ hasText: 'Rejected' })
    ).toBeVisible();

    // ---- 8. the author sees the structured feedback -------------------------
    await page.goto(`/author/statements/${identity.slug}/edit`);
    const rejectedPanel = page.locator('.curation-panel');
    await expect(rejectedPanel).toContainText('Rejected');
    await expect(rejectedPanel).toContainText(
      'The curator marked these items as failed:'
    );
    await expect(rejectedPanel).toContainText('Example quality');
  } finally {
    await curatorCtx.close();
  }
});