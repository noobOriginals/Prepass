---
name: prepass-gates
description: Use before committing or pushing, when choosing which tests/gates to run for a change, or when a gate fails — make-target decision tree, hooks/CI mapping, red-gate triage rules.
---

# Prepass — quality gates

`make` is the single entry point (AGENTS.md §5). This skill: which gate for
which change, what runs automatically, and what to do when something is red.

## Decision tree — gates by blast radius

| Change touches | Run (minimum) |
|---|---|
| Docs only (`docs/`, README, comments) | Link/consistency sanity; still keep the commit scoped |
| Rust API / shared crates | `make lint` + `make test` |
| Worker / judging / sandbox / languages | `make lint` + `make test` + `make test-judging` |
| Frontend (`apps/web`) | `make web-check` + `make web-test` |
| Both | `make check` (fmt + clippy + test + web-test) |
| Migrations | `make test` (every test uses a throwaway DB — that proves clean migrations on a fresh DB) + `make db-migrate` sanity |
| Authz / DTOs / user-visible surfaces | `make check` + the authz matrix & leak scans (`cargo test -p prepass-api --test phase34_authz --test phase34_leaks`) |
| Deploy configs / compose / scripts | `make check` + `make smoke` (needs the production stack) |
| E2E specs | `make e2e` |
| Security-sensitive wave | All of the above + `make audit` |

In doubt, run `make check` — the standard "done" gate for code changes.

## Gate contents

- `make lint` = `make fmt` + `make clippy` (no warnings allowed)
- `make test` = `cargo test --workspace` (brings up Postgres + Redis first via `make up`)
- `make test-judging` = Docker-sandbox judging/containment tests (images pulled on demand)
- `make check` = lint + test + web-test (and `make web-check` for the build)
- `make web-check` = svelte-check + build; `make web-test` = vitest (sanitization, theme, UI infra)
- `make audit` = cargo audit + pnpm audit (the known chrono-unmaintained warning is tracked)
- `make e2e` / `make smoke` = browser E2E / production smoke vs the production stack (`scripts/e2e.sh`, `scripts/smoke.sh`)

## What runs automatically

- **pre-commit** (`.githooks/pre-commit`): `make lint` + `pnpm --dir apps/web check`
- **pre-push**: `make test` + frontend build + `make web-test`
- **CI** (`.github/workflows/ci.yml`): rust lint/test · web check/tests · judging ·
  judging under gVisor (`judging-runsc`) · audit · compose validation · smoke
- Install with `make hooks`. Bypass: `SKIP_PRE_COMMIT=1` / `SKIP_PRE_PUSH=1` —
  emergencies only (AGENTS.md §6).

## When a gate is red

1. Read the failure — it is usually precise. Fix the cause; never silence the
   check (no `--no-verify`, no warning allowances, no test skips as first resort).
2. Environmental failure (services down, Docker wedged, port conflict):
   `make up`; see the `prepass-dev` skill gotchas (OrbStack wedge).
3. The fix is outside your unit's scope: stop, record it in
   `docs/PROGRESS.md`, and tell the user. Never mark a unit complete on a red gate.
4. Suspect pre-existing red (unrelated to your change): verify on a clean tree
   (`git stash` or a fresh checkout) before assuming you broke it; document findings.

## Adding a new test step

Add a make target and wire it into `check`/CI — never just document a bare
command (AGENTS.md §5a). When renaming/removing a target, update every place
that documents it (README, AGENTS.md, docs/, CI, hooks).