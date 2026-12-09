// Shared helpers for the Prepass E2E suite (Phase 15).
//
// Isolation contract: every run creates its OWN identities (email/handle/
// slug/title all carry a per-run suffix) and never mutates anything shared
// (the seeded e2e admin is only used to log in / change the role of a
// run-created user). The stack is shared between specs and runs — assertions
// must be scoped to the run's unique titles/slugs, never "the first row".
import { expect, request, type Locator, type Page } from '@playwright/test';

// ---------------------------------------------------------------- identities

/** Per-run unique suffix (base36 timestamp + randomness) — appended to
 * emails, handles, slugs and titles so concurrent/previous runs never
 * collide. Handles allow [a-z0-9_], so the suffix must not contain '-'. */
export function runSuffix(): string {
  return `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 7)}`;
}

export interface RunIdentity {
  email: string;
  handle: string;
  password: string;
  slug: string;
  title: string;
}

export function goldenIdentity(suffix: string): RunIdentity {
  return {
    email: `e2e.golden.${suffix}@example.com`,
    handle: `e2egolden_${suffix}`,
    password: `e2e-password-${suffix}`,
    slug: `e2e-golden-${suffix}`,
    title: `E2E Golden ${suffix}`
  };
}

export function curationIdentity(suffix: string): RunIdentity {
  return {
    email: `e2e.curation.${suffix}@example.com`,
    handle: `e2ecurator_${suffix}`,
    password: `e2e-password-${suffix}`,
    slug: `e2e-curation-${suffix}`,
    title: `E2E Curation ${suffix}`
  };
}

export function lifecycleIdentity(suffix: string): RunIdentity {
  return {
    email: `e2e.lifecycle.${suffix}@example.com`,
    handle: `e2elifecycle_${suffix}`,
    password: `e2e-password-${suffix}`,
    slug: `e2e-lifecycle-${suffix}`,
    title: `E2E Lifecycle ${suffix}`
  };
}

export function filesIdentity(suffix: string): RunIdentity {
  return {
    email: `e2e.files.${suffix}@example.com`,
    handle: `e2efiles_${suffix}`,
    password: `e2e-password-${suffix}`,
    slug: `e2e-files-${suffix}`,
    title: `E2E Files ${suffix}`
  };
}

export function tagsIdentity(suffix: string): RunIdentity {
  return {
    email: `e2e.tags.${suffix}@example.com`,
    handle: `e2etags_${suffix}`,
    password: `e2e-password-${suffix}`,
    slug: `e2e-tags-${suffix}`,
    title: `E2E Tags ${suffix}`
  };
}

// The seeded e2e admin (scripts/e2e.sh seeds it with SEED_ADMIN_EMAIL /
// SEED_ADMIN_PASSWORD — defaults MUST match the script). A dedicated email
// keeps the suite off any "real" admin account on a long-lived stack.
export function adminCredentials(): { email: string; password: string } {
  return {
    email: process.env.E2E_ADMIN_EMAIL ?? 'e2e-admin@prepass.local',
    password: process.env.E2E_ADMIN_PASSWORD ?? 'e2e-admin-throwaway-password'
  };
}

export function baseUrl(): string {
  return process.env.E2E_BASE_URL ?? 'http://127.0.0.1:8080';
}

// ---------------------------------------------------------------- test data

/** The trivial correct solution for the echo statements: read stdin, strip,
 * print. exact_match normalizes whitespace noise, so the trailing newline
 * print() adds matches the expected output. */
export const ECHO_SOLUTION = 'import sys\nprint(sys.stdin.read().strip())\n';

/** The trivial correct solution for the files-mode statements: copy the
 * staged `input/in.txt` to `output/out.txt` (file_diff compares the output
 * tree against the expected files, bytes-normalized). */
export const FILES_COPY_SOLUTION =
  "import os\nos.makedirs('output', exist_ok=True)\ndata = open('input/in.txt').read()\nopen('output/out.txt', 'w').write(data)\n";

/** Statement markdown with a markdown feature (bold) the statement-page
 * assertions verify actually renders (Phase 13 markdown infrastructure). */
export const STATEMENT_MD = [
  'Read a line from stdin and **echo it back** exactly.',
  '',
  '- one visible example below',
  '- hidden subtasks judge your program',
  '',
  'No tricks — the expected output is the input, verbatim.'
].join('\n');

// Smoke-proven budgets (scripts/smoke.sh uses the same values and scores
// 100% in CI): the form defaults (100/500 ms) would let the time curve decay
// a slow-but-correct Python startup below 100%.
const TIME_TARGET_MS = '1000';
const TIME_LIMIT_MS = '5000';

// ---------------------------------------------------------------- UI flows

/** Register a fresh user through the real UI (/login?mode=register). The
 * redirect to /statements only happens on success (errors render an Alert
 * and stay put), so the URL assertion is decisive. */
export async function registerViaUi(page: Page, identity: RunIdentity): Promise<void> {
  await page.goto('/login?mode=register');
  await page.getByLabel('Email').fill(identity.email);
  await page.getByLabel('Handle').fill(identity.handle);
  await page.getByLabel('Password').fill(identity.password);
  // Scope to the form — the nav carries its own "Create account" button.
  await page.locator('form').getByRole('button', { name: 'Create account' }).click();
  await expect(page).toHaveURL(/\/statements$/);
  await expect(page.locator('.site-nav')).toContainText(identity.handle);
}

/** Log in through the real UI (/login, Sign in tab). */
export async function loginViaUi(page: Page, email: string, password: string): Promise<void> {
  await page.goto('/login');
  await page.getByLabel('Email').fill(email);
  await page.getByLabel('Password').fill(password);
  // Scope to the form — the nav carries its own "Sign in" button.
  await page.locator('form').getByRole('button', { name: 'Sign in' }).click();
  await expect(page).toHaveURL(/\/statements$/);
}

export interface AuthorViaUiOptions {
  identity: RunIdentity;
  /** Include a (correct) reference solution — required for curation. */
  withReferenceSolution?: boolean;
  /** Hidden subtasks to author beyond the form's default example+1. */
  extraHiddenSubtasks?: number;
  /** Phase 28: tag NAMES to assign through the chips input — each goes
   *  through the suggestion list (an existing tag matches; a new one gets
   *  the "Create" affordance — the API's assign-or-create rule). */
  tags?: string[];
  /** Phase 28: the difficulty select value ('1'–'5'; omitted = unset). */
  difficulty?: string;
}

/** Author a statement through the real authoring form and land on the edit
 * page. Example = subtask 1 (form default), hidden = subtask 2 (+ extras).
 * Input/expected values are unique per run (they carry the suffix). */
export async function authorViaUi(page: Page, options: AuthorViaUiOptions): Promise<void> {
  const { identity } = options;
  await page.goto('/statements/new');

  await page.getByLabel('Title').fill(identity.title);
  await page.getByLabel('Slug (optional)').fill(identity.slug);
  await page.getByLabel('Statement text (markdown)').fill(STATEMENT_MD);
  // Language (Python) and I/O mode (stdin) are the form defaults — the
  // statement spec requires exactly those; no select interaction needed.

  if (options.withReferenceSolution) {
    // The reference-solution editor lives in a collapsed <details>. Phase
    // 20: solutions are 0..5 ROWS — add one, then fill it. Its language
    // select defaults to the statement language (python — which the
    // curation submit endpoint and the quality lint require to match).
    await page.locator('details.ref-details summary').click();
    await page.getByRole('button', { name: '+ Add reference solution' }).click();
    await page.locator('.ref-row').first().getByLabel('Source').fill(ECHO_SOLUTION);
  }

  const cards = page.locator('.subtask');
  // Form default: subtask 1 (example, checkbox pre-checked) + subtask 2.
  await expect(cards).toHaveCount(2);

  // Subtask 1: the example (checkbox pre-checked → "Example — visible").
  await fillSubtaskUi(cards.nth(0), `hello-e2e-${identity.slug}`);
  // Subtask 2: the first hidden subtask.
  await fillSubtaskUi(cards.nth(1), `world-e2e-${identity.slug}`);
  for (let i = 2; i < 2 + (options.extraHiddenSubtasks ?? 0); i++) {
    await page.getByRole('button', { name: '+ Add subtask' }).click();
    await expect(cards).toHaveCount(i + 1);
    await fillSubtaskUi(cards.nth(i), `extra-e2e-${identity.slug}-${i}`);
  }

  // Phase 28: the difficulty select + the tag chips input. The tag control
  // is a suggestion list: typing offers the existing matches (from
  // GET /api/tags) or a "Create" affordance for a new name — clicking the
  // first option covers both (the API assigns/creates by name).
  if (options.difficulty) {
    await page.getByLabel('Difficulty (optional)', { exact: true }).selectOption(options.difficulty);
  }
  for (const name of options.tags ?? []) {
    const tagInput = page.getByLabel('Tags (optional)', { exact: true });
    await tagInput.fill(name);
    const tagInputRoot = page.locator('.tag-input');
    await tagInputRoot.locator('.suggestion').first().click();
    // The chip landed (the control clears its draft after each add).
    await expect(tagInputRoot.locator('.chip', { hasText: name })).toBeVisible();
  }

  await page.getByRole('button', { name: 'Create statement (draft)' }).click();
  await expect(page).toHaveURL(new RegExp(`/author/statements/${identity.slug}/edit$`));
}

/** Fill one subtask card: generous smoke-proven budgets, exact comparison
 * (default), unique input/expected pair. Weight/memory stay at defaults. */
async function fillSubtaskUi(card: Locator, inputText: string): Promise<void> {
  await card.getByLabel('Time target (ms)').fill(TIME_TARGET_MS);
  await card.getByLabel('Time limit (ms)').fill(TIME_LIMIT_MS);
  await card.getByLabel('Input').fill(inputText);
  await card.getByLabel('Expected output').fill(inputText);
}

/** Publish the draft from the edit page and assert the published state. */
export async function publishViaUi(page: Page): Promise<void> {
  await page.getByRole('button', { name: 'Publish', exact: true }).click();
  await expect(page.locator('.edit-badges')).toContainText('published');
  await expect(page.getByRole('link', { name: 'View published' })).toBeVisible();
}

// ---------------------------------------------------------------- admin UI

/** Promote a user to curator through the real /admin UI (role select on the
 * user's row → onchange saves). The users list is newest-first, so a
 * just-registered user is on page 1; the row is still scoped by handle. */
export async function promoteToCuratorViaAdminUi(
  page: Page,
  handle: string
): Promise<void> {
  await page.goto('/admin');
  const row = page.locator('tbody tr', { hasText: handle }).first();
  await expect(row).toBeVisible();
  const roleSelect = row.getByLabel(`Role for ${handle}`);
  await roleSelect.selectOption('curator');
  await expect(page.locator('.pp-alert--success')).toContainText(`${handle} is now curator`);
  await expect(roleSelect).toHaveValue('curator');
}

// ---------------------------------------------------------------- API setup
// (ui-verification spec only: fixture data via the API so the browser tests
// stay lean — the UI flows themselves are covered by the golden/curation
// specs. The API is the same contract the UI speaks.)

export interface ApiFixture {
  token: string;
  userId: string;
  handle: string;
  slug: string;
  submissionId: string;
}

async function apiJson<T>(
  ctx: Awaited<ReturnType<typeof request.newContext>>,
  method: 'GET' | 'POST' | 'PUT' | 'PATCH',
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

/** Register + author + publish + submit + wait for `scored`, all through the
 * API. Returns everything the 375px/results checks need. */
export async function createScoredFixtureViaApi(suffix: string): Promise<ApiFixture> {
  const identity = goldenIdentity(suffix);
  const ctx = await request.newContext();
  try {
    const registered = await apiJson<{ token: string; user: { id: string; handle: string } }>(
      ctx,
      'POST',
      '/api/auth/register',
      { data: { email: identity.email, password: identity.password, handle: identity.handle } }
    );
    const token = registered.token;

    const subtask = (input: string) => ({
      is_example: false,
      weight: 1,
      time_target_ms: 1000,
      time_limit_ms: 5000,
      memory_limit_mb: 256,
      comparison: 'exact',
      input_text: input,
      expected_output: input
    });
    const created = await apiJson<{ slug: string }>(ctx, 'POST', '/api/statements', {
      token,
      data: {
        title: identity.title,
        statement_md: STATEMENT_MD,
        language: 'python',
        io_mode: 'stdin',
        subtasks: [
          { ...subtask(`fixture-example-${identity.slug}`), is_example: true },
          subtask(`fixture-hidden-${identity.slug}`)
        ]
      }
    });
    await apiJson(ctx, 'POST', `/api/author/statements/${created.slug}/publish`, { token });

    // Multipart source upload (the JSON helper doesn't fit).
    const submitRes = await ctx.fetch(`${baseUrl()}/api/statements/${created.slug}/submissions`, {
      method: 'POST',
      headers: { Authorization: `Bearer ${token}` },
      multipart: {
        file: {
          name: 'solution.py',
          mimeType: 'text/x-python',
          buffer: Buffer.from(ECHO_SOLUTION)
        }
      }
    });
    const submitText = await submitRes.text();
    if (!submitRes.ok()) {
      throw new Error(`submit → HTTP ${submitRes.status}: ${submitText.slice(0, 300)}`);
    }
    const submitted = JSON.parse(submitText) as { id: string };

    // Wait for the real worker + sandbox to score it (generous: cold image
    // pulls included — same budget as scripts/smoke.sh's SMOKE_TIMEOUT).
    await expect
      .poll(
        async () => {
          const detail = await apiJson<{ status: string; failure_reason: string | null }>(
            ctx,
            'GET',
            `/api/submissions/${submitted.id}`,
            { token }
          );
          if (detail.status === 'failed') {
            throw new Error(`fixture submission failed: ${detail.failure_reason}`);
          }
          return detail.status;
        },
        { timeout: 240_000, intervals: [2_000] }
      )
      .toBe('scored');

    return {
      token,
      userId: registered.user.id,
      handle: registered.user.handle,
      slug: created.slug,
      submissionId: submitted.id
    };
  } finally {
    await ctx.dispose();
  }
}

/** Register + author + publish a statement through the API — no submission.
 *
 * The lean sibling of `createScoredFixtureViaApi` for specs that need
 * ≥1 card on the BROWSE page on a FRESH volume: CI wipes the production
 * volume (`down -v`), and specs running alphabetically early (e.g.
 * browse-race) must never depend on ambient data from other specs. The
 * returned slug/title carry the per-run suffix, so callers scope their
 * assertions to them (the suite's isolation contract — never "the first
 * row"). API-created statements are always `user_uploaded` + published →
 * they appear on the browse User-created tab. */
export async function publishStatementViaApi(
  suffix: string
): Promise<{ slug: string; title: string }> {
  const email = `e2e.browse.${suffix}@example.com`;
  const handle = `e2ebrowse_${suffix}`;
  const password = `e2e-password-${suffix}`;
  const title = `E2E Browse ${suffix}`;
  const slug = `e2e-browse-${suffix}`;

  const ctx = await request.newContext();
  try {
    const registered = await apiJson<{ token: string }>(ctx, 'POST', '/api/auth/register', {
      data: { email, password, handle }
    });
    const token = registered.token;

    const subtask = (input: string) => ({
      is_example: false,
      weight: 1,
      time_target_ms: 1000,
      time_limit_ms: 5000,
      memory_limit_mb: 256,
      comparison: 'exact',
      input_text: input,
      expected_output: input
    });
    const created = await apiJson<{ slug: string }>(ctx, 'POST', '/api/statements', {
      token,
      data: {
        title,
        statement_md: STATEMENT_MD,
        language: 'python',
        io_mode: 'stdin',
        subtasks: [
          { ...subtask(`example-${slug}`), is_example: true },
          subtask(`hidden-${slug}`)
        ]
      }
    });
    await apiJson(ctx, 'POST', `/api/author/statements/${created.slug}/publish`, { token });
    return { slug: created.slug, title };
  } finally {
    await ctx.dispose();
  }
}
