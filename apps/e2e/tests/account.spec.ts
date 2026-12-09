// Account self-service spec (Phase 22): the /account page through the real
// UI — profile info, the nav "Account" link, change handle (success), and
// change password ending in the documented session UX: the change bumps
// auth_version (Phase 10), so EVERY session — including this one — is
// invalidated; the user lands on /login with a "password changed" notice
// and signs in with the new password.
//
// Isolation: fresh user + unique handle per run (runSuffix); nothing shared
// is mutated. The 409-on-taken / invalid-handle / wrong-current-password
// branches are API-pinned (apps/api/tests/phase22.rs) — this spec covers
// the happy paths + the session UX.
import { test, expect } from '@playwright/test';
import { loginViaUi, registerViaUi, runSuffix } from './helpers';

test('account: profile renders, handle changes, password change invalidates the session', async ({
  page
}) => {
  const suffix = runSuffix();
  const identity = {
    email: `e2e.account.${suffix}@example.com`,
    handle: `e2eaccount_${suffix}`,
    password: `e2e-password-${suffix}`,
    slug: `e2e-account-${suffix}`,
    title: `E2E Account ${suffix}`
  };
  const newHandle = `e2erenaed_${suffix}`;
  const newPassword = `e2e-new-password-${suffix}`;

  // ---- 1. register + the nav carries the Account link ---------------------
  await registerViaUi(page, identity);
  await expect(page.locator('.site-nav').getByRole('link', { name: 'Account' })).toBeVisible();

  // ---- 2. /account renders the read-only profile --------------------------
  await page.getByRole('link', { name: 'Account' }).first().click();
  await expect(page).toHaveURL(/\/account$/);
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Account');
  const profile = page.locator('.pp-card', { hasText: 'Profile' });
  await expect(profile).toContainText(identity.email);
  await expect(profile).toContainText(identity.handle);
  await expect(profile).toContainText('user'); // role badge
  await expect(profile).toContainText('Member since');

  // ---- 3. change handle — success updates the display ---------------------
  await page.getByLabel('Handle').fill(newHandle);
  await page.getByRole('button', { name: 'Save handle' }).click();
  await expect(page.locator('.pp-alert--success')).toContainText(newHandle);
  await expect(profile).toContainText(newHandle);

  // ---- 4. change password — the session UX: logged out, notice, re-sign-in
  await page.getByLabel('Current password').fill(identity.password);
  await page.getByLabel('New password').fill(newPassword);
  await page.getByRole('button', { name: 'Change password' }).click();
  // The change bumps auth_version (Phase 10) — every session, this one
  // included, is stale: the page logs out and redirects to /login with the
  // notice + a return path.
  await expect(page).toHaveURL(/\/login\?next=\/account&reason=password_changed$/);
  await expect(page.locator('.pp-alert--info')).toContainText('password was changed');

  // The old password no longer signs in (the API 401s; the login form
  // stays put with an error alert).
  await page.getByLabel('Email').fill(identity.email);
  await page.getByLabel('Password').fill(identity.password);
  await page.locator('form').getByRole('button', { name: 'Sign in' }).click();
  await expect(page.locator('.pp-alert--danger')).toContainText('invalid email or password');

  // The new password does — and the session reflects the new handle.
  await loginViaUi(page, identity.email, newPassword);
  await expect(page.locator('.site-nav')).toContainText(newHandle);
  await page.goto('/account');
  await expect(page.locator('.pp-card', { hasText: 'Profile' })).toContainText(newHandle);
});