// Statement lifecycle spec (Phase 18): the author's takedown lever and the
// publish/unpublish visibility contract, through the REAL UI.
//
// Flow: register → author → publish → appears in browse → UNPUBLISH →
// vanishes from browse → republish → appears again → still submittable
// (a real upload is accepted and judged — an unpublished/closed statement
// would have been refused at the API).
//
// Isolation: fresh user + unique slug/title/subtask payloads per run
// (runSuffix); nothing shared is mutated. Browse pages are newest-first with
// per_page=20 — a run creates only a handful of statements, so page-1
// presence/absence assertions scoped to the unique title are decisive.
import { test, expect } from '@playwright/test';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  ECHO_SOLUTION,
  authorViaUi,
  lifecycleIdentity,
  publishViaUi,
  registerViaUi,
  runSuffix
} from './helpers';

test('statement lifecycle: publish → unpublish → vanishes → republish → still submittable', async ({
  page
}) => {
  const suffix = runSuffix();
  const identity = lifecycleIdentity(suffix);

  // The unpublish prompt is a confirm() dialog — accept it.
  page.on('dialog', (dialog) => dialog.accept());

  // ---- 1. register + author + publish ------------------------------------
  await registerViaUi(page, identity);
  await authorViaUi(page, { identity });
  await publishViaUi(page);

  // ---- 2. browse lists it (User-created tab) ------------------------------
  await page.goto('/statements');
  await page.getByRole('tab', { name: 'User-created' }).click();
  await expect(
    page.locator('a.card-link').filter({ hasText: identity.title })
  ).toBeVisible();

  // ---- 3. unpublish from the author list ----------------------------------
  await page.goto('/author/statements');
  const row = page.locator('.pp-card', { hasText: identity.title }).first();
  await expect(row).toBeVisible();
  await row.getByRole('button', { name: 'Unpublish' }).click();
  // confirm() accepted by the dialog handler → the row flips to draft.
  await expect(row.locator('.stmt-badges')).toContainText('draft');
  await expect(
    row.getByRole('button', { name: 'Publish', exact: true })
  ).toBeVisible();

  // ---- 4. it vanished from browse ------------------------------------------
  await page.goto('/statements');
  await page.getByRole('tab', { name: 'User-created' }).click();
  await expect(
    page.locator('a.card-link').filter({ hasText: identity.title })
  ).toHaveCount(0);

  // ---- 5. republish (the existing publish endpoint/affordance) -------------
  await page.goto('/author/statements');
  const rowAgain = page.locator('.pp-card', { hasText: identity.title }).first();
  await rowAgain.getByRole('button', { name: 'Publish', exact: true }).click();
  await expect(rowAgain.locator('.stmt-badges')).toContainText('published');

  // ---- 6. back in browse + still submittable -------------------------------
  await page.goto('/statements');
  await page.getByRole('tab', { name: 'User-created' }).click();
  const card = page.locator('a.card-link').filter({ hasText: identity.title }).first();
  await expect(card).toBeVisible();

  const workdir = mkdtempSync(join(tmpdir(), 'prepass-e2e-'));
  try {
    const solutionPath = join(workdir, 'solution.py');
    writeFileSync(solutionPath, ECHO_SOLUTION);

    await card.click();
    await expect(page).toHaveURL(new RegExp(`/statements/${identity.slug}$`));
    await page.getByRole('link', { name: 'Submit code' }).click();
    await expect(page).toHaveURL(new RegExp(`/statements/${identity.slug}/submit$`));
    await page.setInputFiles('#source', solutionPath);
    await page.getByRole('button', { name: 'Submit for judging' }).click();

    // The upload was ACCEPTED (a closed statement would have been refused
    // with a 409) and the real worker judges it to a score.
    await expect(page).toHaveURL(/\/submissions\/[0-9a-f-]+$/);
    const statusBadge = page
      .locator('.results-head .pp-badge')
      .filter({ hasText: /^(scored|failed)$/ });
    await expect(statusBadge).toBeVisible({ timeout: 120_000 });
    await expect(statusBadge).toHaveText('scored');
  } finally {
    rmSync(workdir, { recursive: true, force: true });
  }
});