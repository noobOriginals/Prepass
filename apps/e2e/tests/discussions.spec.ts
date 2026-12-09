// Discussions & community-moderation spec (Phase 27): the per-statement
// discussion thread on the statement page — post a top-level comment (with an
// XSS vector that must NEVER execute), reply to it (two-level threading),
// report the comment through the reason modal, and the moderator/admin
// resolving the report through the /admin queue (the comment is soft-deleted
// and shows as "[deleted]"; the action is audited).
//
// Isolation: fresh users + a unique slug/title per run (runSuffix); the
// statement is set up through the API (the register already happened through
// the UI — the spec logs in via the API to get a token; the UI flows under
// test are the thread, the reply, the report modal and the admin queue, not
// the authoring form — the golden/curation specs own that). Nothing shared is
// mutated. Three browser contexts: the author (page), a replier/reporter, and
// the seeded admin.
import { test, expect, type APIRequestContext } from '@playwright/test';
import { adminCredentials, baseUrl, loginViaUi, registerViaUi, runSuffix } from './helpers';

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

test('discussions: post → reply → report → moderator resolves (soft-delete + audit)', async ({
  page,
  browser,
  request
}) => {
  const suffix = runSuffix();
  const author = {
    email: `e2e.discuss.author.${suffix}@example.com`,
    handle: `e2edisca_${suffix}`,
    password: `e2e-password-${suffix}`,
    slug: `e2e-discuss-${suffix}`,
    title: `E2E Discuss ${suffix}`
  };
  const replier = {
    email: `e2e.discuss.replier.${suffix}@example.com`,
    handle: `e2ediscb_${suffix}`,
    password: `e2e-password-${suffix}`,
    slug: `e2e-unused-${suffix}`,
    title: `E2E Unused ${suffix}`
  };
  const replyText = `reply from B ${suffix}`;
  const reportReason = `spam report ${suffix}`;

  // ---- 1. the author registers through the UI ----------------------------
  await registerViaUi(page, author);

  // ---- 2. API setup: a published statement to discuss ---------------------
  const ctx: APIRequestContext = request;
  const auth = await apiJson<{ token: string }>(ctx, 'POST', '/api/auth/login', {
    data: { email: author.email, password: author.password }
  });
  const token = auth.token;
  const created = await apiJson<{ slug: string }>(ctx, 'POST', '/api/statements', {
    data: {
      title: author.title,
      slug: author.slug,
      statement_md: 'Read a line from stdin and **echo it back**.',
      language: 'python',
      io_mode: 'stdin',
      subtasks: [
        {
          is_example: true,
          input_text: `hello-e2e-${author.slug}`,
          expected_output: `hello-e2e-${author.slug}`,
          time_target_ms: 1000,
          time_limit_ms: 5000,
          memory_limit_mb: 256,
          comparison: 'exact'
        },
        {
          is_example: false,
          input_text: `world-e2e-${author.slug}`,
          expected_output: `world-e2e-${author.slug}`,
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

  // ---- 3. the author posts a top-level comment (markdown + an XSS vector) -
  await page.goto(`/statements/${author.slug}`);
  const thread = page.locator('.discussion-thread');
  await expect(thread).toBeVisible();
  await expect(thread).toContainText('No comments yet');

  const malicious = `**discussion e2e comment** <script>window.__e2e_pwned = 1<\/script>`;
  await thread.getByLabel('Comment (markdown supported)').fill(malicious);
  await thread.getByRole('button', { name: 'Post comment' }).click();
  // The markdown renders through the sanitized renderer...
  await expect(thread.locator('.markdown strong')).toContainText('discussion e2e comment');
  // ...and the script NEVER executes (the Phase 13 renderer is the XSS
  // boundary — no raw-HTML path in the thread component).
  await expect
    .poll(async () =>
      page.evaluate(() => (window as unknown as Record<string, unknown>).__e2e_pwned)
    )
    .toBeUndefined();
  await expect(thread).toContainText('1 comment');

  // ---- 4. a SECOND user replies (two-level threading) ---------------------
  // (A distinct replier keeps every user inside their own comment cooldown —
  // the author has already posted; the cooldown is not under test here.)
  const replierCtx = await browser.newContext();
  try {
    const replierPage = await replierCtx.newPage();
    await registerViaUi(replierPage, replier);
    await replierPage.goto(`/statements/${author.slug}`);
    const bThread = replierPage.locator('.discussion-thread');
    await expect(bThread).toContainText('discussion e2e comment');

    // Reply to the top-level comment (the Reply affordance is on top-level
    // comments only — the two-level rule).
    await bThread.getByRole('button', { name: 'Reply', exact: true }).first().click();
    await bThread.getByLabel('Reply (markdown supported)').fill(replyText);
    await bThread.getByRole('button', { name: 'Post reply' }).click();
    await expect(bThread).toContainText(replyText);
    // The reply is nested under its parent (a .reply-list inside the item).
    await expect(bThread.locator('.thread-item .reply-list')).toContainText(replyText);

    // ---- 5. the replier REPORTS the author's comment ----------------------
    await bThread.getByRole('button', { name: 'Report', exact: true }).first().click();
    const dialog = replierPage.getByRole('dialog');
    await expect(dialog).toBeVisible();
    await expect(dialog).toContainText('Report comment');
    await dialog.getByLabel('Reason (required)').fill(reportReason);
    await dialog.getByRole('button', { name: 'Submit report' }).click();
    await expect(replierPage.locator('.discussion-thread')).toContainText(
      'Report submitted'
    );
  } finally {
    await replierCtx.close();
  }

  // ---- 6. the seeded admin resolves the report through the /admin queue ---
  const adminCtx = await browser.newContext();
  try {
    const adminPage = await adminCtx.newPage();
    const admin = adminCredentials();
    await loginViaUi(adminPage, admin.email, admin.password);
    await adminPage.goto('/admin');

    // The Comment reports section lists the pending report.
    await expect(adminPage.getByRole('heading', { name: 'Comment reports' })).toBeVisible();
    const reportRow = adminPage.locator('tbody tr', { hasText: reportReason }).first();
    await expect(reportRow).toBeVisible();
    await expect(reportRow).toContainText(replier.handle);
    await expect(reportRow).toContainText(author.handle);

    // Resolve = upheld → soft-delete the comment (a confirm guards it).
    adminPage.once('dialog', (dialog) => dialog.accept());
    await reportRow.getByRole('button', { name: 'Resolve' }).click();
    await expect(adminPage.locator('.pp-alert--success')).toContainText('Report resolved');

    // The action is audited (the admin-only Recent activity trail).
    await expect(adminPage.locator('tbody tr', { hasText: 'Comment report resolved' }).first()).toBeVisible();
  } finally {
    await adminCtx.close();
  }

  // ---- 7. the author sees the soft-deleted comment + the surviving reply --
  await page.reload();
  const aThread = page.locator('.discussion-thread');
  await expect(aThread).toContainText('[deleted]');
  // The reply under the deleted top-level comment survives (the thread's
  // shape stays intact — the Phase 24 soft-delete stance).
  await expect(aThread).toContainText(replyText);
});