#!/usr/bin/env bash
# Prepass browser E2E harness (Phase 15) — full lifecycle, one command.
#
# Mirrors the smoke discipline (scripts/smoke.sh + the CI smoke job) but for
# the Playwright suite in apps/e2e: renders a throwaway deploy/.env if
# missing, brings the production stack up, waits for health, seeds the e2e
# admin, runs the browser specs against the REAL UI, and tears the stack
# back down. Runnable locally AND from CI the same way (`make e2e`).
#
# What runs: apps/e2e/tests — golden path (register → author → publish →
# submit → scored 100%), curation path (submit → auto-check → admin promotes
# curator → approve → Curated badge), and the Phase 13/14 deferred
# verifications (404, 375px, dark mode, modal focus trap, tabs keyboard).
# Judging is REAL (worker + Docker sandbox) — the pinned python image is
# pulled on demand on a cold host; budgets are generous accordingly.
#
# Env:
#   E2E_BASE_URL        stack base URL (default http://127.0.0.1:8080 —
#                       match deploy/.env WEB_PORT if you changed it)
#   E2E_KEEP_STACK      1 = leave the stack running after the run (debugging;
#                       the default tears it down — data persists in the
#                       named volumes either way)
#   E2E_ADMIN_EMAIL     seeded e2e admin email
#                       (default e2e-admin@prepass.local — a DEDICATED
#                       identity so the suite never touches a "real" admin
#                       account on a long-lived stack)
#   E2E_ADMIN_PASSWORD  seeded e2e admin password (default: a throwaway
#                       value — fine for the throwaway local/CI stack; the
#                       spec and this script share the defaults)
#   E2E_ALLOW_DEFAULT_ADMIN
#                       1 = opt in to seeding the DEFAULT e2e admin
#                       credentials. Both defaults are public in this repo and
#                       persist across restarts on any stack where e2e ran —
#                       without this var the script REFUSES to run unless BOTH
#                       E2E_ADMIN_EMAIL and E2E_ADMIN_PASSWORD are overridden
#                       with private values (review M4; DEPLOY.md §7.1). Use
#                       for throwaway/CI stacks only.
#
# Requires: docker, pnpm, curl, openssl. The production stack must NOT be
# sharing its Postgres with anything you care about — this is the
# deploy/ stack (project prepass-prod), the same one `make smoke` targets.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

BASE_URL="${E2E_BASE_URL:-http://127.0.0.1:8080}"
KEEP_STACK="${E2E_KEEP_STACK:-0}"
# The suite's default e2e admin identity — PUBLIC in this repo. Named
# constants so the opt-in guard below can never drift from the defaults here.
DEFAULT_ADMIN_EMAIL="e2e-admin@prepass.local"
DEFAULT_ADMIN_PASSWORD="e2e-admin-throwaway-password"
ADMIN_EMAIL="${E2E_ADMIN_EMAIL:-$DEFAULT_ADMIN_EMAIL}"
ADMIN_PASSWORD="${E2E_ADMIN_PASSWORD:-$DEFAULT_ADMIN_PASSWORD}"
BROWSERS_DIR="$ROOT/apps/e2e/.playwright-browsers"

step() { printf '\n→ %s\n' "$*"; }
fail() { printf '\n✗ %s\n' "$*" >&2; exit 1; }

# --- opt-in guard for the default e2e admin (review M4) ------------------------
# The default admin credentials are public in this repo, and teardown keeps the
# named volumes — an un-overridden run would plant a known admin login on ANY
# deployment where e2e has run, surviving every restart. Refuse to seed them
# unless the operator opts in explicitly: E2E_ALLOW_DEFAULT_ADMIN=1 (for
# throwaway/CI stacks), or private overrides for BOTH E2E_ADMIN_EMAIL and
# E2E_ADMIN_PASSWORD. Placement matters: this runs BEFORE `trap teardown EXIT`
# on purpose — a guard failure must NOT trigger teardown, which would
# `make deploy-down` a stack this script never started.
if [ "${E2E_ALLOW_DEFAULT_ADMIN:-}" != "1" ] \
  && { [ "$ADMIN_EMAIL" = "$DEFAULT_ADMIN_EMAIL" ] || [ "$ADMIN_PASSWORD" = "$DEFAULT_ADMIN_PASSWORD" ]; }; then
  fail "refusing to seed the publicly-known default e2e admin (review M4).
  These credentials are public in this repo and would persist on this stack
  across restarts on any deployment where e2e has run. Two escape hatches:
    1. throwaway/CI stack you don't care about: set E2E_ALLOW_DEFAULT_ADMIN=1
    2. long-lived stack: override BOTH E2E_ADMIN_EMAIL and E2E_ADMIN_PASSWORD
       with private values (the suite reads the same vars).
  See docs/DEPLOY.md §7.1."
fi

# Teardown runs on every exit path (pass OR fail) unless explicitly kept —
# `make e2e` is then idempotent: the next run brings the stack straight back.
teardown() {
  if [ "$KEEP_STACK" = "1" ]; then
    step "keeping the production stack up (E2E_KEEP_STACK=1)"
  else
    step "stopping the production stack (data persists in the named volumes)"
    make deploy-down || true
  fi
}
trap teardown EXIT

# --- prerequisites ------------------------------------------------------------

command -v docker >/dev/null 2>&1 || fail "docker is required (the suite drives the production stack)"
command -v pnpm >/dev/null 2>&1 || fail "pnpm is required (apps/e2e)"
command -v curl >/dev/null 2>&1 || fail "curl is required (health waits)"

# Sandboxed agent sessions can deny writes to ~/.docker — buildx then dies on
# its "builder last activity" bookkeeping and `deploy-up --build` fails. When
# the directory isn't writable, fall back to the classic builder
# (DOCKER_BUILDKIT=0), which is daemon-side and writes nothing client-side.
# Normal machines keep the default buildx path untouched.
BUILDX_ACTIVITY_DIR="${DOCKER_CONFIG:-$HOME/.docker}/buildx/activity"
if ! mkdir -p "$BUILDX_ACTIVITY_DIR" 2>/dev/null || [ ! -w "$BUILDX_ACTIVITY_DIR" ]; then
  export DOCKER_BUILDKIT=0
  printf '\n→ note: %s is not writable — using the classic docker builder for image builds\n' \
    "${DOCKER_CONFIG:-$HOME/.docker}"
fi

# --- 1. deploy/.env (throwaway render if missing; NEVER overwrite) -------------

if [ ! -f deploy/.env ]; then
  step "deploy/.env missing — rendering throwaway values (gitignored; CI does the same)"
  command -v openssl >/dev/null 2>&1 || fail "openssl is required to render deploy/.env"
  (
    umask 077
    printf 'POSTGRES_PASSWORD=%s\nJWT_SECRET=%s\n' \
      "$(openssl rand -hex 16)" "$(openssl rand -hex 32)" > deploy/.env
  )
fi

# --- 2. workspace deps + chromium (both idempotent) -----------------------------

step "installing workspace dependencies"
pnpm install --frozen-lockfile

step "installing Playwright chromium (idempotent)"
PLAYWRIGHT_BROWSERS_PATH="$BROWSERS_DIR" \
  pnpm --dir apps/e2e exec playwright install chromium

# --- 3. production stack ---------------------------------------------------------

step "building + starting the production stack"
make deploy-up

step "waiting for the API at $BASE_URL"
for _ in $(seq 1 120); do
  if curl -fsS "$BASE_URL/health/ready" >/dev/null 2>&1; then break; fi
  sleep 2
done
curl -fsS "$BASE_URL/health/ready" >/dev/null \
  || fail "the stack never became healthy at $BASE_URL (check: make deploy-logs)"
step "stack healthy"

# --- 4. seed the e2e admin (idempotent; dedicated identity) ---------------------

step "seeding the e2e admin ($ADMIN_EMAIL)"
SEED_ADMIN_EMAIL="$ADMIN_EMAIL" SEED_ADMIN_PASSWORD="$ADMIN_PASSWORD" make deploy-seed

# --- 5. the suite ----------------------------------------------------------------

step "running the Playwright E2E suite against $BASE_URL"
export E2E_BASE_URL="$BASE_URL"
export E2E_ADMIN_EMAIL="$ADMIN_EMAIL"
export E2E_ADMIN_PASSWORD="$ADMIN_PASSWORD"
export PLAYWRIGHT_BROWSERS_PATH="$BROWSERS_DIR"

if pnpm --dir apps/e2e test; then
  step "✓ E2E passed — golden path, curation path and UI verifications are green"
else
  status=$?
  {
    printf '\n✗ E2E failed — failure artifacts:\n'
    printf '  traces + screenshots: apps/e2e/test-results/\n'
    printf '  HTML report:           apps/e2e/playwright-report/  (pnpm --dir apps/e2e report)\n'
    printf '  live stack:            E2E_KEEP_STACK=1 make e2e keeps it up for debugging\n'
  } >&2
  exit "$status"
fi