// Phase 28 spec: tags & difficulty ratings through the REAL UI — the lean
// extension the Phase 28 handoff asked for (author → badges → tag page →
// browse filters). The API-level contract (case-insensitive dedup, the
// cap, the curator override, the validation 400s) is pinned by
// apps/api/tests/phase28.rs; this spec proves the USER-VISIBLE surface:
//
//   1. author a statement with a fresh tag (the chips input's "Create"
//      affordance) + difficulty 3 through the real form;
//   2. publish → the statement page carries the badges (the difficulty
//      badge + the tag badge linking to /tags/{slug});
//   3. the tag badge opens the tag page — the tag's name + statement
//      count + the tagged statement listed (the reused browse card);
//   4. an unknown slug renders the not-found card;
//   5. browse: the card carries the badges, the tag filter (the picker
//      fed by /api/tags) narrows to the tagged statement, the difficulty
//      filter + the difficulty sort option apply — every write rides the
//      shareable URL state (the Phase 22 guard's inheritance).
//
// Isolation: fresh user + unique tag name/title per run (runSuffix) — the
// tag is run-unique, so the tag-filter assertion is decisive even on a
// long-lived volume (the difficulty filter is NOT — shared volumes may
// carry earlier runs' difficulty-3 statements; its assertion is scoped to
// the run's card).
import { test, expect } from '@playwright/test';
import { authorViaUi, publishViaUi, registerViaUi, runSuffix, tagsIdentity } from './helpers';

test('tags & difficulty: author → badges → tag page → browse filters', async ({ page }) => {
  const suffix = runSuffix();
  const identity = tagsIdentity(suffix);
  // The tag name is slug-safe already (lowercase alphanumerics + hyphens),
  // so its auto-generated slug is the name itself.
  const tagName = `e2etag${suffix}`;

  // ---- 1. register + author (fresh tag via the chips input + difficulty)
  await registerViaUi(page, identity);
  await authorViaUi(page, { identity, tags: [tagName], difficulty: '3' });
  await publishViaUi(page);

  // ---- 2. the statement page carries the badges -------------------------
  await page.goto(`/statements/${identity.slug}`);
  await expect(page.getByText('Difficulty 3/5')).toBeVisible();
  const tagBadge = page.locator('a.tag-link', { hasText: tagName });
  await expect(tagBadge).toBeVisible();

  // ---- 3. the tag badge opens the tag page ------------------------------
  await tagBadge.click();
  await expect(page).toHaveURL(new RegExp(`/tags/${tagName}$`));
  await expect(page.getByRole('heading', { name: tagName })).toBeVisible();
  await expect(page.locator('.tag-head .pp-badge')).toContainText('1 statement');
  // The tagged statement is listed (the reused browse card pattern).
  await expect(
    page.locator('a.card-link').filter({ hasText: identity.title })
  ).toBeVisible();

  // ---- 4. an unknown slug renders the not-found card --------------------
  await page.goto('/tags/no-such-tag-xyz');
  await expect(page.getByRole('heading', { name: 'Tag not found' })).toBeVisible();

  // ---- 5. browse: badges + the tag/difficulty filters + the sort --------
  await page.goto('/statements');
  await page.getByRole('tab', { name: 'User-created' }).click();

  // The card carries the difficulty + tag badges (the documented split:
  // the card shows the truncated set; this run has exactly one tag).
  const card = page.locator('.card-item', { hasText: identity.title }).first();
  await expect(card.locator('.pp-badge', { hasText: 'Difficulty 3/5' })).toBeVisible();
  await expect(card.locator('a.tag-link', { hasText: tagName })).toBeVisible();

  // The tag filter (the picker fed by /api/tags) narrows to the tagged
  // statement — the run-unique tag makes the count decisive.
  await page.getByLabel('Tag', { exact: true }).selectOption(tagName);
  await expect(page).toHaveURL(new RegExp(`tag=${tagName}`));
  await expect(
    page.locator('a.card-link').filter({ hasText: identity.title })
  ).toHaveCount(1);

  // Back to all tags, then the difficulty filter — the URL carries it
  // (shareable state; the run's card must be present). Scoped to the
  // card: shared volumes may carry earlier runs' difficulty-3 statements.
  await page.getByLabel('Tag', { exact: true }).selectOption('');
  // The tag param is gone (the tab param remains — the tab choice stands).
  await expect(page).toHaveURL(/tab=user_uploaded$/);
  await page.getByLabel('Difficulty', { exact: true }).selectOption('3');
  await expect(page).toHaveURL(/difficulty=3/);
  await expect(
    page.locator('a.card-link').filter({ hasText: identity.title })
  ).toHaveCount(1);

  // The difficulty sort option applies (the whitelist addition).
  await page.getByLabel('Sort', { exact: true }).selectOption('difficulty');
  await expect(page).toHaveURL(/sort=difficulty/);
  await expect(
    page.locator('a.card-link').filter({ hasText: identity.title })
  ).toHaveCount(1);
});