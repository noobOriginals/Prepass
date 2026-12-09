// Golden-path spec (Phase 15): the Phase 8 smoke flow, but through the REAL
// BROWSER UI — register → author → publish → submit → judged → 100%.
//
// Also closes the browse/statement/results rendering assertions from the
// Phase 6/13 deliverables (badges, disclaimer, markdown, example preview).
//
// Isolation: a fresh user + unique slug/title/subtask payloads per run
// (runSuffix); nothing shared is mutated.
import { test, expect } from '@playwright/test';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  ECHO_SOLUTION,
  authorViaUi,
  goldenIdentity,
  publishViaUi,
  registerViaUi,
  runSuffix
} from './helpers';

test('golden path: register → author → publish → submit → scored 100%', async ({ page }) => {
  const suffix = runSuffix();
  const identity = goldenIdentity(suffix);
  const helloInput = `hello-e2e-${identity.slug}`;

  // ---- 1. register a fresh user through the UI ---------------------------
  await registerViaUi(page, identity);

  // ---- 2. author a statement through the UI ------------------------------
  // Python + stdin/exact are the form defaults; example + 2 hidden subtasks
  // (the second hidden exercises "+ Add subtask"); correct reference solution.
  await authorViaUi(page, {
    identity,
    withReferenceSolution: true,
    extraHiddenSubtasks: 1
  });

  // ---- 3. publish ---------------------------------------------------------
  await publishViaUi(page);

  // ---- 4. browse lists it (User-created tab + not-curator-verified badge) -
  await page.goto('/statements');
  await page.getByRole('tab', { name: 'User-created' }).click();
  const card = page.locator('a.card-link').filter({ hasText: identity.title }).first();
  await expect(card).toBeVisible();
  // Phase 25: the browse card became a STRETCHED LINK — the anchor IS the
  // title; the badge + meta lines live on the card container (.card-item),
  // so the card-text assertions target the container, the click the anchor.
  const cardBox = page
    .locator('.card-item')
    .filter({ hasText: identity.title })
    .first();
  await expect(cardBox).toContainText('Not curator-verified');
  await expect(cardBox).toContainText(`PYTHON · stdin I/O · by ${identity.handle}`);

  // ---- 5. statement page: markdown + example with expected output ---------
  await card.click();
  await expect(page).toHaveURL(new RegExp(`/statements/${identity.slug}$`));
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(identity.title);
  // Phase 13 markdown infrastructure actually renders (bold from **...**).
  await expect(page.locator('.markdown strong')).toHaveText('echo it back');
  // Header badge + liability disclaimer (Phase 6).
  await expect(page.locator('.stmt-head')).toContainText('Not curator-verified');
  await expect(page.getByText('assume no liability')).toBeVisible();
  // Example subtask with its expected output (the only visible requirement).
  await expect(page.getByRole('heading', { name: 'Example subtask' })).toBeVisible();
  await expect(page.locator('.pre', { hasText: helloInput }).first()).toBeVisible();

  // ---- 6. submit a trivial correct solution (file upload) -----------------
  const workdir = mkdtempSync(join(tmpdir(), 'prepass-e2e-'));
  try {
    const solutionPath = join(workdir, 'solution.py');
    writeFileSync(solutionPath, ECHO_SOLUTION);

    await page.getByRole('link', { name: 'Submit code' }).click();
    await expect(page).toHaveURL(new RegExp(`/statements/${identity.slug}/submit$`));
    await page.setInputFiles('#source', solutionPath);
    await expect(page.getByText('Selected:')).toContainText('solution.py');
    await page.getByRole('button', { name: 'Submit for judging' }).click();

    // ---- 7. results page polls to scored; assert 100% + verdicts ----------
    await expect(page).toHaveURL(/\/submissions\/[0-9a-f-]+$/);

    // Category badge + disclaimer on the results page (Phase 6).
    await expect(page.locator('.results-head')).toContainText('Not curator-verified');
    await expect(page.getByText('assume no liability')).toBeVisible();

    // Wait for the real worker + sandbox: the status badge flips to scored
    // (or failed — then the next assertion fails loudly with the reason).
    // Generous budget: judging is real (~1-5 s/subtask) and a cold host may
    // first pull the pinned python sandbox image (smoke uses the same scale).
    const statusBadge = page
      .locator('.results-head .pp-badge')
      .filter({ hasText: /^(scored|failed)$/ });
    await expect(statusBadge).toBeVisible({ timeout: 240_000 });
    await expect(statusBadge).toHaveText('scored');

    // Aggregate 100% — the page renders aggregate_pct.toFixed(1) + "%".
    await expect(page.locator('.score-big')).toHaveText('100.0%');

    // Per-subtask verdicts: results cover the graded HIDDEN subtasks only
    // (the example is excluded from the aggregate — Phase 4/5 contract), so
    // exactly 2 rows, every verdict Correct.
    const rows = page.locator('tbody tr');
    await expect(rows).toHaveCount(2);
    for (const row of await rows.all()) {
      await expect(row).toContainText('Correct');
    }
    await expect(page.locator('.details-list')).toContainText('Results: 2 subtasks');
  } finally {
    rmSync(workdir, { recursive: true, force: true });
  }
});