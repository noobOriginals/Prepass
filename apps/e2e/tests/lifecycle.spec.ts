// Statement lifecycle spec (Phase 18): the author's takedown lever and the
// publish/unpublish visibility contract, through the REAL UI.
//
// Flow: register → author → publish → appears in browse → browse search
// narrows it (Phase 22, URL-shareable) → UNPUBLISH → vanishes from browse →
// republish → appears again → still submittable (a real upload is accepted
// and judged — an unpublished/closed statement would have been refused at
// the API).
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
  // With a reference solution — Phase 20's Validate step (5c) runs it
  // against every subtask; the curation/flow steps are unaffected.
  await registerViaUi(page, identity);
  await authorViaUi(page, { identity, withReferenceSolution: true });
  await publishViaUi(page);

  // ---- 2. browse lists it (User-created tab) ------------------------------
  await page.goto('/statements');
  await page.getByRole('tab', { name: 'User-created' }).click();
  await expect(
    page.locator('a.card-link').filter({ hasText: identity.title })
  ).toBeVisible();

  // ---- 2b. Phase 22: browse search narrows the list + the URL state is
  // shareable (the debounced search writes ?q= into the URL; clearing it
  // restores the full list). Scoped to the run's unique title.
  await page.getByLabel('Search').fill(identity.title);
  // Debounced apply (300 ms) — the count assertion waits it out.
  await expect(
    page.locator('a.card-link').filter({ hasText: identity.title })
  ).toHaveCount(1);
  // URLSearchParams encodes spaces as '+' — the shared URL carries the query.
  await expect(page).toHaveURL(new RegExp(`q=E2E\\+Lifecycle\\+${suffix}`));
  await page.getByLabel('Search').fill('');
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

  // ---- 5b. Phase 19: an edit records a revision — the author's revision
  // history (edit page) shows the creation baseline + this edit, and the
  // expanded detail diffs them (title change: old → new).
  await page.goto(`/author/statements/${identity.slug}/edit`);
  const editedTitle = `${identity.title} edited`;
  await page.getByLabel('Title').fill(editedTitle);
  await page.getByRole('button', { name: 'Save changes' }).click();
  await expect(page.getByText('Saved — changes are live.')).toBeVisible();

  await expect(
    page.getByRole('heading', { name: 'Revision history' })
  ).toBeVisible();
  await expect(page.getByRole('button', { name: /Revision 2/ })).toBeVisible();
  await expect(page.getByRole('button', { name: /Revision 1/ })).toBeVisible();

  await page.getByRole('button', { name: /Revision 2/ }).click();
  const revisionDetail = page.locator('.revision-detail');
  await expect(revisionDetail).toBeVisible();
  await expect(revisionDetail).toContainText('1 statement field changed');
  await expect(revisionDetail).toContainText('Statement fields');
  await expect(revisionDetail).toContainText(editedTitle);

  // ---- 5c. Phase 20: Validate — the author's pre-curation feedback loop.
  // The Validate action enqueues an on-demand validation (the reference
  // solution vs ALL subtasks, the example included — the real worker +
  // sandbox judge it) and the panel polls to the outcome, rendering the
  // per-subtask reference timings table.
  const validationPanel = page.locator('.validation-panel');
  await validationPanel.getByRole('button', { name: 'Validate' }).click();
  await expect(
    validationPanel.locator('.pp-badge').filter({ hasText: /^passed$/ })
  ).toBeVisible({ timeout: 120_000 });
  // (getByRole heading — getByText would also match the panel's note text.)
  await expect(
    validationPanel.getByRole('heading', { name: 'Reference timings' })
  ).toBeVisible();
  // One timing row per subtask (example + hidden — the check covers ALL).
  await expect(validationPanel.locator('.pp-table tbody tr')).toHaveCount(2);

  // ---- 5d. Phase 23: Generate tests — the generate → review → save flow
  // through the REAL stack: the generator program runs per seed in the
  // sandbox, the ECHO reference solution computes the expected outputs
  // (they must agree — the echo of the generated input), and the candidates
  // return into the form as DRAFT rows. The author saves them via the
  // existing PUT; the final submission (step 6) then judges 4 subtasks.
  const generatorPanel = page.locator('.generator-panel');
  // The generator source lives in the form's generator section (edit-mode
  // only) — set it + SAVE first (generation runs the STORED generator).
  await page
    .locator('details.ref-details', { hasText: 'Test generator' })
    .locator('summary')
    .click();
  await page
    .getByLabel('Generator source (Python)')
    .fill('import sys\nprint("gen-" + sys.argv[1])\n');
  await page.getByRole('button', { name: 'Save changes' }).click();
  await expect(page.getByText('Saved — changes are live.')).toBeVisible();

  // 2 seeds → 2 generator runs + 2 echo runs (the panel polls to the
  // outcome — bounded 1.5 s polls, 120 s bound like the Validate step).
  await generatorPanel.getByLabel('Seeds').fill('2');
  await generatorPanel.getByRole('button', { name: 'Generate tests' }).click();
  await expect(
    generatorPanel.locator('.pp-badge').filter({ hasText: /generate — completed/ })
  ).toBeVisible({ timeout: 120_000 });

  // The candidates return into the form as DRAFT rows — review + save.
  const cardsBefore = await page.locator('.subtask').count();
  await generatorPanel
    .getByRole('button', { name: /Add 2 candidates to the form/ })
    .click();
  await expect(page.locator('.subtask')).toHaveCount(cardsBefore + 2);
  await page.getByRole('button', { name: 'Save changes' }).click();
  await expect(page.getByText('Saved — changes are live.')).toBeVisible();

  // ---- 5e. Phase 23: Stress test — the selected (echo) reference solution
  // is judged against FRESH generated cases (the re-judge catches
  // nondeterminism); the per-case report (pass/fail badges + summary) is
  // the outcome. Same pipeline + polling machinery as 5d.
  await generatorPanel.getByLabel('Cases').fill('2');
  await generatorPanel.getByRole('button', { name: 'Stress test' }).click();
  await expect(
    generatorPanel.locator('.pp-badge').filter({ hasText: /stress — completed/ })
  ).toBeVisible({ timeout: 120_000 });
  await expect(
    generatorPanel.locator('.pp-alert--success').filter({ hasText: /2 of 2 generated case/ })
  ).toBeVisible();
  await expect(
    generatorPanel.getByRole('heading', { name: 'Per-case report' })
  ).toBeVisible();
  // The per-case table (the first table in the panel — the per-seed results
  // table follows): 2 rows, both passing.
  const caseTable = generatorPanel.locator('.pp-table').first();
  await expect(caseTable.locator('tbody tr')).toHaveCount(2);
  await expect(caseTable.locator('.pp-badge', { hasText: /^pass$/ })).toHaveCount(2);

  // ---- 6. back in browse + still submittable -------------------------------
  // (The title now carries the " edited" suffix — the browse filter matches
  // on the unique identity.title prefix, which the edited title contains.)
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