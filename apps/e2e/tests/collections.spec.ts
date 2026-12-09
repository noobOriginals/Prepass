// Collections & favourites spec (Phase 26): the heart on the statement
// page, the browse "Favourites only" filter (through the Phase 22 URL-state
// guard), and the collection lifecycle — create (list page) → add the
// statement (statement-page modal) → visit the collection page (item +
// owner controls) → remove the item → delete the collection.
//
// Isolation: a fresh user + unique slug/title per run (runSuffix); the
// statement is set up through the API (register already happened through
// the UI — the spec logs in via the API to get a token; the UI flows under
// test are the heart, the filter, the modals and the pages, not the
// authoring form — the golden/curation specs own that). Nothing shared is
// mutated.
import { test, expect, type APIRequestContext } from '@playwright/test';
import { baseUrl, registerViaUi, runSuffix } from './helpers';

async function apiJson<T>(
  ctx: APIRequestContext,
  method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE',
  path: string,
  options: { data?: unknown; token?: string } = {}
): Promise<T> {
  const headers: Record<string, string> = {};
  if (options.token) headers['Authorization'] = `Bearer ${options.token}`;
  const res = await ctx.fetch(`${baseUrl()}${path}`, {
    method,
    data: options.data as never,
    headers
  });
  const text = await res.text();
  if (!res.ok()) {
    throw new Error(`${method} ${path} → HTTP ${res.status}: ${text.slice(0, 300)}`);
  }
  return (text ? JSON.parse(text) : null) as T;
}

test('collections: heart, browse filter, create → add → visit → remove → delete', async ({
  page,
  request
}) => {
  const suffix = runSuffix();
  const identity = {
    email: `e2e.collections.${suffix}@example.com`,
    handle: `e2ecolls_${suffix}`,
    password: `e2e-password-${suffix}`,
    slug: `e2e-collections-${suffix}`,
    title: `E2E Collections ${suffix}`
  };
  const collectionTitle = `E2E Pack ${suffix}`;

  // ---- 1. register through the UI ----------------------------------------
  await registerViaUi(page, identity);

  // ---- 2. API setup: a published statement to favourite/collect ----------
  // The `request` FIXTURE is itself an APIRequestContext (the top-level
  // `request` export's `.newContext()` factory is for non-test code —
  // helpers.ts uses that form there).
  const ctx: APIRequestContext = request;
  const auth = await apiJson<{ token: string }>(ctx, 'POST', '/api/auth/login', {
    data: { email: identity.email, password: identity.password }
  });
  const token = auth.token;
  const created = await apiJson<{ slug: string }>(ctx, 'POST', '/api/statements', {
    data: {
      title: identity.title,
      slug: identity.slug,
      statement_md: 'Read a line from stdin and **echo it back**.',
      language: 'python',
      io_mode: 'stdin',
      subtasks: [
        {
          is_example: true,
          input_text: `hello-e2e-${identity.slug}`,
          expected_output: `hello-e2e-${identity.slug}`,
          time_target_ms: 1000,
          time_limit_ms: 5000,
          memory_limit_mb: 256,
          comparison: 'exact'
        },
        {
          is_example: false,
          input_text: `world-e2e-${identity.slug}`,
          expected_output: `world-e2e-${identity.slug}`,
          time_target_ms: 1000,
          time_limit_ms: 5000,
          memory_limit_mb: 256,
          comparison: 'exact'
        }
      ]
    },
    token
  });
  await apiJson(ctx, 'POST', `/api/author/statements/${created.slug}/publish`, {
    data: {},
    token
  });
  // (The fixture context is shared per worker — no dispose.)

  // ---- 3. the heart on the statement page --------------------------------
  await page.goto(`/statements/${identity.slug}`);
  const heart = page.getByRole('button', { name: 'Add to favourites' });
  await expect(heart).toBeVisible();
  await expect(heart).toHaveAttribute('aria-pressed', 'false');
  await heart.click();
  // Server-authoritative: the button reflects the toggle's response.
  await expect(page.getByRole('button', { name: 'Remove from favourites' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Remove from favourites' })).toHaveAttribute(
    'aria-pressed',
    'true'
  );

  // ---- 4. the browse "Favourites only" filter ----------------------------
  await page.goto('/statements');
  await page.getByRole('tab', { name: 'User-created' }).click();
  const favouritesToggle = page.getByRole('button', { name: /Favourites only/ });
  await expect(favouritesToggle).toBeVisible();
  await favouritesToggle.click();
  // The filter rides the URL state (the Phase 22 guard — shareable URL).
  await expect(page).toHaveURL(/favourited=true/);
  await expect(
    page.locator('a.card-link').filter({ hasText: identity.title }).first()
  ).toBeVisible();

  // Un-favourite from the statement page → the filtered browse goes empty
  // (the filter is real, not decorative).
  await page.goto(`/statements/${identity.slug}`);
  await page.getByRole('button', { name: 'Remove from favourites' }).click();
  await expect(page.getByRole('button', { name: 'Add to favourites' })).toBeVisible();
  await page.goto('/statements');
  await expect(page.getByRole('tab', { name: 'User-created' })).toBeVisible();
  await page.getByRole('tab', { name: 'User-created' }).click();
  await expect(page.getByRole('button', { name: /Favourites only/ })).toBeVisible();
  await page.getByRole('button', { name: /Favourites only/ }).click();
  await expect(page).toHaveURL(/favourited=true/);
  await expect(page.getByText('No statements match')).toBeVisible();

  // Re-favourite for the collection flow.
  await page.goto(`/statements/${identity.slug}`);
  await page.getByRole('button', { name: 'Add to favourites' }).click();
  await expect(page.getByRole('button', { name: 'Remove from favourites' })).toBeVisible();

  // ---- 5. create a collection from /collections --------------------------
  await page.getByRole('link', { name: 'Collections' }).first().click();
  await expect(page).toHaveURL(/\/collections$/);
  await page.getByRole('button', { name: 'New collection' }).first().click();
  await page.getByLabel('Title').fill(collectionTitle);
  await page.getByRole('button', { name: 'Create collection' }).click();
  await expect(page.getByRole('link', { name: collectionTitle })).toBeVisible();

  // ---- 6. add the statement from the statement page ----------------------
  await page.goto(`/statements/${identity.slug}`);
  await page.getByRole('button', { name: 'Add to collection' }).click();
  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeVisible();
  await expect(dialog.getByText(collectionTitle)).toBeVisible();
  await dialog.getByRole('button', { name: 'Add', exact: true }).click();
  await expect(dialog.getByRole('button', { name: 'Remove', exact: true })).toBeVisible();
  await dialog.getByRole('button', { name: 'Done' }).click();
  await expect(dialog).toBeHidden();

  // ---- 7. visit the collection: the item + the owner controls ------------
  await page.goto('/collections');
  await page.getByRole('link', { name: collectionTitle }).click();
  // The collection's slug is auto-generated from ITS title ("E2E Pack …").
  await expect(page).toHaveURL(/\/collections\/e2e-pack-/);
  await expect(page.getByRole('heading', { level: 1 })).toHaveText(collectionTitle);
  const itemLink = page.locator('.item-title', { hasText: identity.title });
  await expect(itemLink).toBeVisible();
  await expect(itemLink).toHaveAttribute('href', `/statements/${identity.slug}`);
  // Owner controls are present (the DTO's is_owner flag drives them).
  await expect(page.getByRole('button', { name: 'Edit' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Delete' })).toBeVisible();
  await expect(page.getByRole('button', { name: /Move .* down|Move .* up/ }).first()).toBeVisible();

  // ---- 8. remove the item, then delete the collection --------------------
  // (Remove has no confirm — only the collection Delete does; ONE dialog
  // handler, registered right before the click that triggers it — two
  // handlers would both fire and the second accept() would hit an
  // already-handled dialog.)
  await page.getByRole('button', { name: 'Remove', exact: true }).click();
  await expect(page.getByText('No statements in this collection yet')).toBeVisible();

  page.once('dialog', (dialog) => void dialog.accept());
  await page.getByRole('button', { name: 'Delete' }).click();
  await expect(page).toHaveURL(/\/collections$/);
  await expect(page.getByRole('link', { name: collectionTitle })).toHaveCount(0);
});