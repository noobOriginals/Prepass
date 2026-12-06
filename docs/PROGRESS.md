# Prepass — phase progress tracker

The 30-second answer to "what's done, what's next?" for a new session.
**Read this first** — before scouting code, before starting anything.

**Rules**

- `AGENTS.md` §4 checkboxes are the phase-completion record (committed with the phase).
- This file mirrors them with operational detail: what's done, verify commands, key files, gotchas.
- Update in the same commit as a phase completion or a blocker. A stale tracker is worse than none — fix it as soon as you notice.
- Do not duplicate `docs/PLAN.md` product spec here. Status + verify + notes only.

## Current state

| Phase | Status | Commit |
|---|---|---|
| 0 — Repository bootstrap & tooling | ✅ Done | `3fc82da` (+ CI fix `37fecfc`) |
| 1 — Database schema & migrations | ✅ Done | (this commit) |
| 2 — Auth & API foundation | Not started | — |
| 3 — Statements & subtasks (authoring & browse) | Not started | — |
| 4 — Judging engine | Not started | — |
| 5 — Submissions & results | Not started | — |
| 6 — Curation workflow | Not started | — |
| 7 — Admin & rate limits | Not started | — |
| 8 — Hardening & deploy | Not started | — |

**Next up: Phase 2 — Auth & API foundation** (no work started yet)

## Phase details

### Phase 0 — Repository bootstrap & tooling — ✅ Done

**Commit(s)**: `3fc82da` (phase 0), `37fecfc` (CI: pin pnpm version in web job)
**Scope**: working monorepo skeleton, git initialized, CI-ready

**Done**
- Cargo workspace: `apps/api` (`prepass-api`, axum) + `apps/worker` (`prepass-worker`, tokio skeleton); pnpm workspace (`apps/web`, SvelteKit)
- API: `GET /health` → `ok` (config via env, default `127.0.0.1:8080`); worker: startup log + idle heartbeat
- Frontend: SvelteKit 3 + adapter-node, `/` and `/about` pages, `svelte-check` clean, `vite build` passes
- Dev services: `docker-compose.yml` — Postgres 16 + Redis 7 (healthchecks, bound to 127.0.0.1)
- `.env.example` (no secrets; `.env` gitignored), README skeleton, Makefile, `.github/workflows/ci.yml` (rust + web + compose jobs), `.githooks` pre-commit/pre-push (`make hooks` installs them; per-clone)
- Quality gates green: `cargo fmt --check` / `clippy -D warnings` / `check` / `test` (0 tests), `pnpm check`, `pnpm build`
- Verified by hand: compose health checks green; `make dev` → API `/health` = `ok`; hooks run

**Key files**: `Cargo.toml`, `apps/api/src/main.rs`, `apps/worker/src/main.rs`, `apps/web/vite.config.ts`, `docker-compose.yml`, `Makefile`, `.github/workflows/ci.yml`

**Verify by**:
```sh
make check                          # cargo check/test + frontend check
docker compose up -d postgres redis # then: curl -s 127.0.0.1:8080/health
make hooks                          # run once per clone
```

**Notes / gotchas**
- CI was initially broken (`pnpm/action-setup` had no `version` and no `packageManager` field → action failed); fixed by pinning `version: 12.26.0` in `.github/workflows/ci.yml`. **Pushed, awaiting first green CI run.** If CI fails, read the log — do not dismiss.
- A root `package.json` with `packageManager: pnpm@x` was deliberately **not** added: pnpm 12 locks the whole `@pnpm/exe` distribution (~180 lockfile lines) as a `packageManagerDependency`. Version is pinned in CI only.
- SvelteKit 3: no `svelte.config.js` — config lives in `apps/web/vite.config.ts` via the `sveltekit(...)` plugin; TypeScript pinned to `^6` (kit 3 / svelte-check require `<7`).
- `make dev-web` (vite dev server) was not smoke-tested by hand; `pnpm check` and `pnpm build` were.
- Git hooks are per-clone — run `make hooks` after every fresh clone before committing.

### Phase 1 — Database schema & migrations — ✅ Done

**Scope**: Postgres schema matching PLAN.md §3 via sqlx migrations.
**Done**
- `migrations/0001_init.sql` — enums (user_role, statement_category, curation_status, statement_status,
  language, io_mode, comparison_type), `set_updated_at()` trigger function, `users`, `statements`,
  `subtasks`; unique email/handle/slug, `UNIQUE (statement_id, position)`, check constraints
  (`position >= 0`, `weight > 0`, `time_limit_ms >= time_target_ms`, `memory_limit_mb > 0`,
  `hidden = NOT is_example`, numeric tolerance requires `tolerance`, input/expected output required)
- `migrations/0002_judging.sql` — submission_status + subtask_verdict enums; `submissions`
  (source_file = storage key), `judge_runs`, `subtask_results` (unique per run+subtask),
  `scores` (cached aggregate per user+statement)
- `migrations/0003_curation.sql` — curation_decision enum; `curation_requests`; `rate_limit_configs`
  seeded with `submission_per_user_hour = 15`
- Tooling: `cargo run -p prepass-api --bin migrate` (applies `migrations/`), `--bin seed`
  (upserts admin user, argon2id hash; `SEED_ADMIN_EMAIL`/`SEED_ADMIN_PASSWORD` env, insecure
  defaults + warning); Makefile targets `db-migrate`, `db-seed`, `test-schema`
- Schema integration tests (`apps/api/tests/schema.rs`, 7 tests): migrations apply cleanly and
  are idempotent on a throwaway DB; all 9 tables + enum labels exist; updated_at triggers on
  every mutable table; unique/check constraints reject bad rows; rate limit default = 15 and
  admin-editable; seed bin creates an argon2id admin. Tests skip (with a warning) when
  `DATABASE_URL` is unset; CI `schema` job runs them against a postgres:16-alpine service
- README quickstart updated (db-migrate/db-seed/test-schema)

**Key files**: `migrations/*.sql`, `apps/api/src/bin/migrate.rs`, `apps/api/src/bin/seed.rs`,
`apps/api/tests/schema.rs`, `.github/workflows/ci.yml` (schema job)

**Verify by**:
```sh
make up && make db-migrate && make db-seed   # fresh empty DB
cargo test -p prepass-api                  # schema tests (needs running Postgres)
```

**Notes / gotchas**
- "Exactly one example subtask per statement" and "memory_limit_mb ≤ harness max
  (`HARNESS_MEMORY_MAX_MB`)" are app-code concerns (Phase 3/4); the DB only enforces the
  structural constraints above.
- `hidden` has no default: example subtasks must explicitly pass `hidden = false` (the
  `hidden = NOT is_example` check makes the invariant explicit at insert time).
- The seed bin's default handle is `admin`; if another user already owns that handle the
  upsert fails with a unique-constraint error (dev-only tool, acceptable).
- Local `.env` was created from `.env.example` during verification (gitignored, not committed).

### Phases 2–8 — Not started

| Phase | One-line scope |
|---|---|
| 2 — Auth & API foundation | Argon2id + JWT, users CRUD, roles, error types, config loading, health endpoint, pagination helpers |
| 3 — Statements & subtasks | Statement/subtask CRUD + validation, browse UI (Curated / User-created), no hidden subtask data to frontend |
| 4 — Judging engine | Redis queue + worker, Docker sandbox, Python/C++/Java pipelines, stdin/stdout + file-based I/O, scoring (output/time/memory), aggregate over hidden subtasks |
| 5 — Submissions & results | Upload flow, status tracking, results page, rate limiting (15/user/hr default), reference solution behind explicit spoiler prompt |
| 6 — Curation workflow | Submit-for-curation, auto-check vs reference solutions, curator approve/reject, badges + liability disclaimer |
| 7 — Admin & rate limits | Admin UI/API: manage curators, view jobs/submissions, edit RateLimitConfig with audit trail |
| 8 — Hardening & deploy | Production Dockerfiles, compose profile, env-based config, health checks, security review pass, fresh-VM deploy doc |
