// Files-mode authoring spec (Phase 21): the file editor end-to-end through
// the REAL UI — register → author a FILES-mode statement (I/O select, file
// rows, comparison restriction) → publish → the statement page renders the
// example's files → submit a correct program → judged 100%.
//
// This is the browser-level proof of the Phase 21 deliverables: the form's
// file rows encode to the API's base64 wire format, the worker stages them
// (input/ tree) and file_diff scores the output/ tree, and the public pages
// render the example's files. The golden path stays stdin-mode; this spec is
// the files-mode counterpart.
//
// Isolation: fresh user + unique slug/title/file contents per run
// (runSuffix); nothing shared is mutated.
import { test, expect, type Locator } from '@playwright/test';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  FILES_COPY_SOLUTION,
  filesIdentity,
  publishViaUi,
  registerViaUi,
  runSuffix
} from './helpers';

// Smoke-proven budgets (same values the helpers use for the stdin specs):
// the form defaults (100/500 ms) would let a slow-but-correct Python startup
// decay the time curve below 100%.
const TIME_TARGET_MS = '1000';
const TIME_LIMIT_MS = '5000';

const STATEMENT_MD = [
  'Read the file `input/in.txt` and write its content to `output/out.txt`.',
  '',
  '- the input files are staged under `input/`',
  '- your program must produce the expected files under `output/`',
  '- comparison: file diff (the output tree must match)'
].join('\n');

/** Fill one side's first file row (path + content) inside a subtask card. */
async function fillFileRow(
  card: Locator,
  groupLabel: 'Input files' | 'Expected files',
  path: string,
  content: string
): Promise<void> {
  const group = card.locator('.files-group').filter({ hasText: groupLabel });
  await group.locator('.file-row').nth(0).getByLabel('Path').fill(path);
  await group.locator('.file-row').nth(0).getByLabel('Content').fill(content);
}

/** Author one files-mode subtask card: budgets + the file rows (path/content
 * on both sides). The comparison select is already restricted to
 * file_diff/custom_evaluator by the form (asserted by the caller). */
async function fillFilesSubtask(
  card: Locator,
  inPath: string,
  inContent: string,
  outPath: string
): Promise<void> {
  await card.getByLabel('Time target (ms)').fill(TIME_TARGET_MS);
  await card.getByLabel('Time limit (ms)').fill(TIME_LIMIT_MS);
  await fillFileRow(card, 'Input files', inPath, inContent);
  await fillFileRow(card, 'Expected files', outPath, inContent);
}

test('files mode: author → publish → statement renders files → submit → scored 100%', async ({
  page
}) => {
  const suffix = runSuffix();
  const identity = filesIdentity(suffix);
  const exampleIn = `hello-e2e-${identity.slug}`;
  const hiddenIn = `world-e2e-${identity.slug}`;

  // ---- 1. register a fresh user through the UI ---------------------------
  await registerViaUi(page, identity);

  // ---- 2. author a FILES-mode statement through the UI -------------------
  await page.goto('/statements/new');
  await page.getByLabel('Title').fill(identity.title);
  await page.getByLabel('Slug (optional)').fill(identity.slug);
  await page.getByLabel('Statement text (markdown)').fill(STATEMENT_MD);

  // The Phase 3 placeholder is gone — 'files' is selectable; switching to it
  // flips the subtask editors to file mode and restricts the comparison
  // select to file_diff/custom_evaluator (the form coerces the default
  // 'exact' to 'file_diff').
  await page.getByLabel('I/O mode').selectOption('files');

  const cards = page.locator('.subtask');
  await expect(cards).toHaveCount(2);

  // The comparison select is restricted + coerced (client-side enforcement;
  // the server 400s anything else — pinned in apps/api/tests/statements.rs).
  const comparison = cards.nth(0).getByLabel('Comparison');
  await expect(comparison).toHaveValue('file_diff');
  await expect(comparison.locator('option')).toHaveCount(2);

  // File rows: path + content on both sides, example + one hidden.
  await fillFilesSubtask(cards.nth(0), 'in.txt', exampleIn, 'out.txt');
  await fillFilesSubtask(cards.nth(1), 'in.txt', hiddenIn, 'out.txt');

  // Exercise add/remove on the input side (net zero — the solution program
  // copies the single staged file).
  const inputGroup = cards
    .nth(0)
    .locator('.files-group')
    .filter({ hasText: 'Input files' });
  await inputGroup.getByRole('button', { name: '+ Add file' }).click();
  await expect(inputGroup.locator('.file-row')).toHaveCount(2);
  await inputGroup.locator('.file-row').nth(1).getByRole('button', { name: 'Remove' }).click();
  await expect(inputGroup.locator('.file-row')).toHaveCount(1);

  await page.getByRole('button', { name: 'Create statement (draft)' }).click();
  await expect(page).toHaveURL(new RegExp(`/author/statements/${identity.slug}/edit$`));

  // Phase 21 deliverable 5: the edit page re-mounts the form in EDIT mode —
  // the stored files (base64 wire format) decode back into editable rows.
  const editCard = page.locator('.subtask').nth(0);
  await expect(
    editCard
      .locator('.files-group')
      .filter({ hasText: 'Input files' })
      .locator('.file-row')
      .nth(0)
      .getByLabel('Path')
  ).toHaveValue('in.txt');
  await expect(
    editCard
      .locator('.files-group')
      .filter({ hasText: 'Expected files' })
      .locator('.file-row')
      .nth(0)
      .getByLabel('Content')
  ).toHaveValue(exampleIn);

  // ---- 3. publish ---------------------------------------------------------
  await publishViaUi(page);

  // ---- 4. statement page renders the EXAMPLE's files ----------------------
  await page.goto(`/statements/${identity.slug}`);
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(identity.title);
  await expect(page.locator('.stmt-meta')).toContainText('files I/O');
  await expect(page.getByRole('heading', { name: 'Example subtask' })).toBeVisible();
  // FileBlock: path header + content, both sides (escaped text — no HTML).
  const exampleFiles = page.locator('.file-block');
  await expect(exampleFiles.first()).toContainText('in.txt');
  await expect(exampleFiles.first()).toContainText(exampleIn);
  await expect(exampleFiles.nth(1)).toContainText('out.txt');
  await expect(exampleFiles.nth(1)).toContainText(exampleIn);

  // ---- 5. submit the correct program (file upload) -------------------------
  const workdir = mkdtempSync(join(tmpdir(), 'prepass-e2e-files-'));
  try {
    const solutionPath = join(workdir, 'solution.py');
    writeFileSync(solutionPath, FILES_COPY_SOLUTION);

    await page.getByRole('link', { name: 'Submit code' }).click();
    await expect(page).toHaveURL(new RegExp(`/statements/${identity.slug}/submit$`));
    await page.setInputFiles('#source', solutionPath);
    await expect(page.getByText('Selected:')).toContainText('solution.py');
    await page.getByRole('button', { name: 'Submit for judging' }).click();

    // ---- 6. results page: example files render + judged 100% --------------
    await expect(page).toHaveURL(/\/submissions\/[0-9a-f-]+$/);

    // The example preview carries the example's files (Phase 21 deliverable).
    await expect(page.locator('.file-block').first()).toContainText('in.txt');

    const statusBadge = page
      .locator('.results-head .pp-badge')
      .filter({ hasText: /^(scored|failed)$/ });
    await expect(statusBadge).toBeVisible({ timeout: 240_000 });
    await expect(statusBadge).toHaveText('scored');

    // Aggregate 100% — the files pipeline stages input/, runs the program,
    // and file_diff compares the output/ tree against the expected files.
    await expect(page.locator('.score-big')).toHaveText('100.0%');

    // Exactly one graded HIDDEN subtask (the example is excluded).
    const rows = page.locator('tbody tr');
    await expect(rows).toHaveCount(1);
    await expect(rows.first()).toContainText('Correct');
  } finally {
    rmSync(workdir, { recursive: true, force: true });
  }
});