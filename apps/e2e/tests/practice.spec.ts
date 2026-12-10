// Phase 30 spec: timed practice sessions through the REAL UI — the lean
// lifecycle extension the phase spec asked for (start → solve in session →
// end → summary, plus the abandon path). The API-level contract (the
// one-active rule, the bounds, the tagging validation, the summary
// aggregation accuracy, the leak pins) is pinned by
// apps/api/tests/phase30.rs + apps/api/tests/schema.rs; this spec proves
// the USER-VISIBLE surface:
//
//   1. the /practice hub (the authenticated nav link): the start form —
//      budget + the problem picker (search → add) → start lands on the
//      session detail (active: problems, budget, progress);
//   2. the statement page's "solve in this session" offer (the active
//      session includes the statement) → the submit page's tagging
//      checkbox (checked by default) → a REAL judged submission;
//   3. ending the session from the hub → the history row → the summary
//      (per-problem best 100%, totals, elapsed);
//   4. the abandon path (a second session → abandoned).
//
// Isolation: the statement is run-created (publishStatementViaApi — the
// run-unique title/slug) and the identity is run-unique; every assertion
// is scoped to the run's statement (never "the first row" on the shared
// volume). Judging is REAL (worker + sandbox) with the suite's generous
// budgets.
import { test, expect } from '@playwright/test';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  ECHO_SOLUTION,
  loginViaUi,
  publishStatementViaApi,
  runSuffix
} from './helpers';

test('practice: start → solve in session → end → summary + the abandon path', async ({
  page
}) => {
  const suffix = runSuffix();
  const statement = await publishStatementViaApi(suffix);
  // The publishStatementViaApi identity (mirrors its internals — the
  // suite's isolation contract: run-unique email/handle/password).
  const email = `e2e.browse.${suffix}@example.com`;
  const password = `e2e-password-${suffix}`;

  await loginViaUi(page, email, password);

  // ---- 1. the nav link + the hub's start form (no session yet) --------
  await expect(
    page
      .getByRole('navigation', { name: 'Primary' })
      .getByRole('link', { name: 'Practice' })
  ).toBeVisible();
  await page.goto('/practice');
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Practice');
  await expect(
    page.getByRole('heading', { name: 'Start a practice session' })
  ).toBeVisible();
  await expect(page.getByText('No practice sessions yet')).toBeVisible();

  // Budget + pick the problem (the picker searches the public list).
  await page.getByLabel('Time budget (minutes)').fill('45');
  await page.getByLabel('Search statements').fill(suffix);
  await page.getByRole('button', { name: 'Search' }).click();
  const pickerRow = page.locator('.picker-row', { hasText: statement.title });
  await expect(pickerRow).toBeVisible();
  await pickerRow.getByRole('button', { name: 'Add' }).click();
  await expect(page.locator('.picked-list')).toContainText(statement.title);
  await page.getByRole('button', { name: 'Start session' }).click();

  // ---- 2. the session detail (active): problems + budget + progress ---
  await expect(page).toHaveURL(/\/practice\/sessions\/[0-9a-f-]+$/);
  await expect(page.getByRole('heading', { name: 'Practice session' })).toBeVisible();
  await expect(page.getByText('Budget 45 min')).toBeVisible();
  await expect(page.locator('.ps-item')).toContainText(statement.title);
  await expect(page.getByRole('progressbar')).toBeVisible();
  await expect(page.getByRole('button', { name: 'End session' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Abandon' })).toBeVisible();

  // ---- 3. the statement page offers "solve in this session" -----------
  await page.goto(`/statements/${statement.slug}`);
  await expect(page.getByText('This problem is part of your active')).toBeVisible();
  await page.getByRole('link', { name: 'Solve in this session' }).click();
  await expect(page).toHaveURL(new RegExp(`/statements/${statement.slug}/submit$`));

  // The tagging checkbox (checked by default) + the real judged upload.
  const tagCheckbox = page.getByLabel(
    /Count this submission toward my practice session/
  );
  await expect(tagCheckbox).toBeChecked();
  const workdir = mkdtempSync(join(tmpdir(), 'prepass-e2e-'));
  try {
    const solutionPath = join(workdir, 'solution.py');
    writeFileSync(solutionPath, ECHO_SOLUTION);
    await page.setInputFiles('#source', solutionPath);
    await expect(page.getByText('Selected:')).toContainText('solution.py');
    await page.getByRole('button', { name: 'Submit for judging' }).click();

    // ---- 4. the results page polls to scored 100% (real judging) -------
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

  // ---- 5. end the session from the hub → the summary ------------------
  await page.goto('/practice');
  await expect(page.getByRole('heading', { name: 'Practice session' })).toBeVisible();
  page.once('dialog', (dialog) => void dialog.accept());
  await page.getByRole('button', { name: 'End session' }).click();

  // The hub resyncs: the start form returns (no active session) and the
  // history carries the summarized session.
  await expect(
    page.getByRole('heading', { name: 'Start a practice session' })
  ).toBeVisible();
  const historyRow = page.locator('.history-scroll tbody tr', { hasText: 'summary' });
  await expect(historyRow).toBeVisible();
  await historyRow.getByRole('link', { name: 'View' }).click();

  // The detail page: the stored summary — per-problem best, totals, elapsed.
  await expect(page).toHaveURL(/\/practice\/sessions\/[0-9a-f-]+$/);
  await expect(page.getByRole('heading', { name: 'Session summary' })).toBeVisible();
  await expect(page.getByText(/total 100\.0%/)).toBeVisible();
  await expect(page.getByText('1/1 problems scored')).toBeVisible();
  await expect(page.getByText('1 attempt')).toBeVisible();
  const summaryRow = page.locator('table tbody tr', { hasText: statement.title });
  await expect(summaryRow).toContainText('100.0%');
  await expect(summaryRow.getByRole('link', { name: 'View' })).toBeVisible();

  // ---- 6. the abandon path (a second session) --------------------------
  await page.goto('/practice');
  await page.getByLabel('Time budget (minutes)').fill('30');
  await page.getByLabel('Search statements').fill(suffix);
  await page.getByRole('button', { name: 'Search' }).click();
  const pickerRow2 = page.locator('.picker-row', { hasText: statement.title });
  await expect(pickerRow2).toBeVisible();
  await pickerRow2.getByRole('button', { name: 'Add' }).click();
  await page.getByRole('button', { name: 'Start session' }).click();
  await expect(page).toHaveURL(/\/practice\/sessions\/[0-9a-f-]+$/);
  page.once('dialog', (dialog) => void dialog.accept());
  await page.getByRole('button', { name: 'Abandon' }).click();
  await expect(page.getByRole('heading', { name: 'Abandoned session' })).toBeVisible();

  // The history: both sessions (newest first — abandoned, then summary).
  await page.goto('/practice');
  const historyRows = page.locator('.history-scroll tbody tr');
  await expect(historyRows).toHaveCount(2);
  await expect(historyRows.nth(0)).toContainText('abandoned');
  await expect(historyRows.nth(1)).toContainText('summary');
});
