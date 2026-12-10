# Prepass — phase progress tracker

The 30-second answer to "what's done, what's next?" for a new session.
**Read this first** — before scouting code, before starting anything.

> **Tooling note (current):** everything runs through the root `Makefile`
> (`make help`). `make test` / `make test-judging` / `make check` bring up
> Postgres + Redis automatically (`make up`, also run by agents via
> `make dev`) — do not run raw `cargo test` / `cargo clippy` / `pnpm check`
> commands as the entry point. CI calls the same make targets.
> Older verify commands in this file referenced bare commands; run the
> `make` equivalents instead.

> **Environment note (macOS + OrbStack):** OrbStack's file-sharing can wedge
> on bind mounts of host paths under `/Users` (esp. `~/Documents`) — sandbox
> containers then hang in `Created` and cannot be inspected/killed/removed
> until a full OrbStack restart (`osascript -e 'quit app "OrbStack"'; pkill
> -f -i orbstack; open -a OrbStack`). Mounts of `/tmp`, `$TMPDIR` and
> `/opt/homebrew` are unaffected — and the test suites stage under `$TMPDIR`,
> so all gates (and Linux CI) are unaffected. If it recurs, the user-level
> fixes are OrbStack's Documents-folder permission (System Settings) or a Mac
> restart. Details: Phase 12 notes.

**Rules**

- `AGENTS.md` §4 checkboxes are the phase-completion record (committed with the phase).
- This file mirrors them with operational detail: what's done, verify commands, key files, gotchas.
- Update in the same commit as a phase completion or a blocker. A stale tracker is worse than none — fix it as soon as you notice.
- Do not duplicate `docs/PLAN.md` product spec here. Status + verify + notes only.

## Current state

| Phase | Status | Commit |
|---|---|---|
| 0 — Repository bootstrap & tooling | ✅ Done | `3fc82da` (+ CI fix `37fecfc`) |
| 1 — Database schema & migrations | ✅ Done | `69919ec` |
| 2 — Auth & API foundation | ✅ Done | `2d9486c` |
| 3 — Statements & subtasks (authoring & browse) | ✅ Done | `29dd3a6` |
| 4 — Judging engine | ✅ Done | `65d359d` |
| 5 — Submissions & results | ✅ Done | `053c282` |
| 6 — Curation workflow | ✅ Done | `5efe20f` |
| 7 — Admin & rate limits | ✅ Done | `aeffb04` |
| 8 — Hardening & deploy | ✅ Done | `0ff2576` |
| 9 — Sandbox hardening, gVisor support & containment | ✅ Done | `01ed51c` (+ CI fixes `48072ca`, `a4998ef`; CI-verified run `48192429116`) |
| 10 — Sessions, throttles & admin security tooling | ✅ Done | `664df8c` |
| 11 — Reliable queue, retries, worker scale & accurate timing | ✅ Done | `49a8010` |
| 12 — Languages: Rust, C, Go | ✅ Done | `8fe9873` |
| 13 — Design system, dark mode & rich-text foundations | ✅ Done | `0f2b903` |
| 14 — Route migration & SPA polish | ✅ Done | `2b0d9a9` |
| 15 — E2E harness & CI | ✅ Done | `44aa0d4` |
| 16 — Operational readiness | ✅ Done | `6ebd70b` |
| 17 — Statement integrity & edit policy | ✅ Done | `38f4cec` |
| 18 — Moderation & statement lifecycle | ✅ Done | `e51b6eb` |
| 19 — Revision history & diffs | ✅ Done | `f1abe5e` |
| 20 — Statement validation, quality lint & reference solutions | ✅ Done | `729c685` |
| 21 — File-mode authoring & display | ✅ Done | `7318807` |
| 22 — Browse search, filter & account UX | ✅ Done | `eb961ba` |
| 23 — Test generators, stress testing & special-judge polish | ✅ Done | `b6b6796` |
| 24 — Curation v2: editorial review & comments | ✅ Done | `55b6fcb` |
| 25 — Profiles, contribution history & reputation | ✅ Done | `9b8a55d` |
| 26 — Favourites & collections | ✅ Done | `7559f64` |
| 27 — Discussions & community moderation | ✅ Done | `a0e008d` |
| 28 — Tags & difficulty ratings | ✅ Done | `747bce1` |
| 29 — Leaderboards | ✅ Done | `431ba2a` |
| 30 — Timed practice sessions | ✅ Done | `8a88ca5` |
| 31 — Contests: model, management & participation | ✅ Done | `30a441a` |
| 32 — Contests: standings & rules | ✅ Done | `f908811` |
| 33 — First-run & release hygiene | ✅ Done | `de8568c` |
| 34 — Security review & final verification | ✅ Done | _(this commit)_ |

**The v2 roadmap (phases 9–34) is COMPLETE — the app is releasable as 0.2.0.**
Phase 34 (the security review & final verification) closed the roadmap: the
authz matrix + hidden-data leak scans prove the security posture, the CSP hash
is verified in the production build, the audits + gVisor containment CI are
green, the `SECURITY.md` threat model + disclosure policy are final, and the
full gate suite ran green. **Release steps**: the `v0.1.0` (the phase-8 commit,
2026-12-06) + `v0.2.0` (the phase-34 commit) tags are pushed — the CHANGELOG
compare links resolve. **Follow-up candidates for the next iteration**:
(1) the `PATCH /api/me` current-password throttling (the Phase 22 carry-over —
needs the design decision: failure-only counting, a dedicated rate-limit key,
the lockout-DoS consideration); (2) the sqlx 0.9.x upgrade (clears the two
documented audit ignores — libsqlite3-sys / rsa, optional backends never
enabled); (3) the Phase 33 polish items (the non-atomic seed exists-check →
insert, the apps/e2e package version).

> **v2 roadmap (approved 2026-12-08):** phases 9–34 are planned and recorded in
> `docs/PLAN.md` §9 + `AGENTS.md` §4 — security & reliable judging infrastructure
> (9–12), foundations/design/E2E/ops (13–16), content integrity & authoring
> (17–23), curation v2 (24), community (25–27), competitive features (28–32),
> release (33–34). Work them strictly in order; each phase is one commit with
> its acceptance criteria verified via the make gates.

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
  seed now picks the next free handle (`admin2`, `admin3`, ...) instead of crashing.
  Production (`ENVIRONMENT=production`) refuses to seed without `SEED_ADMIN_PASSWORD`
  (and refuses known dev defaults); dev keeps the insecure-default + warning behavior.
- Local `.env` was created from `.env.example` during verification (gitignored, not committed).

### Phase 2 — Auth & API foundation — ✅ Done

**Scope**: working email/password auth, roles, API skeleton.
**Done**
- `prepass-api` restructured into a lib (`src/lib.rs` + modules) + thin binary;
  `router()` is shared between the binary and integration tests.
- `config.rs` — env-based config (`DATABASE_URL` required, `API_HOST/PORT`,
  `JWT_SECRET` required, `JWT_ACCESS_TTL_SECS` default 900); no secrets in code.
- `error.rs` — `ApiError` → `{"error": {"code", "message"}}`; 400/401/403/409/404/500;
  internal details logged, never sent to the client.
- `auth/` — Argon2id (OWASP params, PHC format, verify without leaking
  which inputs are well-formed); HS256 JWT issuance + validation (`sub` = user id,
  roles re-read from the DB on every request, so role changes take effect next request).
- `handlers/auth.rs` — `POST /api/auth/register` (201, 409 on duplicate, password ≥ 8),
  `POST /api/auth/login` (constant-ish, no email existence oracle), `GET /api/me`,
  `PATCH /api/me` (handle change; password change requires current password).
- `handlers/users.rs` — `GET /api/users` (admin-only, paginated + role filter, never
  leaks `password_hash`).
- `pagination.rs` — `?page` / `?per_page` (default 20, max 100, 400 on violation),
  `Page<T>` envelope `{items, page, per_page, total}`.
- `state.rs` (AppState: pool + config) and `/health` retained.
- Integration tests (`tests/auth.rs`, 17 tests): register/login/me flows,
  duplicate-conflict, invalid input rejection, 401 without/with bad token,
  role-gated 403/200, handle/password update rules, pagination validation,
  public `/health`. `tests/common/mod.rs` — isolated throwaway DB per test
  (retries + fresh names under parallel load). 17/17 green, plus 7 schema tests.
- `seed` bin now reuses the lib's `hash_password` (single Argon2id implementation).

**Key files**: `apps/api/src/lib.rs`, `auth/mod.rs`, `auth/jwt.rs`,
`auth/password.rs`, `handlers/auth.rs`, `handlers/users.rs`, `models.rs`,
`error.rs`, `config.rs`, `pagination.rs`, `state.rs`, `tests/auth.rs`,
`tests/common/mod.rs`

**Verify by**:
```sh
cargo test --workspace            # unit + auth + schema tests (needs Postgres)
cargo clippy --workspace --all-targets -- -D warnings
```

**Notes / gotchas**
- Bug found & fixed during development: `decode_token` was called with
  swapped `(secret, token)` arguments — every authenticated request 401'd.
  Caught by the integration tests; the unit round-trip test alone did not catch it.
- `ListUsersQuery`/`Pagination` validate page/per_page strictly (400) rather than clamping.
- `/api/me` `PATCH` requires `current_password` + `new_password` to change the password;
  changing the handle needs nothing.
- The Phase 0 CI `schema` job runs `cargo test -p prepass-api` against postgres, so the
  17 auth tests now run in CI too (they spin up their own DBs).

### Phase 3 — Statements & subtasks (authoring & browse) — ✅ Done

**Scope**: full statement/subtask CRUD with validation; browse UI.

**Done**
- **API (`apps/api/src/handlers/statements.rs`)** —
  `GET /api/statements` (public, published only, `?category=`, paginated),
  `GET /api/statements/{slug}` (public, example-only), `POST /api/statements`
  (any authenticated user → draft; category/status force-set server-side),
  `GET /api/author/statements`, `GET /api/author/statements/{slug}` (owner-only
  full view: hidden subtasks + evaluator sources + reference solutions),
  `PUT` (owner-only full update; slug immutable), `DELETE` (draft-only),
  `POST .../{slug}/publish` (draft → published).
- **Validation (`apps/api/src/validation.rs`)** — pure functions, unit-tested
  via integration tests: exactly one example subtask + ≥1 hidden; ≥1..100
  subtasks; `time_limit_ms >= time_target_ms`; `memory_limit_mb` ≤
  `HARNESS_MEMORY_MAX_MB` (default 2048, env-configurable); weights > 0;
  comparison-specific rules (numeric_tolerance requires tolerance > 0;
  custom_evaluator requires evaluator_source; no stray evaluator fields for
  built-in comparisons); stdin mode → text I/O only, files mode → files only
  (`file_diff`/`custom_evaluator`), `both` mode → mixed; file paths are
  relative, no `..`/abs/backslash, ≤16 files, ≤64 KiB/file, ≤256 KiB total;
  base64 content must decode; title/MD/slug bounds.
- **Slug** auto-generated from title (lowercase-digits-hyphens, deduped with
  `-2`, `-3`…); explicit slug must be unique (409 otherwise) and is immutable
  after creation.
- **Public DTOs are built explicitly** — `StatementDetail` carries only the
  example subtask (input + expected output + requirements); hidden subtasks,
  evaluator sources, reference solutions never reach the public API (asserted
  by tests, including response-body scans for hidden content).
- **`config.rs`** — `HARNESS_MEMORY_MAX_MB` (default 2048).
- **Frontend** — `/statements` (Curated / User-created tabs, badges, empty
  states, pagination), `/statements/[slug]` (statement + example subtask with
  expected output, requirements, author-only edit link, liability disclaimer
  for user-uploaded), `/statements/new` (authoring form),
  `/author/statements` (own list, publish/delete draft),
  `/author/statements/[slug]/edit` (full editor incl. hidden subtasks,
  publish/delete), `/login` (sign in/register), auth-aware nav.
- **SvelteKit 3.5 migration** — `$lib` was removed upstream; the app now uses
  `#lib` (package.json `imports` + tsconfig `paths`).
- 28 new integration tests (`tests/statements.rs`): create/validation rules,
  slug rules, pub/publish flow, browse filtering, owner/404 authz rules,
  hidden-subtask/reference-solution/evaluator-source leak scans.
- **Bug found & fixed**: `make dev` was broken since Phase 1 (cargo could not
  pick a default binary across api+migrate+seed). Added explicit
  `[[bin]] prepass-api` + `default-run`.

**Key files**: `apps/api/src/validation.rs`, `handlers/statements.rs`,
`models.rs` (statement/subtask DTOs + enums), `config.rs`,
`tests/statements.rs`, frontend `src/lib/{types,api,auth}.ts`,
`src/routes/statements/*`, `src/routes/author/statements/*`,
`src/routes/login/`, `src/lib/components/StatementForm.svelte`

**Verify by**:
```sh
cargo test --workspace            # 17 auth + 7 schema + 28 statements + 1 unit
source .env && cargo run -q -p prepass-api   # then: pnpm --dir apps/web dev
make check                        # cargo check/test + pnpm check
```

**Notes / gotchas**
- The UI authors **stdin/stdout** statements only; files mode works via the
  API (validated + stored) but has no form yet — deferred deliberately.
- `reference_solutions` is stored and returned to the author only; the UI
  collects at most one (the API accepts up to 5) — enough for the Phase 6
  auto-check; a multi-solution form can land with curation.
- The frontend has no markdown renderer yet — statement markdown renders as
  pre-wrapped text; a renderer can land with Phase 5/8.
- Category and status are force-set by the server on create (`user_uploaded`,
  `draft`) and are rejected if sent by the client — `curated` is set by
  curators in Phase 6.
- `DELETE` is draft-only; published statements cannot be deleted (close an
  error instead once Phase 6 exists).
- Judge wiring landed in Phase 4 (worker + sandbox + scoring); the upload
  endpoint still lands in Phase 5.

### Phase 4 — Judging engine — ✅ Done

**Scope**: Redis queue + worker, Docker sandbox, Python/C++/Java pipelines,
stdin/stdout + file-based I/O, per-subtask scoring (output/time/memory),
aggregate over hidden subtasks.

**Done**
- **Worker crate (`apps/worker`)** restructured into lib + thin binary:
  `config.rs` (env-based: DATABASE_URL/REDIS_URL/REDIS_QUEUE/images/
  compile+evaluator budgets), `queue.rs` (BRPOP loop, `--once <uuid>` mode),
  `runner.rs` (pipeline), `docker.rs` (sandbox), `compile.rs` (cpp/java),
  `scoring.rs` (pure), `db.rs`, `models.rs`.
- **Queue**: Redis list `prepass:judge` (payload `{"submission_id": "<uuid>"}`);
  `prepass-worker` BRPOPs and processes submissions sequentially. A `--once`
  mode processes a single submission (ops/testing). Phase 5 will push the
  enqueue from the API.
- **Sandbox** (per-run Docker container): `--network none`, `--read-only`
  rootfs, `--cap-drop ALL`, `--security-opt no-new-privileges`, non-root
  `1000:1000`, `--cpus 1`, `--pids-limit 256`, `--memory` + `--memory-swap`
  equal (swap off), pinned images (`python:3.12-alpine`, `gcc:14`,
  `eclipse-temurin:21-jdk-alpine`). Per-run staging dir host-mounted at
  `/work` (uid 1000 can write it; nothing outside it is reachable).
  No explicit seccomp flag (OrbStack rejects `seccomp=default`; the daemon
  applies the default profile). **Memory** measured from
  `/sys/fs/cgroup/memory.peak` (docker stats reports 0B on OrbStack);
  **timeout** enforced via `docker kill` + `docker wait`.
- **Pipelines**: Python (no compile); C++ (`g++ -O2 -std=c++20`); Java
  (`javac -d compiled <ClassName>.java` — file name must match the public
  class, so sources are staged as `<PublicClass>.java`; launch via
  `java -cp /work/compiled <ClassName>`, class name parsed from the source).
  Compile happens once per submission (shared across subtasks) and is NOT
  scored; failure → every hidden subtask result is `compile_error`, run
  finalizes with aggregate 0.
- **Scoring** (`scoring.rs`, pure + unit-tested): `exact` (whitespace-
  normalized), `unordered_lines` (sort lines), `numeric_tolerance`
  (tokenwise |diff| ≤ tolerance), `file_diff` (path-set + content compare
  with LF normalization), `custom_evaluator` (Python script run in a fresh
  sandbox with the same limits, JSON `{score: 0..1, reason}` on stdout;
  correct iff score ≥ 1.0 else wrong_answer; evaluator failure →
  runtime_error). Time curve: ≤ target → 1.0; target..limit → linear decay
  1.0 → 0.25; beyond limit → killed → 0.0. Memory is a hard gate
  (peak > limit or OOMKilled → `memory_limit_exceeded`, score 0).
  Aggregate = weighted mean of per-subtask scores (0..100) over **hidden**
  subtasks only; example excluded; cached in `scores(user_id, statement_id)`.
- **Staged layout**: `/work/solution.<ext>` (Java: `<Class>.java`),
  `/work/compiled/`, `/work/sub/<pos>/{input.txt|input/, output/, stdout.txt,
  stderr.txt, .peakmem}`, `/work/eval/<pos>/` (evaluator staging). Staging
  dir deleted after the run.
- **Results persisted**: `judge_runs` (status/aggregate/duration),
  `subtask_results` (verdict, time_ms, memory_kb, output_score, time_factor,
  memory_ok, score 0..100, diff_summary), `scores` cache, `submissions.status`.
- **DB enums** bound as typed values (enum columns). Verdicts stored via a
  local `SubtaskVerdict` enum.
- 13 unit tests (scoring/math/compile-arg helpers) + 12 integration tests
  (real Docker + throwaway Postgres; gated behind
  `PREPASS_RUN_DOCKER_TESTS=1`): Python trivial program → 100%, wrong answer
  → 0, time/memory limits → 0, numeric tolerance, unordered lines, file
  mode, custom evaluator (full + partial), example excluded + weights
  (75%), C++ trivial → 100%, Java trivial → 100%.
- CI: new `judging` job (postgres service + docker + `cargo test -p
  prepass-worker`). `make test-judging` added.

**Key files**: `apps/worker/src/{lib,config,queue,runner,docker,compile,scoring,db,models}.rs`, `apps/worker/tests/{sandbox.rs,common/mod.rs}`

**Verify by**:
```sh
make test-judging    # needs Docker + Postgres (images pinned)
cargo test --workspace
prepass-worker --once <submission_id>
```

**Notes / gotchas**
- **Timing (superseded in Phase 11)**: the original host-side measurement
  included ~50–300 ms of container boot overhead. Phase 11 measures the
  in-container PROGRAM time instead — the run wrapper timestamps around the
  program exec (`.etime`, via `/proc/uptime`) and both the TLE classification
  and the score curve use it, so container-boot overhead no longer eats the
  budget. The worker's hard kill deadline is now
  `time_limit_ms + JUDGE_KILL_GRACE_MS` (default 1000) — a backstop, not the
  classification basis (a program slightly past its limit can exit on its own
  and is classified by measurement, with a 500 ms tolerance for runtime
  startup + jitter). Authors should still set `time_target_ms` with headroom:
  the measurement includes language-runtime startup, and runs are slightly
  slower under gVisor/runsc — see docs/DEPLOY.md §6.1.
- **`io_mode = both` is authoring-accepted but rejected by the judge**
  (fails that subtask with verdict `runtime_error`, scored 0; other subtasks
  still judge normally). The semantics (mixed text+file I/O in one run) are
  undefined — define before accepting in the UI. Phase 5 should surface this
  loudly.
- **Compiles** use harness memory (not the tight subtask limit) — the memory
  gate applies to the submitted program's runtime.
- **Java** staging treats the public class name as the file name — a
  non-public-class source falls back to `solution.java` and fails javac /
  class-name resolution with a readable error.
- The API now enqueues submission jobs (`POST /api/statements/{slug}/submissions`);
  the worker consumption loop is unchanged.
- Docker backend quirks: OrbStack rejects `--security-opt seccomp=default`
  (dropped, daemon default remains); `docker cp` does not serve tmpfs mounts
  on macOS (host bind mount used instead); `docker stats` reports 0B (peak
  memory read from cgroup directly instead).
- Images are pinned by tag (matches docs/PLAN.md examples), not by digest:
  tags float across upstream rebuilds. Digest pinning is a Phase 8 hardening
  item — note that digest pinning must be per-architecture on multi-arch
  manifests.

### Phase 6 — Curation workflow — ✅ Done

**Scope**: user-uploaded statements → auto-check (reference solution vs ALL subtasks) → curator review (approve/reject) → Curated badge.

**Done**
- **Worker** — `runner.rs` refactored to share submission judging with the new auto-check: `prepare_and_compile` (stage + compile, no DB), `execute_subtask` (stage + sandbox + classify, no DB), `record_compile_failures` unchanged. New `check.rs`: loads the request + statement + **all** subtasks (example included), runs every reference solution through the same sandbox pipeline, persists the outcome. Pass/fail semantics: a solution passes only when every subtask returns the `correct` verdict (output matched, nothing killed, memory within limit) — time-target overshoot is NOT a failure (it is a score curve, not a statement-fairness check). Failure detail lists per-solution, per-subtask verdicts + diff summaries (capped at 2000 chars).
- **Queue** — job payload now accepts `{"submission_id": ...}` (existing) or `{"curation_request_id": ...}` (new); worker dispatches on which is set.
- **API** (`handlers/curation.rs`) — `POST /api/author/statements/{slug}/curation-requests` (owner; requires published + user_uploaded + ≥1 reference solution matching the statement language; rejects a second pending request with 409; rolls back request + statement curation_status with 503 when the queue is unavailable); `GET .../curation-requests` (owner); `GET /api/curation/requests` (curator/admin; `?decision=pending|approved|rejected|all`, default pending, paginated); `GET /api/curation/requests/{id}` (curator/admin/owner; 404 for strangers — existence never leaked); `POST .../approve` and `POST .../reject` (curator/admin; pending-only; approve blocked until `reference_solution_passed == true`; reject requires a non-empty note; both flip statement + request atomically in a transaction).
- **Statement flip on approve**: `category = 'curated'` + `curation_status = 'approved'` (guarded `WHERE status='published' AND category='user_uploaded' AND curation_status='pending'`); the author stays the original uploader.
- **Auto-check failure**: `curation_requests` → `decision='rejected'`, `reference_solution_passed=false`, `note=<detail>`, `decided_at=now()`; statement → `curation_status='rejected'` (only while pending). Author can see the detail + fix + resubmit.
- **Frontend** — `/author/statements/[slug]/edit` gains a Curation panel (status/chip + submit/resubmit button + failure note); author list shows a curation chip per statement; `/curation` review inbox (pending/approved/rejected/all filter, pagination, curator/admin only — nav link only shown to those roles); `/curation/[id]` review page (statement text, auto-check status, example + hidden subtasks incl. scorer, reference solutions behind explicit prompt, approve/reject form with note, decided state read-only).
- **Badges / disclaimers** — browse cards and statement header already carried "Not curator-verified" + the no-liability notice (pre-existing Phase 3/5 behavior); the results page shows the same badge + notice for user-uploaded statements; a rejected/approved statement updates everywhere it appears once `category` flips.
- **Tests** — 19 API integration tests (`tests/curation.rs`): auth/owner rules, draft/no-solutions/language-mismatch rejections, one-pending-per-statement, rollback-on-503, happy-path enqueue (dedicated `prepass:judge:test` queue — never the real dev queue), author list visibility, curator list filter/forbidden, approve (flips category + note + author kept), reject (requires note; category stays user_uploaded), pending-only approve/reject. 4 new worker unit tests (`check.rs` formatting/capping).

**Key files**: `apps/worker/src/check.rs`, `apps/worker/src/{runner,queue,db,models}.rs`, `apps/api/src/handlers/curation.rs`, `apps/api/src/handlers/statements.rs` (`author_view_by_id`), `apps/api/src/lib.rs` (routes), `apps/api/src/queue.rs` (`enqueue_curation_check`), `apps/web/src/lib/components/CurationPanel.svelte`, `apps/web/src/routes/curation/{+page,[id]/+page}.svelte`, `apps/api/tests/curation.rs`

**Verify by**:
```sh
make test                       # 19 curation + 17 auth + 7 schema + 28 statements + 11 submissions
make test-judging               # worker refactor verified against real Docker (12/12)
# end-to-end: register author+curator → create statement → publish → submit →
# worker auto-check passes → curator approves → statement shows Curated ✓
# → bad statement (wrong solution) → rejected with per-subtask detail
```

**Notes / gotchas**
- `author_view_by_id` in `handlers/statements.rs` is reused by the curator review endpoint so the AuthorStatement DTO shape stays single-sourced.
- The submit endpoint enqueues a JobPayload `{"curation_request_id": ...}` — an older worker that only understands `submission_id` (pre-Phase-6) would discard it; do not mix worker revisions across a deploy.
- My curation happy-path test enqueues to a **dedicated** `prepass:judge:test` queue (cleared before/after) — if a test enqueues to the shared `prepass:judge` the dev worker eats it. (The Phase 5 submissions tests still use the shared queue — a pre-existing wart.)
- The worker log will show `curation request not found` for jobs enqueued by tests against throwaway DBs; production/dev never sees this (workers process only their own enqueued jobs).
- `author_view_by_id` returns the same AuthorStatement (hidden subtasks + evaluator sources + reference solutions) as the owner — curators need it to review; it is never served to plain users (404).
- E2E smoke-verified locally (API + worker + Docker + Postgres + Redis): good statement → auto-check pass → approve → curated; broken statement → auto-check fail → rejected with detail; author kept as uploader.

### Phase 5 — Submissions & results — ✅ Done

**Scope**: user upload flow, status tracking, results page, rate limiting
(15/user/hr default), reference solution behind explicit spoiler prompt.

**Done**
- **API** (`apps/api/src/handlers/submissions.rs`, `storage.rs`, `queue.rs`):
  - `POST /api/statements/{slug}/submissions` — multipart upload (field
    `file`). Validates: published statement (404 otherwise), extension vs
    statement language (400), size ≤ `MAX_UPLOAD_BYTES` (413, default 256 KiB),
    non-empty file. Then: rate limit → insert submission → write source file
    → LPUSH to `prepass:judge` (FIFO against the worker's BRPOP).
  - **Rate limit** checked before any expensive work — reads the
    `submission_per_user_hour` row from `rate_limit_configs` (default 15),
    counts the caller's submissions in the last hour. Exceeded → 429
    (`code: rate_limited`). Submissions older than the window are ignored.
  - **Enqueue failure** → submission marked `failed` with
    `failure_reason` ("judging queue unavailable") and the API returns 503 —
    never a silently-stuck `queued`.
  - `GET /api/submissions` — own history, newest first, paginated
    (`?statement_slug=`, `?page=`, `?per_page=`), aggregate from the latest
    judge run.
  - `GET /api/submissions/{id}` — owner-only (404 otherwise): status,
    failure reason, duration, aggregate %, example preview, per-subtask
    results (verdict/time/memory/score/diff_summary).
  - `GET /api/statements/{slug}/reference-solution` — published-only,
    public, explicit-prompt only (the frontend never renders it by default).
- **Local storage** (`storage.rs`) — source files written under
  `STORAGE_DIR` at `submissions/<id>/source.<ext>`; key validated as strictly
  relative (no traversal, no absolute paths) before any filesystem op;
  atomic write-then-rename. The worker reads the same `STORAGE_DIR`.
- **Status tracking** — `queued → compiling → running → scored` (or
  `failed`). Migration `0004` adds `submissions.failure_reason`.
- **Error types** — `TooManyRequests` (429), `PayloadTooLarge` (413),
  `ServiceUnavailable` (503) added to `ApiError`.
- **Frontend** — `/statements/{slug}/submit` (file picker, language-matched
  extension check, 256 KiB client-side cap, rate-limit-aware error display),
  `/submissions/{id}` (results page: aggregate %, per-subtask table with
  verdict badges, example preview, reference-solution spoiler prompt,
  auto-refresh every 2s while queued/compiling/running), `/submissions`
  (history with pagination + per-statement filter link), Submit-code button +
  reference-solution card + "your submissions" link on the statement page,
  Submissions nav link, results page auto-stops polling in a terminal state.
- **CI** — `schema` job now provisions a Redis service and runs the
  API tests that enqueue real jobs.

**Key files**: `apps/api/src/handlers/submissions.rs`, `storage.rs`,
`queue.rs`, `migrations/0004_submissions_failure_reason.sql`,
`tests/submissions.rs` (11 tests), frontend
`src/routes/submissions/[id]/+page.svelte`, `src/routes/statements/[slug]/submit/+page.svelte`,
`src/routes/submissions/+page.svelte`, `src/lib/api.ts` (`apiForm`)

**Verify by**:
```sh
cargo test -p prepass-api     # 64 tests incl. 11 submission tests
pnpm --dir apps/web check     # svelte-check clean
pnpm --dir apps/web build
# end-to-end: make dev → submit a .py from a published statement →
# results page flips to scored with per-subtask data
```

**Notes / gotchas**
- **Postgres was down when the first test run happened** — it reported
  green with every test silently skipping (TestDb returns None). The real
  failures were caught by (a) the running API + migrations + Docker and
  (b) the second test run. If a green test run looks suspiciously fast,
  verify with `--nocapture` that tests aren't skipping.
- **`resolve_key` bug**: a relative `STORAGE_DIR` (`./var/sources`) always
  failed the in-root check because the relative resolved path was compared
  against a canonicalized absolute root — every upload 500'd. The test
  harness used absolute temp paths (passing), so the happy path looked
  clean while the dev path broke. Tests now cover both.
- **`rate_limit_configs.value` is `int4`** — binding it as `i64` failed
  with "mismatched types"; the handler now reads it as `i32`. Caught by the
  500s in the real dev flow, not by tests (first runs skipped).
- The `both` io_mode is still rejected by the judge at runtime (Phase 4
  note) — Phase 5 surfaces it on the results page as a per-subtask verdict
  with the "not supported" diff_summary.
- Upload size cap (256 KiB) is enforced by the multipart extractor's 2MB
  default body limit and then by the handler — the handler is the one that
  produces the clear 413 message.

### Phase 7 — Admin & rate limits — ✅ Done

**Scope**: admin UI/API for manage curators (role changes), view jobs/submissions
(status, throughput), and edit `RateLimitConfig` with an audit trail (`updated_by`).

**Done**
- **API** (`apps/api/src/handlers/admin.rs`):
  - `GET /api/admin/stats` — admin + moderator (read-only). Users total, submissions
    by status (queued/compiling/running/scored/failed) + throughput (last hour /
    24h / 7d), judge-run totals + avg duration, and the current queue depth
    (Redis `LLEN`; `null` when unreachable/unconfigured — never a crash).
  - `GET /api/admin/rate-limit` — admin + moderator. Returns `{key, value, updated_by, updated_at}`.
  - `PUT /api/admin/rate-limit` — admin only. Validates 1..=1000 (rejects 0/negative/typo-scale
    values), upserts into `rate_limit_configs`, sets `updated_by = caller` (audit trail; the
    migration already had the column, and the `updated_at` trigger bumps the timestamp).
  - `PATCH /api/admin/users/{id}/role` — admin only. 400 on own-role change, 404 on unknown
    user, 400 on unknown role. Change takes effect on the target's next request (roles are
    re-read from the DB per request).
- **Shared users list** — `users.rs::query_users` extracted; `GET /api/users` now allows
  admin + moderator (read-only oversight). Plain users still get 403.
- **Frontend** — `/admin` page (`apps/web/src/routes/admin/+page.svelte`): overview cards
  (users / submissions / throughput / queue depth / judge runs), rate-limit editor
  (admin: input + Save, moderator: read-only), users table with per-row role dropdown
  (admin only; own row disabled), role filter tabs, pagination, global notice/error boxes.
  Nav gains an "Admin" link for moderator/admin.
- Tests — 13 integration tests (`tests/admin.rs`): role-change authz/effect/guards,
  moderator read-vs-write rules, stats authz + live-count reflection, rate-limit
  default/update/audit/validation, and an end-to-end check that the configured limit is
  honored by the submission path (PUT 1 → first submit 503 (queue down) → second submit 429).

**Key files**: `handlers/admin.rs`, `handlers/users.rs` (shared `query_users`), `queue.rs`
(`queue_depth`), `models.rs` (admin DTOs), `lib.rs` (routes), `tests/admin.rs`,
frontend `routes/admin/+page.svelte`, `lib/types.ts` (admin types), `lib/api.ts` (unchanged)

**Verify by**:
```sh
make check                                            # 13 admin + 17 auth + 19 curation + ... all green
cargo test -p prepass-api --test admin                # admin suite alone
# end-to-end: sign in as admin (make seed) → /admin shows stats + rate limit,
# change the limit, change a user's role in the table, observe the 429 on the next submit
```

**Notes / gotchas**
- **Moderator tools are read-only oversight** (stats + rate-limit view + users list);
  PLAN.md §7 specifies no moderator-specific write actions, so none were invented.
  Writes stay admin-only.
- The "cannot demote the last admin" guard is intentionally absent: it cannot be reached
  through `PATCH /api/admin/users/{id}/role` (the caller is always an admin and self-
  demotion is rejected above it). A future multi-admin deploy should do the count check
  inside the same transaction as the update, not check-then-act.
- `queue_depth` is best-effort: in tests (no Redis) the field is `null`; on an
  unreachable queue the page shows "—". Never fakes a number.
- Role changes reuse the existing per-request role re-read (`AuthUser::from_headers`) so a
  promoted/demoted user's access flips on their very next request — asserted by tests.

### Phase 8 — Hardening & deploy — ✅ Done

**Scope**: production-ready self-hosted deployment — Dockerfiles, compose profile, env-based config, health checks, sandbox image pinning, graceful degradation, security review pass, fresh-VM deploy doc.

**Done**
- **Frontend serving redesigned to match PLAN.md §4** — the API serves the built SvelteKit SPA at `/` (`apps/web` switched from adapter-node to **adapter-static** with an SPA fallback; no gateway, one public origin). The vite dev proxy is unchanged (dev still runs the SvelteKit dev server). Unknown `/api/*` paths answer JSON 404 (never the SPA shell); SPA fallback applies only to non-API paths; real `/_app/*` assets serve correctly.
- **API security** — security-headers middleware on every response (API + SPA + assets): CSP (`default-src 'self'`, see note on the inline SPA boot script), `nosniff`, `DENY` frame, referrer policy, permissions-policy, COOP. CSP: `script-src 'self' 'unsafe-inline'` (the SPA's inline boot script requires it — documented in docs/DEPLOY.md).
- **Login throttle** — per-email sliding window in the API (`auth/throttle.rs`; 10 attempts / 15 min), applied to `/api/auth/login` before any expensive work; attempts recorded regardless of outcome so a success cannot reset an attacker's window. `X-Forwarded-For` is never trusted (per-email, not per-IP).
- **Production-mode guard** — `ENVIRONMENT=production` (set by the compose profile) fails fast at startup on weak/default JWT secrets and warns loudly on relative STORAGE_DIR/missing STATIC_DIR (`config.rs`).
- **Health/readiness** — `GET /health` (liveness) retained; `GET /health/ready` (DB check; Redis reported, not gated — a Redis blip must not take the API out). Compose healthchecks: api (`/health/ready`), worker (heartbeat file), postgres/redis (as before).
- **Worker hardening** — digest-pinned sandbox images (defaults + Makefile + compose env); staging layout split into worker-side path (`STAGING_DIR`, e.g. `/data/staging`) vs host-side path (`STAGING_HOST_DIR` or `STAGING_VOLUME` resolved via `docker volume inspect`) — the bind-mount argument no longer depends on host paths; stale in-flight reaper (`compiling/running` → `failed` with reason at worker startup; `queued` left alone); heartbeat file (~1s) driving the compose healthcheck; docker-CLI probe at startup (fail fast); `ulimit -f` output caps in the run/compile/evaluator wrappers; per-file/total output caps (8 MiB / 32 MiB) with bounded reads (never load an unbounded file); `docker wait` stdio silenced (no more stray `0` lines).
- **Production Dockerfiles** (`docker/`) — multi-stage builds: API image = frontend build + Rust binaries + SPA build + migrations (`migrate`/`seed` bins included, `MIGRATIONS_DIR=/app/migrations` so the path is not baked from the build tree); worker image = Rust binary + static docker CLI (x86_64; arm64 noted); both debian:bookworm-slim, non-root for the API (uid 1000), root for the worker (only because of the docker socket — untrusted code never runs in it).
- **Production compose** (`deploy/`) — `name: prepass-prod`, explicit named volumes (`prepass-prod-pgdata`, `prepass-prod-redisdata`, `prepass-sources`, `prepass-staging`), no host-bound mounts except `/var/run/docker.sock` (documented as irreducible), loopback-only publish, restart policies, `migrate` as a one-shot service (api/worker `depends_on: service_completed_successfully`). Distinct project from the dev stack (which stays `prepass`).
- **Smoke gate** — `scripts/smoke.sh` + `make smoke`: register → create/publish statement → upload trivial python solution → judge → results = 100% all-correct. Run locally (verified 3× including rebuilt images) and wired into CI as the `smoke` job (main branch + manual dispatch, teardown `down -v`). Also runs `./scripts/smoke.sh` locally.
- **Docs** — `docs/DEPLOY.md` (deploy guide: first deploy, admin seeding, health checks, digest-bump procedure, upgrade/rollback, ops cheat sheet); `deploy/.env.example` (full annotated config); README deployment section; `.env.example` rewritten for the full var surface.

**Tests** — 122 cargo assertions/tests green + frontend `svelte-check` + `pnpm build`. New: health/readiness + security headers (SPA + assets + APIs + 404 fallback), throttle (2 integration), reaper (1), staging layout (3), and existing suites unchanged.

**Key files**: `docker/{api,worker}.Dockerfile`, `docker/healthcheck-worker.sh`, `deploy/docker-compose.yml`, `deploy/.env.example`, `docs/DEPLOY.md`, `apps/api/src/{lib.rs,config.rs,state.rs,handlers/health.rs,auth/throttle.rs}`, `apps/worker/src/{staging.rs,queue.rs,config.rs}`, `apps/api/tests/{health,throttle}.rs`, `apps/worker/tests/reaper.rs`, `scripts/smoke.sh`

**Verify by**:
```sh
make check                                   # fmt + clippy + tests + frontend
make deploy-up && make smoke                 # production stack + end-to-end gate
docker compose -f deploy/docker-compose.yml ps   # all services healthy
```

**Notes / gotchas**
- `deploy/.env` (local, gitignored) is REQUIRED by the compose file — `make deploy-up` without it fails with a clear interpolation error. CI renders a throwaway `deploy/.env` (junk values, never real secrets).
- The dev stack (`docker-compose.yml`, project `prepass`) and the production stack (`deploy/`, project `prepass-prod`) share no containers/volumes — don't point both at the same Postgres.
- Digest pins: the worker defaults, `Makefile`, `deploy/docker-compose.yml` env defaults and `.env.example`/`deploy/.env.example` all carry the same pins — `docs/DEPLOY.md §5` documents the bump procedure (`docker buildx imagetools inspect <tag>`).
- `docker wait`/`docker kill` stdout was leaked into the worker's stdout — silenced (`Stdio::null()`).
- SPA boot requires `script-src 'unsafe-inline'` — documented in docs/DEPLOY.md; a nonce-based CSP would require serving the HTML through the API with an injected nonce (not worth it for a same-origin self-hosted app).
- Known caps: stdout/output files are bounded at read-back (8 MiB per-file / 32 MiB total) and by `ulimit -f` inside the sandbox; a program that fills the staging dir during the run between the cap and deletion is the one remaining disk-fill vector (documented; mitigated by tmpfs /tmp 24m + ulimit).


### Phase 9 — Sandbox hardening, gVisor support & containment — ✅ Done

**Scope**: production-grade isolation for untrusted code, proven by attack tests — runtime switching (runc/gVisor) with fail-fast probe, explicit seccomp profile with graceful daemon fallback, staging disk watchdog, file-size/core ulimits, containment suite, `docs/SECURITY.md`, `make audit` gate, Dependabot.

**Done**
- **`SANDBOX_RUNTIME=runc|runsc`** (default `runc`) — validated at config load
  (an invalid value fails loudly, never normalized); every sandbox container is
  spawned with an explicit `--runtime=<configured>`; the worker probes the
  daemon at startup (`docker info` runtimes map) **before** any DB/queue work
  (both queue and `--once` modes) and exits 1 with full install guidance
  (apt repo + release tarball + `runsc install` commands) when the runtime is
  missing. **Never a silent fallback** — the isolation tier must be explicit.
  Fail-fast verified locally (runsc absent → exit 1 + guidance).
- **gVisor peak-memory/OOM scoring** — the run/evaluator wrappers now probe a
  cgroup chain (`memory.peak` → v1 `memory.max_usage_in_bytes` →
  `memory.current`/`memory.usage_in_bytes` lower bounds) instead of hardcoding
  `memory.peak`; `classify_run` adds an exit-137 fallback (SIGKILL without our
  timeout kill ⇒ `memory_limit_exceeded`) for runtimes whose cgroup layout
  lacks peak files. `memory_kb` may be NULL under such runtimes (verdict still
  correct). Documented in docs/SECURITY.md §5 + code comments.
- **Explicit seccomp profile** — `docker/seccomp-sandbox.json`, derived from
  Docker's default profile (moby/profiles) with dangerous allow rules removed
  (ptrace/process_vm_*, mount family, init_module family, bpf,
  perf_event_open, setns/unshare, reboot/acct/syslog/quotactl/kcmp,
  iopl/ioperm/modify_ldt, clock/time setting, NUMA, s390 MMIO). Embedded via
  `include_str!` (worker Dockerfile COPYs it), staged per-run into the staging
  dir (dotfile) and passed as `--security-opt seccomp=<host path>`. Unit test
  guards the dangerous-name denylist + runtime essentials. Graceful daemon
  fallback: on a seccomp-related daemon error the worker warns, remembers the
  limitation, and retries without the flag (fake-daemon unit test) —
  intentional per spec, unlike the runtime probe. Empirically verified on
  OrbStack: the profile **is** applied (mount/ptrace → EPERM; python/fork/
  threads fine); the `seccomp=default` quirk is confirmed.
- **Staging disk watchdog** — default 256 MB per run (`SANDBOX_DISK_MAX_MB`,
  0 disables), implemented inside `run_sandbox` so it covers **compile + run +
  evaluator**; polls the worker-side staging view every 200 ms (symlink-safe
  walk), kills the container on exceed, and the run is **failed** (never
  scored) with a detail naming cap + observed bytes; `queue.rs::mark_failed`
  now stores the reason in `failure_reason`. Best-effort overshoot (≤ one poll
  interval of writes) documented. Closes the disk-fill "known cap" from the
  Phase 8 notes.
- **`--ulimit fsize=8388608` + `--ulimit core=0`** on every sandbox container,
  in addition to the in-wrapper `ulimit -f 16384`. Units verified empirically
  and documented: shell `ulimit -f` counts **512-byte blocks** (16384 → 8 MiB),
  docker `--ulimit` values are **raw bytes**; both enforce the same 8 MiB cap
  (matches `MAX_OUTPUT_FILE_BYTES`).
- **Containment suite** (`apps/worker/tests/containment.rs`, gated like the
  other Docker tests) — 7 tests: fork bomb → pids cap (runc, strict: verdict
  `correct` + "contained"); fork bomb → crash isolation + worker resilience
  (runsc: the sandbox terminates — a gVisor sentry-level crash per
  gvisor#2490, not a clean pids-cap `EAGAIN` — the pipeline finalizes, no
  lingering container/staging artifacts, and an immediate follow-up run
  scores 100); memory hog → `memory_limit_exceeded`; disk filler (16 MB test
  cap) → watchdog kill + failed run; network probe (TCP + DNS) → blocked;
  escape probes (write outside /work, traversal, symlink→/etc, mount, ptrace,
  /etc/shadow read, host-pid visibility) → all denied; infinite loop → TLE.
  All green under runc locally; the runsc suite is CI-verified. Runtime
  selected via `SANDBOX_RUNTIME`; each fork-bomb test skips with a message
  under the other runtime.
- **CI** — new `judging-runsc` job: pinned gVisor release tarball
  (`20261207.0`, sha512-verified) → `/usr/local/bin`, `runsc install`,
  `systemctl restart docker`, hard `docker info` verification, then
  `SANDBOX_RUNTIME=runsc make test-judging`. New `audit` job runs `make
  audit`. The runc `judging` job is unchanged.
- **`docs/SECURITY.md`** — threat model, defense-in-depth table, runc-vs-runsc
  isolation tiers, seccomp derivation + fallback, memory/OOM measurement under
  both runtimes, disk watchdog, residual risks, disclosure policy, operator
  checklist. Cross-linked from README (new Security section).
- **`make audit`** — `cargo audit` (RustSec) + `pnpm audit`; fails on
  vulnerabilities. **cargo-audit chosen over cargo-deny** (justified in the
  Makefile): this gate is about known vulnerabilities only; license/source
  policy is a separate concern. Tool resolution: PATH `cargo-audit` or
  workspace-local `.cargo-home/bin` fallback (gitignored). Wired into CI.
- **Dependabot** — `.github/dependabot.yml`: cargo (workspace root), npm
  (pnpm workspace root), github-actions; weekly.
- **Lockfile hygiene for the gate** — serde_json 1.0.154 → 1.0.157 (fixes the
  three Dec-2026 advisories), serde/serde_core/serde_derive 1.0.229 → 1.0.230
  (clears the yanked warning). Exactly 4 version bumps, nothing else.

**Key files**: `apps/worker/src/{runtime,seccomp,docker,runner,compile,config,main,queue,lib}.rs`,
`apps/worker/tests/{containment.rs,hardening.rs,common/mod.rs,sandbox.rs}`,
`docker/seccomp-sandbox.json`, `docker/worker.Dockerfile`, `Makefile`,
`.github/workflows/ci.yml`, `.github/dependabot.yml`, `docs/SECURITY.md`,
`README.md`, `.env.example`, `deploy/{docker-compose.yml,.env.example}`

**Verify by**:
```sh
make lint && make test && make test-judging   # runc path (containment suite included)
SANDBOX_RUNTIME=runsc make test-judging        # gVisor path (CI: judging-runsc job)
make audit                                      # cargo audit + pnpm audit
SANDBOX_RUNTIME=runsc cargo run -p prepass-worker   # fail-fast probe on a runsc-less host
```

**Notes / gotchas**
- **runsc verification is CI-authoritative.** This dev machine is macOS/OrbStack:
  gVisor is Linux-only (no darwin build) and OrbStack's daemon runs inside its
  managed VM (`orb` machines are separate VMs — their runsc cannot register
  with it), so local runsc is impossible without reconfiguring Docker (not
  done, per phase rules). The fail-fast probe is fully verified locally; the
  `judging-runsc` CI job is the authoritative runsc verification —
  **CI-verified green (run 48192429116, all 8 jobs)**. First-run findings
  (runs 48189283499 + 48191084063, fixed in `48072ca` + `a4998ef`):
  (a) gVisor install/registration works on GitHub runners; (b) the pids cap
  is NOT enforced end-to-end under runsc — a fork bomb terminates the sandbox
  via a sentry-level crash (exit 2, ~1.6 s; gvisor#2490, open upstream), so
  the fork-bomb probe is split into a strict runc test and a runsc
  crash-isolation + worker-resilience test (SECURITY.md §3/§9 document the
  evidence); (c) the escape/ptrace probes confirm runsc applies the seccomp
  profile. Under runsc, `memory_kb` reports NULL (no cgroup peak files) while
  the OOM gate still enforces correctly via the exit-137 fallback (memory-hog
  probe green under runsc).
- **Two documented audit ignores** (visible in the Makefile `audit` target +
  SECURITY.md §8): `RUSTSEC-2026-0459` (libsqlite3-sys, via sqlx-sqlite) and
  `RUSTSEC-2023-0071` (rsa, via sqlx-mysql) sit in sqlx's **optional
  mysql/sqlite backends, which this workspace never enables** (postgres only) —
  the vulnerable code is in no build artifact, and both are unfixable within
  sqlx 0.8.x. **Follow-up suggestion:** a sqlx 0.9.x upgrade clears both
  (sqlx-sqlite 0.9.1 accepts libsqlite3-sys <0.41; sqlx-mysql 0.9.1 uses
  rsa ^0.10) — do it with a full test run, then remove the ignores. The
  chrono "unmaintained" advisory is a non-fatal warning (no fixed upgrade).
- **Deferred to Phase 34** (review finding, do not touch in this phase): the
  output read-back (`collect_files`/`read_capped`) follows symlinks — a
  sandbox program can create a symlink in `/work` with an absolute target;
  when the worker reads it back **on the host**, the target resolves against
  the host filesystem (pre-existing since Phase 4/8). Phase 34's security
  review owns the fix.
- **CARGO_HOME quirk (agent environments)**: in locked-down sessions where
  `~/.cargo` is read-only, cargo commands cannot fetch new crate versions —
  run them with `CARGO_HOME=$PWD/.cargo-home` (gitignored; seeded from
  `~/.cargo/registry`). `make audit` has a built-in fallback to
  `.cargo-home/bin/cargo-audit`; git hooks inherit `CARGO_HOME` from the
  committing/pushing shell.
- **Seccomp fallback is dormant on standard daemons** — OrbStack and stock
  dockerd/containerd accept profile paths, so the explicit profile applies
  (empirically confirmed). The fallback fires only on daemons that reject
  profiles, and the worker log says so plainly.
- **Exit-137 OOM heuristic**: a program that deliberately kills itself with
  SIGKILL is scored `memory_limit_exceeded` (conventional judge
  interpretation; documented in SECURITY.md §7).
- **Worker image**: `docker/worker.Dockerfile` now COPYs
  `docker/seccomp-sandbox.json` (required by `include_str!` at build time);
  the image build is exercised by the CI `smoke` job on main (not built
  locally in this session).
- Reviewer-added `apps/worker/tests/hardening.rs` (9 tests, run in every
  `make test`/`make test-judging` — no Docker/Postgres needed): runtime-probe
  fail-fast + guidance, malformed/unreachable-daemon error paths, and the disk
  watchdog semantics (strict-greater cap, kill reporting, cap 0 disables,
  symlink-safe walk, hardening flags on every `docker run`).
- Containment-suite results under runc: 6/6 green (verified twice, including
  a `--nocapture` run to rule out silent skips); full worker suite 59/59
  (31 unit + 12 sandbox + 6 containment + 9 hardening + 1 reaper),
  API suite 106/106, `make audit` green (0 vulnerabilities + the documented
  exceptions above).

### Phase 10 — Sessions, throttles & admin security tooling — ✅ Done

**Scope**: robust session lifecycle and abuse controls for a public-ready app — session invalidation (`auth_version`), 24h token TTL, registration throttle, generalized per-user rate limiter, `audit_events` trail + admin "Recent activity" view, admin password reset with one-time temp password, CSP hash-based `script-src`.

**Done**
- **Session invalidation** — migration `0005` adds `users.auth_version` (INT NOT NULL DEFAULT 0, CHECK ≥ 0) + `users.password_changed_at`. JWTs carry an `av` claim; `issue()` takes the auth version; `AuthUser::from_headers` rejects `av != users.auth_version` with a new `ApiError::SessionExpired` → 401 + code `session_expired` (distinguishable from `unauthorized`). **Semantics, precisely**: a *missing* `av` claim is treated as version 0 (the column default), so tokens issued before this deploy keep working until their TTL expires **or** the user's version bumps — no forced re-login at deploy. After the first bump (self password change or admin reset), every older token — including pre-deploy ones — is rejected with `session_expired`. Bump + `password_changed_at` happen on `PATCH /api/me` (with password) and `POST /api/admin/users/{id}/reset-password`.
- **`JWT_ACCESS_TTL_SECS` default 900 → 86400** (config.rs; `.env.example`, `deploy/.env.example`, `deploy/docker-compose.yml` default, DEPLOY.md). Sessions stay revocable regardless of TTL via `auth_version`.
- **Frontend session-expired UX** — `lib/api.ts`: any 401 on a request that carried a token → clear token + full-page redirect to `/login?next=<path+search>&reason=expired` (logged-out requests never redirect — no loop). Login page shows a "session expired" notice on `reason=expired` and redirects to `next` after login/register; `next` is validated to in-app relative paths only (rejects absolute/protocol-relative/backslash — no open redirect). `isSessionRedirectStarted()` prevents page-level `catch { goto('/login') }` races (admin + both curation pages).
- **Registration throttle** — generalized `throttle.rs` into a reusable `SlidingWindow` (LoginThrottle API/semantics unchanged). Per-email register window checked **after** input validation (invalid payloads consume no budget — fumbling users aren't locked out; 400s cost attackers nothing), before hashing; valid attempts recorded regardless of outcome. Default **5/email/hour**, env-overridable (`REGISTER_THROTTLE_MAX`, `REGISTER_THROTTLE_WINDOW_SECS`; `0` is clamped to 1 with a warning — it would otherwise disable registration). 429 + `rate_limited`.
- **Generalized per-user rate limiter** — new `rate_limit.rs`: in-memory sliding window keyed `(user_id, action)`, 1-hour window, budget read from `rate_limit_configs` **per check** (no caching; admin edits take effect on the next attempt — tested). Enforced on `POST /api/statements` (after validation, before row creation) and curation submit (after business rules, before row creation); 429 + `rate_limited`. New seeded keys: `statement_create_per_user_hour = 10`, `curation_submit_per_user_hour = 5` (curation submissions each trigger a sandbox auto-check → tighter). The Phase 5 submission limiter (`submission_per_user_hour`, DB-row-counted) is unchanged.
- **Generalized admin rate-limit API/UI** — `GET /api/admin/rate-limit` returns **all** rows (`[{key, value, updated_by, updated_at}]`); `PUT /api/admin/rate-limit/{key}` (unknown key → 404 — the key set is code-defined; value validation 1..=1000 as before). Admin UI renders a rate-limit table with per-row save + audit info; moderator read-only as before. Phase 7 admin tests updated to the new shape.
- **`audit_events`** — migration adds the table (id UUID, actor_id nullable FK — system actions, action, target_type/target_id, detail jsonb, created_at + indexes). Wired into: `role_changed` (detail `{from,to}`), `rate_limit_updated` (detail `{key,old_value,new_value}`), `admin_password_reset`, `password_changed` (self-service change, detail `{method:"self"}` — recorded because it is a privileged credential mutation). New `GET /api/admin/audit-events` (admin-only, paginated, newest first, `?action=` exact filter). Admin UI "Recent activity" section: actor/action/target/detail/time with readable labels + filter + pagination.
- **Admin password reset** — `POST /api/admin/users/{id}/reset-password`, admin-only, 404 unknown user. **Server-generated** one-time temp password: 20 chars (spec floor ≥8 — margin by design), CSPRNG, unambiguous alphabet (no `0/O/1/l/I`), returned once as `{user, temp_password}`; never stored (only the Argon2id hash) and never recorded in the audit log. Bumps `auth_version` + `password_changed_at` (all target sessions die). Frontend: per-row "Reset password" button (hidden on own row, consistent with the role editor) → confirm modal → one-time-password modal with Copy + "shown once / never stored in plaintext" warning; Escape/backdrop close; a11y-clean (svelte-check 0/0).
- **CSP hardening** — new `csp.rs`: at router construction, when `STATIC_DIR` is set and `index.html` exists, every inline `<script>` (no `src`) is extracted (quote-aware, consumes quoted-or-bare attribute values so `data-x=src=1` is never misread as external), **entity-decoded** (`&amp;`→`&` etc. — browsers hash decoded text; pragmatic subset: named `amp lt gt quot apos` + numeric decimal/hex — all the machine-generated boot script contains), sha256→base64 per distinct script, served as `script-src 'self' 'sha256-…' …` with `'unsafe-inline'` **dropped**; INFO log on the active path. Fallback (spec-sanctioned): no static dir / missing index / extraction failure → `'unsafe-inline'` kept + clear warning (dev-mode "no STATIC_DIR" logs at info — API serves no HTML there). Dev story: `make dev-web` (Vite) unaffected — documented in DEPLOY.md §4. Verified live against the real build: hash in the served header matched an independent recomputation; served HTML byte-identical; SPA fallback + health green.
- **Reviewer-added tests** (`apps/api/tests/phase10_review.rs`, 5, kept in-tree): raw-DB audit-row grep proving no temp-password trace after admin reset; every outstanding token dies on self password change (two sessions); invalid statement payloads consume no creation budget; `SlidingWindow` expiry + "denied attempts not recorded" semantics; CSP extraction edge cases (commented-out `<script>` → extra harmless hash, `<script>` inside a JS string consumed as content, unterminated tag → fail-safe fallback).
- **Tests** — API suite **139** (106 pre-existing preserved + 33 new incl. reviewer's 5; only `rate_limit_default_is_fifteen` replaced by its superset `rate_limit_list_returns_all_seeded_keys`); worker 60 unchanged; `make lint` + `make web-check` (svelte-check 0 errors/0 warnings) + `make check` green.

**Key files**: `migrations/0005_sessions_audit_rate_limits.sql`, `apps/api/src/{csp,rate_limit,audit}.rs` (new), `apps/api/src/{error,config,state,lib}.rs`, `apps/api/src/auth/{jwt,mod,throttle}.rs`, `apps/api/src/handlers/{auth,admin,statements,curation}.rs`, `apps/api/src/models.rs`, `apps/api/tests/{sessions,csp,rate_limits,phase10_review}.rs` (new) + `{admin,throttle,schema}.rs`, `apps/web/src/lib/{api,types}.ts`, `apps/web/src/routes/{login,admin,curation}/+page.svelte`, `apps/web/src/routes/curation/[id]/+page.svelte`, `apps/web/src/app.css`, `docs/DEPLOY.md`, `.env.example`, `deploy/{.env.example,docker-compose.yml}`

**Verify by**:
```sh
make check                          # fmt + clippy + tests (139 API incl. phase-10 suites) + frontend
cargo test -p prepass-api --test sessions --test csp --test rate_limits --test phase10_review
# end-to-end CSP: make web-check → STATIC_DIR=apps/web/build cargo run -p prepass-api
#   → curl -sI http://127.0.0.1:8080/ | grep -i content-security-policy
#   (script-src must carry 'sha256-…' and NOT 'unsafe-inline')
# admin reset: sign in as admin → /admin → Users → "Reset password" → copy the one-time
#   password → old sessions 401 session_expired → sign in with the temp password
```

**Notes / gotchas**
- **In-memory throttles/limiters are per-process and reset on restart** — the documented self-hosted trade-off (same stance as the Phase 8 login throttle): the limit is always enforced, never spoofable, but an API restart clears windows. Budgets for the per-user limiter live in the DB (admin edits take effect immediately); only the window state is in-memory.
- **Registration-throttle ordering is deliberate**: validation first, throttle second — invalid payloads never consume budget (anti-lockout), valid attempts always count (anti-spam). A 503'd curation enqueue still consumes budget, matching the Phase 5 submission limiter (persisted failed rows count).
- **JWT has no `jti`/nonce**: two tokens issued in the same second for the same user at the same version are byte-identical (same `sub/iat/exp/av`). Harmless today (the reviewer's test works around it with a 1.1 s sleep); if token distinctness ever matters (e.g. single-use tokens, audit), add a `jti` — future work, not a Phase 10 gap.
- **CSP scanner hardening applied post-review**: the opening-tag scan now consumes quoted-or-bare attribute values (`<script data-x=src=1>` stays inline — the bare-`src=` misread would have silently dropped the hash and bricked boot); entity decoding happens before hashing (browsers hash decoded text). The decoder is a pragmatic subset — if a future build ever introduces another entity inside the boot script, `csp_hashes_the_real_built_spa_when_available` fails loudly (it skips in CI where the frontend isn't built; run it locally after `make web-check`).
- **Admin self password reset is allowed via the API** (recovery path); the UI hides the button on the caller's own row, consistent with the role editor's self-change guard.
- **Audit-events endpoint is admin-only** (moderators 403), even though rate-limit *reads* stay moderator-visible.
- `.env.example` still carries the vestigial `SUBMISSION_RATE_LIMIT_PER_HOUR` (unused since Phase 5 moved to DB-backed limits) — left untouched, out of scope.
- `sha2`/`rand` became direct API deps (both already in the graph via sqlx — no lockfile version changes).

### Phase 11 — Reliable queue, retries, worker scale & accurate timing — ✅ Done

**Scope**: no lost jobs, fair timing, tunable throughput — processing-list queue with startup recovery, transient/permanent JudgeError classification + retries, `WORKER_CONCURRENCY` with graceful drain, in-container timing + kill deadline, processing depth in admin stats, horizontal-scaling + runsc timing docs.

**Done**
- **Processing-list queue** — claim via `BLMOVE prepass:judge prepass:judge:processing RIGHT RIGHT` (redis 0.32 supports it natively; Redis ≥6.2), ack via byte-exact `LREM … 1 <popped payload>`. The claim pops the TAIL, matching the API's LPUSH-to-the-head producer — the queue stays FIFO, exactly like the pre-Phase-11 BRPOP behavior (the first implementation claimed from the head, inverting the queue to LIFO — caught in review by `reviewer_queue_claims_jobs_in_arrival_order`, fixed before commit). Payloads carry `attempt` (missing = 1 — backward compatible with the API's enqueue; canonical byte-stable requeue serialization, unit-tested). Startup recovery drains the processing list: `attempt < JUDGE_MAX_ATTEMPTS` (default 3, `JUDGE_MAX_ATTEMPTS`) → requeue attempt+1 (+ submission back to `queued`, stale judge run ended); exhausted → fail/reject naming the attempts. **Reaper reconciliation**: recovery runs before the Phase 8 reaper, and BOTH requeue paths (startup recovery and the in-loop transient-failure requeue — the latter initially skipped the DB reset; caught in review by `reviewer_transient_retry_leaves_no_stale_judge_runs`, fixed before commit) reset the submission to `queued` + end the failed attempt's judge run, so the reaper only ever sees queue-unaccounted work (Redis loss, pre-Phase-11 BRPOP orphans); its behavior/signature is unchanged.
- **JudgeError classification** — `is_transient()`: Sandbox/Db/Io/Resource (new variant for host-side staging IO) transient; SubmissionNotFound/Source/Staging (program-caused: watchdog, output caps) permanent. Transient → requeue until exhausted, then fail-with-reason naming the attempts; permanent → fail immediately. Curation exhausted → request rejected + note "auto-check could not complete: …" + statement flip (Phase 6 parity). `CheckError::is_transient` mirrors it.
- **WORKER_CONCURRENCY** (default 1) — semaphore-bounded pool; per-submission **and per-attempt** staging dirs; `rm -f` before every `docker run` (retry-after-crash collision fix); SIGTERM/SIGINT graceful drain (stop claiming ≤1 s later, hand back a just-claimed job, bounded 30 s drain, then force-exit — leftovers stay in the processing list for next-startup recovery); heartbeat moved to a background task (fixes staleness while the loop blocks on permits); `--once` unchanged. The production compose worker got `stop_grace_period: 35s` so docker's SIGKILL matches the drain bound.
- **Accurate timing** — run wrapper timestamps around the program exec via `/proc/uptime` (POSIX sh; verified on busybox/dash/bash + all three images; octal-leading-zero trap handled) → `.etime`; hard kill at `time_limit_ms + JUDGE_KILL_GRACE_MS` (default 1000); TLE when killed past the deadline OR measured in-container time > limit + 500 ms tolerance (constant `TLE_TOLERANCE_MS`, documented — absorbs runtime startup + jitter; "sleep exactly at limit" is NOT TLE); score curve + reported `time_ms` use the measured program time (container-lifetime fallback for killed runs). Compile/evaluator budgets keep kill-at-limit (grace applies to the judged program only).
- **Admin** — `GET /api/admin/stats` + `processing_depth` (`LLEN <queue>:processing`, null when unreachable — same best-effort pattern as `queue_depth`); admin UI "Processing" card.
- **Docs/env** — DEPLOY.md §6.1 horizontal scaling (shared queue, concurrency sizing, graceful restarts, crash recovery, the honest double-processing overlap window + stop-before-start, runsc timing note) + config table; `WORKER_CONCURRENCY`/`JUDGE_KILL_GRACE_MS`/`JUDGE_MAX_ATTEMPTS` wired into worker config, both `.env.example`s, compose passthroughs.
- **Tests** — worker suite 77 (was 60): +6 unit (classifier ×2, payload byte-stability, wrapper timing, TLE tolerance), +8 queue_recovery (killed-worker recovery with the real binary + SIGKILL — reviewer-hardened; retries fail-with-reason via fake docker shim; concurrency=3 without cross-talk + wall-time parallelism proof; curation exhausted; reviewer: recovery reconcile vs the reaper, curation-entry recovery untouched, retry-leaves-no-stale-runs, FIFO claim order), +3 timing (exactly-at-limit not TLE; beyond-limit-exiting-own TLE 0; far-beyond killed-at-deadline TLE 0). Docker-gated ones run under `make test-judging`; the shim-based ones also run in `make test`. API suite 139 + the `processing_depth` stats extension; hardening suite untouched + green.

**Key files**: `apps/worker/src/{queue,runner,docker,config,models,check}.rs`, `apps/worker/tests/{queue_recovery,timing,common/mod}.rs`, `apps/api/src/{queue,models}.rs` + `handlers/admin.rs`, `apps/web/src/{lib/types.ts,routes/admin/+page.svelte}`, `deploy/{docker-compose.yml,.env.example}`, `.env.example`, `docs/DEPLOY.md`

**Verify by**:
```sh
make lint && make test && make test-judging   # 216 cargo assertions; worker 77 incl. the new suites
make web-check
# timing/queue proof runs (execute, not skip): PREPASS_RUN_DOCKER_TESTS=1 cargo test -p prepass-worker --test timing --test queue_recovery -- --nocapture
```

**Notes / gotchas**
- **BLMOVE returns the element only** (unlike BRPOPLPUSH's `(key, value)` pair) — a wrong return-type annotation fails silently into the redis-error retry loop (caught by the curation-exhausted test). **BLMOVE direction matters**: the API LPUSHes to the head, so the claim must pop the TAIL (`RIGHT`) — claiming the head inverts the queue to LIFO and starves the oldest submissions (reviewer-pinned; fixed before commit). Do not "optimize" the producer to RPUSH without flipping the claim side (documented in `apps/api/src/queue.rs`).
- **Both requeue paths reset the DB** (submission → `queued`, stale judge run → `failed`): the in-loop transient-failure requeue initially didn't, leaving phantom compiling/running judge runs after a successful retry and a stale `failure_reason` over a later score if the worker died between requeue and retry (reviewer-pinned; fixed before commit).
- **A just-claimed job during shutdown is handed back** (LPUSH-first ordering everywhere: duplicate-on-crash beats loss); a SIGKILL between the DB commit and the LREM ack leaves the entry in the processing list — correct, the next startup recovers it (burns an attempt).
- **Retry-after-crash reuses the container name** (deterministic per submission — deliberate: `spawn_container`'s `rm -f <name>` is exactly how a recovering worker clears a dead worker's orphan container; folding the attempt into the name would break that cleanup — see the comment at `runner::container_name`). The residual collision case is the documented duplicate-processing overlap window; it self-heals via the transient-retry path.
- **Double-processing window** (new worker starts while an old one lives): recovery requeues the old worker's in-flight jobs → duplicate `judge_runs`, last writer wins — documented in DEPLOY.md §6.1; prefer graceful restarts / stop-before-start.
- **Pre-Phase-11 workers discard `attempt`-carrying payloads** (deny_unknown_fields) — same "don't mix worker revisions across a deploy" caveat as Phase 6.
- **Timing tolerance is a constant** (500 ms), not env-configurable; the acceptance "exactly at limit" case uses C++ so it's robust under both runc and runsc CI (python startup under gVisor could approach the tolerance — if the runsc CI job ever flags case 1, raise the constant rather than weaken the test).
- `JUDGE_KILL_GRACE_MS` applies to the judged program's run containers only; compile/evaluator budgets keep killing at their limits.
- CARGO_HOME quirk applies to `make test-judging` on locked-down sessions (documented since Phase 9): `CARGO_HOME=$PWD/.cargo-home make test-judging`.

### Phase 12 — Languages: Rust, C, Go — ✅ Done

**Scope**: extend the judge beyond Python/C++/Java — additive `language` enum
migration (rust/c/go), a data-driven language registry in the worker, three
new digest-pinned pipelines (Rust `rustc -O` on `rust:1-alpine`, C
`gcc -O2 -std=c11` reusing the pinned `gcc:14`, Go `go build` on pinned
`golang:1.25-alpine` with a staged minimal `go.mod`), pin propagation
(config/Makefile/compose/.env.examples/DEPLOY), API extension map +
validation, frontend selects + submit extension check, curation parity,
per-language judging tests.

**Done**
- **Migration 0006** — `ALTER TYPE language ADD VALUE` ×3 (PG takes one value
  per statement; PG≥12 allows it inside sqlx's per-migration transaction —
  the new labels just aren't usable until commit, and nothing references
  them). Additive: labels append, no ordinal shift.
- **Language registry** (`apps/worker/src/languages.rs`) — one `LanguageSpec`
  per language (extensions, image, source naming, compile template + output
  binary + per-file cap, run template, extra staged files). compile.rs /
  runner.rs match logic removed; `config.image_for` delegates to the registry.
  Python/C++/Java commands pinned BYTE-IDENTICAL by unit tests; the 12
  existing sandbox tests pass unmodified.
- **Rust** — `rustc -O` (stable shorthand for `-C opt-level=2`, verified on
  the pinned rustc 1.100.1), single file, stdlib-only, no Cargo/registry/
  writable-HOME needs. **C** — `gcc -O2 -std=c11`, reuses the gcc:14 pin.
  **Go** — worker stages a minimal `go.mod` (`go 1.25`, coupled to the image
  toolchain — `GOTOOLCHAIN=local` fails loudly on a downgrade); compile runs
  `CGO_ENABLED=0 GOFLAGS=-mod=mod GOPROXY=off` with GOCACHE/GOPATH/HOME/TMPDIR
  inside the writable staging dir (read-only rootfs; the image's /root
  defaults are unwritable for uid 1000); static binaries run on musl. Go's
  compiler writes >8 MiB intermediates (runtime `_pkg_.a` ~12 MiB, measured),
  so its COMPILE phase carries a 64 MiB per-file cap (`SandboxParams.
  fsize_limit_bytes`, new; run containers keep 8 MiB everywhere).
- **Pins** — `rust:1-alpine@sha256:18f97694…`, `golang:1.25-alpine@sha256:
  1ae0735f…` (index digests, multi-arch) wired into worker defaults
  (`SANDBOX_IMAGE_RUST`/`SANDBOX_IMAGE_GO`), Makefile, compose, both
  .env.examples, DEPLOY.md §5 (+ §5.1 pipeline notes, go.mod bump coupling).
  The gcc:14 TAG drifted upstream mid-phase — the pin correctly stayed.
- **API/frontend** — Language enum + `extension_for` (`.rs`/`.c`/`.go`,
  one-extension-per-language shape kept); authoring/update validation accepts
  the new languages (serde; unknown → 422); types.ts + StatementForm selects
  (language + reference solution) + submit-page extension map; badges render
  via `.toUpperCase()` (covered).
- **Curation parity** — check.rs needed NO changes (it drives only
  `prepare_and_compile` + `execute_subtask`, both registry-driven; the
  reference-language match check is enum-generic).
- **Tests** — worker suite 94 (was 77): +8 Docker-gated judging (rust/c/go
  trivial → 100%, go files mode → 100%, go third-party import → `compile_error`
  fast-fail, rust/c/go broken source → `compile_error` + submission failed),
  +9 unit (byte-identical legacy command pins, new-language commands,
  launch/naming, go.mod staging, java class parsing moved from compile.rs,
  registry↔API extension-map agreement, per-container fsize rendering,
  run-wrapper 8 MiB cap pin). API suite 143 (was 139): +2 statement-validation
  (new languages accepted; unknown language 422), +2 upload-extension
  (`.rs`/`.c`/`.go` accepted + persisted; mismatches 400); schema enum lock
  extended (language.rust/c/go). 237 cargo assertions total.
- **Carry-over (Phase 11 review nits)** — queue_recovery.rs: the two
  "EXPECTED TO FAIL on the review tree" contract-pin docstrings (and the
  section header) flipped to historical past tense; the concurrency test now
  deletes its `:processing` key after the worker kill (kill-race orphan
  cleanup).
- **Phase 11 queue/timing untouched** — new pipelines run through the same
  `run_sandbox`/wrapper/`.etime`/watchdog paths; recovery demonstrated E2E
  (killed worker's job requeued by the next worker, attempt=2).

**Key files**: `apps/worker/src/{languages,compile,runner,config,docker,models}.rs`,
`apps/worker/tests/{sandbox,common/mod,queue_recovery}.rs`, `migrations/0006_languages_rust_c_go.sql`,
`apps/api/src/{models,storage}.rs` + `tests/{schema,statements,submissions}.rs`,
`apps/web/src/lib/{types.ts,components/StatementForm.svelte}`,
`apps/web/src/routes/statements/[slug]/submit/+page.svelte`,
`Makefile`, `.env.example`, `deploy/{docker-compose.yml,.env.example}`, `docs/DEPLOY.md`

**Verify by**:
```sh
make lint && make test && make test-judging   # 237 cargo assertions; sandbox 20/20
make web-check
PREPASS_RUN_DOCKER_TESTS=1 cargo test -p prepass-worker --test sandbox -- rust_ c_ go_ -- --nocapture
```

**Notes / gotchas**
- **Go compile needs a bigger per-file cap** (64 MiB vs the 8 MiB default):
  the compiler's intermediate package archives exceed 8 MiB. The cap is
  per-spec (registry) and applies to the compile container only — submission
  output caps are unchanged. Go cold-cache builds peak ~64 MB of staging
  (work dir + cache) — inside the default 256 MB watchdog, but stdlib-heavy
  programs use more (raise `SANDBOX_DISK_MAX_MB` if Go compiles ever fail
  with a disk detail).
- **`go.mod`'s `go` directive is coupled to the pinned image's toolchain
  major** (1.25). Bumping the Go image to a different major.minor must bump
  the directive in `languages.rs` in the same change (`GOTOOLCHAIN=local`
  fails the compile otherwise — deliberate, no downloads).
- **Go builds are stdlib-only by construction**: `GOPROXY=off` +
  `--network none` — a third-party import fails fast with a compiler error
  (pinned by `go_third_party_import_fails_fast_with_compile_error`).
- **`rustc -O`** is the stable opt-level shorthand (verified on the pinned
  image); no Cargo, no registry, no writable HOME needed.
- The `gcc:14` tag drifted upstream during the phase (new index digest) —
  the pin stayed put; C reuses it. Reminder that tag pins float, digest pins
  don't.
- **OrbStack file-sharing wedge (macOS dev machines)** — hit mid-phase:
  OrbStack's file-sharing can wedge on bind mounts of host paths under
  `/Users` (esp. `~/Documents`): sandbox containers then hang in `Created`
  and cannot be inspected/killed/removed, and new mounts of those paths
  stall. Mounts of `/tmp`, `$TMPDIR` and `/opt/homebrew` are unaffected — and
  the test suites stage under `$TMPDIR`, so **all gates and Linux CI are
  unaffected** (this was an environment issue, not a Phase 12 code issue:
  the full judging suite was green before the degradation and ~15 Go builds
  succeeded before it). Recovery is a full OrbStack restart:
  `osascript -e 'quit app "OrbStack"'; pkill -f -i orbstack; open -a OrbStack`.
  If it recurs, the user-level fixes are OrbStack's Documents-folder
  permission (System Settings → Privacy & Security → Files and Folders) or a
  Mac restart. Leftover `Created`-state containers from a wedged daemon
  clear on the restart.

### Phase 13 — Design system, dark mode & rich-text foundations — ✅ Done

**Scope**: consistent UI foundation for all upcoming features — design tokens +
dark mode in `app.css`, a 13-component UI kit, marked+DOMPurify markdown
infrastructure rendered on the statement page, and a vitest gate.

**Done**
- **Design tokens** (`src/app.css`) — `:root` shared scales (type `--text-2xs…3xl`,
  spacing `--space-1…16`, radii, shadows, transitions, focus-ring, fonts,
  layout/z) + light and `[data-theme='dark']` palette blocks with full semantic
  quads (accent, danger, success, warning, info as fg/bg/border/text; plus
  spoiler, subtle-bg, surface-sunken, backdrop, focus, code surfaces). Every
  legacy class refactored onto tokens (scripted scan: zero hardcoded colors
  outside the token blocks) and the five routes with inline
  `var(--muted/--border/--accent/--radius)` refs were updated (incl. two
  hardcoded spoiler-color notices → `.notice.spoiler`) — existing pages are
  dark-mode correct with NO route migration (Phase 14).
  `prefers-reduced-motion` kills animation/transition globally; global
  `:focus-visible` token ring. Review fix: light `--color-text-muted` darkened
  (`#6b736e` → `#646c67`) so muted text passes WCAG AA on bg AND subtle-bg
  (4.96:1 / 4.58:1 via `apps/web/contrast-check.py`; dark untouched, passing).
- **Dark mode** — no-flash inline script in `app.html` `<head>` BEFORE all
  stylesheets (localStorage `prepass-theme` → prefers-color-scheme → light;
  plain inline JS, CSP-hashed by the API like the boot script). Runtime owner
  `#lib/theme.ts` (store + `toggle`/`set`; persists explicit choices; follows
  OS changes while none stored); nav sun/moon `ThemeToggle` (aria-label names
  the target theme). Verified live: built index.html carries the theme script
  before the stylesheet link, and the served CSP has a sha256 for EVERY inline
  script (theme + SvelteKit boot — hashes match independent recomputation), no
  `'unsafe-inline'` in script-src. DEPLOY.md §headers updated (two hashed
  scripts as of Phase 13).
- **UI kit** (`src/lib/components/ui/`, 13) — Button, Input, Textarea, Select,
  Card, Badge, Tabs, Table (generic `generics="T"`), Modal, Alert, EmptyState,
  Skeleton, Pagination + `cn`/`uniqueId`/`types`/barrel. Svelte 5 idioms:
  `children` snippets, `$bindable` values, rest-props pass-through, scoped
  token-driven styles (`pp-` prefix). Tabs: roving tabindex + Arrow/Home/End
  auto-activation, disabled skipping; mount-time default selection sets `value`
  directly (no `onchange` — review fix, avoids consumer double-fetch). Modal:
  Escape + backdrop close, document-level keydown, Tab-trap, focus-in/out
  (Phase 10 admin-modal pattern continued); review fix: `onclose` now fires on
  EVERY true→false transition of `open`, including caller-driven external
  closes (pinned by `Modal.mount.test.ts`). Not yet imported by routes —
  Phase 14 migrates onto them.
- **Markdown** — `#lib/markdown.ts` (marked GFM → DOMPurify: FORBID_TAGS
  script/style/iframe/object/embed/form/controls/meta/link/base; hooks strip
  ALL `on*` attrs and `javascript:`/`vbscript:`/`data:` URIs on URL-bearing
  attrs; links get `rel="noopener noreferrer"`, external ones `target="_blank"`;
  safety contract documented; no eval/Function — CSP-safe). `Markdown.svelte`
  renders it via {@html}; `.markdown` typography in app.css (global — {@html}
  carries no scope classes). `/statements/[slug]` renders markdown instead of
  raw pre-wrapped text.
- **vitest gate** — `make web-test` (vitest 5 + jsdom), wired into `make check`,
  `.githooks/pre-push`, CI `web` job. **60 tests**: 10 sanitization + 10 theme
  (original) + **34 adversarial sanitizer vectors (reviewer)** + 3 Modal mount
  (jsdom `mount()`, needs the svelte plugin + browser resolve condition in
  vitest.config.ts) + 3 theme-script sync (app.html inline script ↔ theme.ts:
  same storage key, same stored→OS→light order, script before
  `%sveltekit.head%`). jsdom, NOT happy-dom: happy-dom's DOMParser is
  incompatible with DOMPurify (tags get unwrapped, scripts survive — caught by
  the tests). Reviewer's `apps/web/contrast-check.py` (WCAG token-pair ratios,
  both themes) kept for Phase 14's a11y pass.
- **Deps** (audited via `make audit`, clean): marked 18.4.0, dompurify 3.5.1,
  vitest 5.1.2, jsdom 31.0.1.

**Key files**: `apps/web/src/app.css`, `apps/web/src/app.html`,
`apps/web/src/lib/{theme,markdown}.ts` (+ `theme-script.test.ts`,
`markdown.test.ts`, `markdown.adversarial.test.ts`),
`apps/web/src/lib/components/{ThemeToggle,Markdown}.svelte`,
`apps/web/src/lib/components/ui/*` (incl. `Modal.mount.test.ts` +
`Modal.test-fixture.svelte`), `apps/web/src/routes/+layout.svelte`,
`apps/web/src/routes/statements/[slug]/+page.svelte`,
`apps/web/vitest.config.ts`, `apps/web/contrast-check.py`,
`apps/web/package.json`, `Makefile`, `.githooks/pre-push`,
`.github/workflows/ci.yml`, `README.md`, `AGENTS.md` §4/§5, `docs/DEPLOY.md`

**Verify by**:
```sh
make web-check && make web-test    # svelte-check 0/0 + build; 60 vitest tests
make check                         # full gate incl. web-test
python3 apps/web/contrast-check.py # WCAG token ratios, both themes (Phase 14 re-run)
# CSP/no-flash live check: make web-check →
#   set -a; . ./.env; set +a
#   STATIC_DIR=$PWD/apps/web/build API_PORT=18099 cargo run -q -p prepass-api
#   curl -sI http://127.0.0.1:18099/ | grep -i content-security-policy
#   (script-src: two 'sha256-…' — theme + boot — and NO 'unsafe-inline';
#    served HTML: theme script appears before the stylesheet link)
```

**Notes / gotchas**
- **The inline theme script and `#lib/theme.ts` deliberately duplicate the
  resolution logic** (stored → OS → light): the inline script cannot import
  modules pre-boot and must stay tiny/plain for CSP hashing. Changing one
  requires changing the other — `theme-script.test.ts` now pins the sync
  (key + order + head placement); `theme.test.ts` pins the runtime behaviour.
- **DOMPurify blocks ALL `data:` URIs** (including `data:image`) — statements
  don't embed images; strictness chosen deliberately. Relax only with review.
- **The UI kit is not yet in the build bundle** — no route imports it until
  Phase 14 (tree-shaken); svelte-check covers it now, Phase 15 E2E exercises it.
- **Legacy `.btn`/`.badge`/`.card`/… classes stay in app.css** (token-driven,
  dark-mode safe) alongside the kit until Phase 14 migrates routes — the dual
  system is intentional and temporary.
- **Modal assumes one modal at a time** (nested modals would both trap Tab).
- **Deferred to Phase 14 (review findings, not done here)**: curation review
  page (`routes/curation/[id]/+page.svelte`) still renders raw `statement_md`
  — switch to `<Markdown>` during route migration; form-control borders →
  `--color-border-strong` in the a11y pass; undefined `.cards` wrapper class
  cleanup (curation/author/statements browse pages).
- **`contrast-check.py` still flags `--color-border` on `--color-surface`**
  (~1.3:1 vs the tool's 3:1 UI threshold) — decorative card/input borders,
  not required component boundaries (WCAG 1.4.11 scope); kept as-is, revisit
  in the Phase 14 a11y pass.
- **Rust gates in this workspace need `CARGO_HOME=$PWD/.cargo-home`** (global
  `~/.cargo` lacks lockfile-pinned serde_core 1.0.230; sandbox blocks
  `~/.cargo` writes). Pre-existing environment quirk, not Phase 13.
- `make audit`'s cargo side reports the pre-existing allowed chrono-unmaintained
  warning (RUSTSEC-2026-0543) — unchanged by this phase.

### Phase 14 — Route migration & SPA polish — ✅ Done

**Scope**: every route on the Phase 13 design system; mobile nav collapse;
responsive tables/forms (375px target — structural verification, see Notes);
a11y pass (labels, focus order, contrast); landing refresh; about alignment;
`+error.svelte` (404/500) rendered for unknown routes via the SPA fallback.

**Done**
- **Route migration (15 routes + StatementForm/CurationPanel)** — every route
  now renders the ui kit (Button/Card/Badge/Tabs/Table/Modal/Alert/EmptyState/
  Skeleton/Pagination/Input/Textarea/Select). Reviewer audit: **zero behavior
  drift** — per-route script diffs vs pre-migration confirm identical API
  calls, state logic, auth gating, spoiler `confirm()` prompts, rate-limit
  notices, results polling, and session-expired redirects. `.pre` kept for
  input/output display; curation review `statement_md` now renders via
  `<Markdown>` (Phase 13 deferred item); the undefined `.cards` wrapper is
  replaced by the `.card-list` utility on all three browse pages.
- **Legacy class removal** — `.btn`(+modifiers)/`.badge`(+modifiers)/`.card`/
  `.tabs`/`.notice`(+`.info`/`.spoiler`)/`.error-box`/`.ok-box`/`.notice-box`/
  `.subtask-card`(+variants)/`.subtasks-note`/`.pagination`/`.verdict-*`/
  `.results-table`/`.score-big`/`.hidden-subtask`/`.admin-grid`/`.big-number`/
  `.modal-backdrop`/`.modal-card` + bare form-element styles removed from
  app.css after grep-proved zero usage. Kept: `.pre`, `.example-input-label`,
  `.muted`, `.container`, nav, `.markdown`, tokens; `.row`/`.grid-2` kept and
  made responsive (1 column ≤767px). New global utilities: `.sr-only`,
  `.card-list`, `.card-link`, `.table-scroll`, `.btn-block`, `.spoiler-note`,
  `.skip-link`.
- **Mobile nav collapse** — hamburger <768px in `+layout.svelte`:
  `aria-expanded`/`aria-controls`/`aria-label`; Escape closes and refocuses
  the toggle; link clicks and navigations close the menu; theme toggle +
  handle + auth buttons live inside the collapsed panel. Desktop keeps the
  pre-migration flat rhythm via `display: contents`. `aria-current="page"`
  on the active nav link; skip-to-content link added.
- **Responsive (375px target)** — all 5 tables (admin ×3, submissions list,
  results) wrapped in `.table-scroll` (horizontal scroll inside, page never
  scrolls — 5/5 verified); form grids collapse ≤767px; landing steps/about
  grid collapse; feature/admin grids auto-fit/auto-fill; zero fixed widths
  >300px (grep-verified). Browser-level verification deferred to Phase 15
  (see Notes — Finding 2).
- **A11y pass** — kit form controls auto-wire labels; hand-rolled spots
  verified/wired (file input `for`/`id`, example checkbox label-wrap, audit
  filter visible label, admin role-select `aria-label`, curation note
  textarea visible label). **Contrast**: `contrast-check.py` — ALL 36 pairs
  pass in BOTH themes. `--color-border` darkened to the 3:1 UI threshold
  (light `#e5e2da`→`#98938a` 3.05:1, dark `#30343a`→`#68707a` 3.18:1 —
  resolves the Phase 13 exception); `--color-border-strong` (`#7c786f` /
  `#7e858e`, ~4.3–4.4:1) is now the form-control boundary (Phase 13
  deferred item, applied in the kit components).
- **Landing refresh** — hero (one-liner + "Browse problems" + auth-aware
  secondary "Start authoring"/"Sign in"), 3-step how-it-works (browse →
  upload → scored), 6-feature grid (hidden subtasks + aggregate scoring,
  time/memory curve, six languages, curated badge system, sandboxed
  judging, self-hosted/MIT), closing CTAs. Honest to PLAN.md §1–§2 + the
  shipped product. The old auto-redirect to /statements is gone — the
  landing is the front door (spec item 6).
- **About page** — aligned with landing + design system: how-it-works +
  Cards for scoring / curation & trust / languages & I/O / self-hosted +
  CTAs; stray nested `<main>` removed. Review fix (Finding 1): the
  "Curator-verified" description no longer says "before publishing" —
  curation requires a PUBLISHED statement; user-created statements earn the
  badge only after approval and appear in the User-created tab until then.
  (PLAN.md §2 carries the same loose wording — correction queued for the
  Phase 33 docs pass, not edited here.)
- **`+error.svelte`** — status-aware (404 "Page not found" vs "Something
  went wrong" + message), home + browse CTAs, token-driven, both themes.
  Mechanism verified LIVE: API `ServeDir.fallback(ServeFile(index.html))`
  (`apps/api/src/lib.rs`) serves index.html for unknown non-API paths
  (checked: `GET /statements/<unknown>` → 200 text/html), the client router
  then can't match → error page. Build inclusion verified (`_error` chunks +
  strings in build output). CSP untouched (two hashed inline scripts).
- **Kit adjustments (review: 65/65 vitest green)** — (1) rest-props typed:
  Input/Textarea/Select/Button intersect `HTMLInputAttributes`/
  `HTMLTextareaAttributes`/`HTMLSelectAttributes`/`HTMLAttributes<EventTarget>`
  — the documented aria-*/event/pass-through attrs were previously
  un-typeable (svelte-check rejected them); runtime unchanged. (2) Modal
  `dismissible` prop (default true) gates the INTERNAL Escape/backdrop close
  paths only — external `open=false` still fires `onclose` (Phase 13
  contract pinned); needed for the admin reset modal's in-flight guard
  (`dismissible={!resetBusy}`). Reviewer added 5 `Modal.dismissible` mount
  tests (Escape/backdrop inert, external close still fires, focus trap
  stays active, default-case contrast) → **65 tests**. (3) Form-control
  borders → `--color-border-strong`.
- **Gates** — `make web-check` (svelte-check 0/0 + build), `make web-test`
  (65/65), `make lint`, `make test` (exit 0, Rust untouched), `make audit`
  (cargo: pre-existing allowed chrono warning only; pnpm: no known
  vulnerabilities; no new deps — package.json/pnpm-lock untouched).

**Key files**: `apps/web/src/app.css`, `src/routes/{+layout,+page,+error}.svelte`,
`src/routes/{about,login,statements,author,submissions,curation,admin}/**`,
`src/lib/components/{StatementForm,CurationPanel}.svelte`,
`src/lib/components/ui/{Button,Input,Textarea,Select,Modal}.svelte`
(+ reviewer's `Modal.dismissible.test.ts`/`-fixture.svelte`)

**Verify by**:
```sh
make web-check && make web-test    # svelte-check 0/0 + build; 65 vitest tests
make lint && make test && make audit
python3 apps/web/contrast-check.py # all 36 pairs, both themes
# SPA fallback live check: make web-check → set -a; . ./.env; set +a
#   STATIC_DIR=$PWD/apps/web/build API_PORT=18099 cargo run -q -p prepass-api
#   curl -s -o /dev/null -w '%{http_code} %{content_type}\n' \
#     http://127.0.0.1:18099/no/such/route   # → 200 text/html (index.html)
```

**Notes / gotchas**
- **375px / mobile-nav / dark-mode-render verification lands with Phase 15
  (Finding 2 — process)**: no browser tooling existed in this workspace
  (no Chrome/Chromium anywhere; Playwright arrives with Phase 15). This
  phase verified STRUCTURALLY: media queries (nav collapse + form grids +
  landing/about ≤767px), `.table-scroll` on all 5 tables, fluid grids
  (auto-fit/auto-fill), zero fixed widths >300px, plus the live SPA-fallback
  curl check. The Phase 15 Playwright harness MUST assert: no horizontal
  scroll at 375px, mobile nav open/close/Escape, and dark-mode rendering.
- **Svelte 5 scoping (hit repeatedly)**: a component's root element does
  NOT inherit the parent's scope — page-scoped styles cannot style
  `<Card class="x">` etc. (the compiler marks such rules "(unused)";
  verified empirically). Patterns used: parent-owned wrapper divs,
  `:global()` selectors, or global utility classes in app.css. Snippet
  content IS parent-scoped and styles normally.
- **Tabs binding**: kit Tabs binds a `string`; union-typed states
  (category/filter/mode/role-filter) use a string state + `$derived` cast.
  Mount-time default selection does not fire `onchange` (Phase 13 fix) —
  initial loads stay single-fetch.
- **StatementForm numeric drafts are strings now** (input-native; kit Input
  binds strings); `validate()`/`buildPayload()` coerce with `Number()`
  exactly as before — validation messages and payloads identical.
- **Deliberate visual mappings** (review-approved): curation "Rejected"
  banner was green (ok-box) → danger Alert; submission status badges were
  all neutral → scored=success / failed=danger / in-flight=info; admin
  rate-limit table lost a vestigial empty admin-only column; authoring
  hidden-subtask cards unified (old markup accidentally mixed
  `.subtask-card` + `.hidden-subtask`); EmptyState wording rephrased into
  title/message/action (same information).
- **Landing double-`me()` (Finding 4, deferred nit)**: the landing fetches
  `me()` for its auth-aware CTAs while `+layout` also fetches it on
  navigation — two `/me` calls on landing load. Harmless; a shared auth
  store is the future optimization (Phase 22 account UX is a natural home).
- **`--color-border` is now 3:1 both themes** — card/table borders are
  visibly stronger by design (WCAG 1.4.11 direction; resolves the Phase 13
  contrast-check.py exception). Reverting = two token lines, but the gate
  then flags the pair again.
- **Kit Modal gained `dismissible`** — admin reset modal passes
  `dismissible={!resetBusy}` (Escape/backdrop inert while a reset request
  is in flight, matching the Phase 10 guard); external `open=false` still
  fires `onclose`. Pinned by the reviewer's 5 mount tests.
- No new deps; `app.html`/CSP untouched; Rust untouched (`make test` green,
  `make lint` clean).

### Phase 15 — E2E harness & CI — ✅ Done

**Scope**: browser-level regression protection for the golden paths — an
`apps/e2e` Playwright package driving the REAL production stack's UI (golden
path + curation path + the Phase 13/14 deferred UI verifications), a `make e2e`
full lifecycle mirroring the smoke discipline, and a CI job mirroring the smoke
job. The harness earned its keep immediately: it surfaced two real product
bugs, both fixed in-phase.

**Done**
- **apps/e2e Playwright package** — `@playwright/test` pinned to 1.65.2;
  chromium-only project; `baseURL` from `E2E_BASE_URL` (default
  `http://127.0.0.1:8080`); `workers: 1` + `fullyParallel: false` (shared
  stack); generous timeouts (judging is real: 420 s/test, 240 s judging
  polls); `trace: retain-on-failure` + `screenshot: only-on-failure`;
  `retries: 0`; a `globalSetup` that fails fast with a clear message when the
  stack is unreachable. Browsers install to a workspace-local
  `apps/e2e/.playwright-browsers` (the config defaults
  `PLAYWRIGHT_BROWSERS_PATH` there; an explicit env value wins) because
  sandboxed dev machines can't write `~/.cache`/`~/Library/Caches`.
  `test-results/`, `playwright-report/`, `node_modules/` and the browser dir
  are gitignored (verified via `git check-ignore` + `git add --dry-run`).
  Browser install is wired three ways: `make e2e-browser`, `scripts/e2e.sh`
  (idempotent), and the CI `--with-deps` step.
- **Golden-path spec** (`tests/golden-path.spec.ts`) — register → author
  (Python, stdin/exact, example + 2 hidden subtasks via "+ Add subtask",
  reference solution) → publish → submit a trivial correct `.py` (file upload)
  → results page polls to `scored` → aggregate **100.0%** + every per-subtask
  verdict **Correct** (hidden rows only; the example is excluded per Phase
  4/5). Also asserts the browse listing (User-created tab + "Not
  curator-verified" badge + meta line), statement-page markdown rendering
  (`**…**` → `<strong>`) + example with expected output + disclaimer, and the
  results-page category badge + disclaimer.
- **Curation-path spec** (`tests/curation.spec.ts`) — author creates +
  publishes + submits for curation (reference solution included) → worker
  auto-check runs → seeded admin logs in (a second browser context) → promotes
  the author to curator through the `/admin` role-select UI → the (now-curator)
  author sees the role-gated **Review** nav link, opens the curation inbox +
  request → the approve gate is verified (Approve disabled until
  `reference_solution_passed`) → approve → the **Curated** badge flips across
  the review page, the public statement page, the browse Curated tab (and gone
  from User-created), and the author's edit panel.
- **Phase 13/14 deferred verifications** (`tests/ui-verification.spec.ts`) —
  custom 404 (unknown route → "Page not found" + home/browse CTAs); 375px
  (landing/browse/statement/results: `scrollWidth <= innerWidth`, no
  horizontal page scroll, + mobile-nav hamburger open → links visible → Escape
  closes & refocuses the toggle → link-click closes); dark-mode persistence
  across reload (`prepass-theme` localStorage + `data-theme` attribute +
  rendered body background); admin reset-modal focus trap (focus moves in,
  Tab/Shift+Tab trapped, Escape closes — confirmation opened + cancelled, no
  reset ever executed); browse-tab roving tabindex (ArrowLeft/Right move AND
  activate, Home/End jump).
- **make e2e + scripts/e2e.sh** — full lifecycle mirroring smoke: render a
  throwaway `deploy/.env` if missing (never overwrite), `pnpm install
  --frozen-lockfile`, idempotent `playwright install chromium`, `make
  deploy-up`, wait for `/health/ready`, seed the dedicated e2e admin, run
  Playwright, teardown via an EXIT trap (`E2E_KEEP_STACK=1` keeps the stack for
  debugging; the failure-artifact location is printed). `make e2e-browser`
  pre-installs the browser. Runnable identically locally and from CI.
- **CI e2e job** — mirrors smoke (`main` + `workflow_dispatch`): pnpm install,
  `playwright install --with-deps chromium`, render throwaway `deploy/.env`,
  `make e2e`, `down -v` under `if: always()`. Smoke-scale runtime (the stack
  build dominates).
- **Two product bugs found by the new harness, fixed in-phase** (details in
  Notes): the authoring form was silently un-submittable with the default
  Weight (an HTML step mismatch — release-blocking), and the custom 404 never
  showed "Page not found" (SvelteKit 3.5 passes no `status` prop to
  `+error.svelte`). Both fixed; a numeric-input sweep confirmed no other step
  mismatches.
- **Docs / build hygiene** — `docs/DEPLOY.md` §7.1 "Browser E2E suite" + a
  README "End-to-end tests" section. `.dockerignore` added: builds were
  shipping ~9.2 GB of `target/` + `node_modules` (and `.env` secrets) as the
  Docker build context — now ~400 KB.

**Tests** — `make e2e` **7/7 green** (~21–23 s suite): golden path, curation
path, 404, 375px + mobile nav, dark mode, modal focus trap, tabs keyboard.
Exit-verified across 3 local runs (incl. a dirty-stack re-run) and re-verified
independently by the reviewer. Frontend vitest is now **70** (65 + the
reviewer's 5 `+error.test.ts` tests pinning the 404/500 branches of the fixed
`+error.svelte`, rendered via a `$app/state` stub plugin added to
`apps/web/vitest.config.ts`). Gates: `web-check` ✓ (svelte-check 0/0),
`web-test` 70/70 ✓, `lint` ✓, `audit` ✓ (cargo: pre-existing allowed chrono
warning; pnpm: clean incl. the new `@playwright/test`).

**Key files**: `apps/e2e/{package.json,playwright.config.ts,.gitignore}`,
`apps/e2e/tests/{golden-path,curation,ui-verification}.spec.ts` + `helpers.ts`
+ `global-setup.ts`, `scripts/e2e.sh`, `Makefile` (`e2e`, `e2e-browser`),
`.github/workflows/ci.yml` (`e2e` job), `.dockerignore`,
`apps/web/src/lib/components/StatementForm.svelte` +
`apps/web/src/routes/+error.svelte` (bug fixes),
`apps/web/src/routes/+error.test.ts` + `apps/web/vitest.config.ts` (reviewer's
404/500 unit tests), `docs/DEPLOY.md`, `README.md`.

**Verify by**:
```sh
make e2e            # full lifecycle: env → deploy-up → seed → Playwright → teardown
make e2e-browser    # (pre-install chromium; make e2e does it)
make web-check && make web-test && make lint && make audit
```

**Notes / gotchas**
- **Product bug #1 (fixed in-phase) — authoring form silently un-submittable
  with the default Weight** (release-blocking). `StatementForm`'s Weight input
  was `min="0.01" step="0.1"` with the form's own default `"1"`; HTML step
  validation only accepts `min + k·step`, so `"1"` is a step mismatch and the
  browser blocks the submit with **no error, no navigation, no request**
  (`form.checkValidity()` false — verified in a real browser). **Pre-existing
  since Phase 3** (the form's creation; `git log -S 'step="0.1"'` → 29dd3a6) —
  latent until a browser E2E exercised the real form (the smoke/API tests
  create statements via the API, where weight comes from the server's `DEFAULT
  1.0`); **not a Phase 14 regression**. Fixed `step="0.1" → "0.01"` (makes the
  default valid; matches the client rule 0 < weight ≤ 100 and the server's
  `DOUBLE PRECISION DEFAULT 1.0 CHECK (weight > 0)`). A full numeric-input
  sweep (all 6 `type="number"` inputs app-wide) found no other mismatches;
  documented-but-unchanged: Weight `min="0.01"` is marginally stricter than the
  client's `weight > 0` at the lower bound (pre-existing nuance, not a
  step-validity issue).
- **Product bug #2 (fixed in-phase) — custom 404 never showed "Page not
  found".** SvelteKit 3.5's client runtime (`src/runtime/components/root.svelte`)
  passes only `{data, form, params, error}` to route components — there is **no
  `status` prop** — so `+error.svelte`'s `status === 404` branch was dead and
  unknown routes rendered the generic "Something went wrong". Fixed to read
  `$page.status`/`$page.error` from `$app/state` (the 404 status was always
  there). Phase 14 verified this only structurally (index.html served + error
  page renders), never the status-aware branch in a browser — Phase 15 is the
  first real check and caught it. Pinned by the reviewer's 5 `+error.test.ts`
  unit tests.
- **Headless-shell rAF (harness, fixed)** — the bundled chromium headless-shell
  build produces **no animation frames** in some environments (sandboxed
  macOS/OrbStack: `requestAnimationFrame` never fires, even on `about:blank`),
  and every Playwright click waits for the target to be "stable" across two rAF
  ticks — so with the shell every click deadlocked to timeout. Pinned
  `channel: 'chromium'` (new-headless) in `playwright.config.ts`; it fires rAF
  in every environment tested.
- **Dedicated e2e admin + self-approve** — the suite seeds
  `e2e-admin@prepass.local` (throwaway password by default;
  `E2E_ADMIN_EMAIL`/`E2E_ADMIN_PASSWORD` overridable) so it never touches a
  "real" admin on a long-lived stack. The admin is used only to log in and
  promote a run-created author; the author then **self-approves** (the API does
  not exclude self-approval — matches the phase scope and exercises the
  role-change → Review-link → inbox → approve chain).
- **Isolation contract** — per-run unique identities (timestamp+random suffix →
  email/handle/slug/title/subtask payloads); `workers: 1`; assertions scoped to
  the run's unique title (lists are newest-first → page 1); no shared/global
  mutations. ≤2 registrations/run (throttle 5/email/hour, unique emails); 1
  statement + 1 submission per user.
- **make e2e teardown** — default tears the stack down (`deploy-down`, data
  persists in named volumes); `E2E_KEEP_STACK=1` keeps it. Failure artifacts:
  `apps/e2e/test-results/` (traces/screenshots) + `apps/e2e/playwright-report/`
  (`pnpm --dir apps/e2e report`).
- **CI first-run watch item** — the `e2e` CI job had not yet run on a fresh
  GitHub runner when this phase landed. Watch the first `e2e` job for: the
  chromium `--with-deps` system-lib install, the production stack build, and
  the suite against a cold stack (sandbox image pull on first submission).
  Local runs are exit-verified; CI is the remaining unknown.
- Local `migrations/0005+0006` were mode 600 on this machine (a local artifact
  — git tracks 100644), which broke the prod image build (`migrate` runs as uid
  1000); `chmod 644` applied locally, not a repo change.

### Phase 16 — Operational readiness — ✅ Done

**Scope**: storage abstraction, backups, deploy hardening — `packages/prepass-storage`
(trait Storage + LocalDriver) consumed by API + worker; `STORAGE_DRIVER` fail-fast;
backup/restore scripts + make targets + verified round-trip; proxy samples;
JWT-rotation procedure; resource-planning notes; storage-claim corrections.

**Done**
- **`packages/prepass-storage`** — `trait Storage { write_key, read_key }` (RPITIT +
  `Send`, no new deps) + `LocalDriver` (the old `apps/api/src/storage.rs` logic moved
  verbatim: key validation, atomic write-then-rename, layout, byte-identical error
  messages via `StorageError`); shared `resolve_key` + `validate_driver`. 12 unit
  tests (round-trip, validation edges, relative-root regression, tmp-debris, message
  identity pins).
- **API + worker consume it** — `AppState` holds `Arc<LocalDriver>`; upload writes via
  `state.storage.write_key`; worker `db::resolve_source_path` delegates to the shared
  key contract (path-helper route; std::fs read + error semantics unchanged). Both
  Dockerfiles COPY the new member. Behavior-identical: all 237 pre-existing tests
  green unmodified (259 total now).
- **`STORAGE_DRIVER`** — validated at config load in BOTH apps (only `local`; any
  other value panics: "only 'local' is implemented; S3-compatible driver is planned —
  see docs/DEPLOY.md"); wired into both .env.examples, compose passthroughs, DEPLOY
  config table; 3+3 config-validation tests.
- **Backups** — `scripts/backup.sh` + `make backup DEST=…`: pg_dump inside the compose
  postgres container + sources-volume tar via throwaway container (named volume, no
  host paths; digest-pinned postgres image as tar helper) → timestamped dump/tar/
  manifest (versions, row counts, sha256s); empty-artifact aborts. `scripts/restore.sh`
  + `make restore`: newest complete pair, manifest printed, NON-EMPTY warnings,
  explicit confirmation ALWAYS (type `prepass-prod` or `--yes`/`YES=1`; refuses
  non-TTY silent), stops writers → schema drop + replay → volume wipe + re-extract
  re-chowned to the API uid → restart (migrate forward-applies). DEPLOY.md §8: cron
  example, retention, **Redis queue state ephemeral** (lost jobs → reaper fails stuck
  submissions → users resubmit), fresh-stack procedure.
- **Round-trip verified** — `scripts/verify-backup-roundtrip.sh` + make target: real
  backup → throwaway-DB restore + temp extraction; counts + users-md5 + file list +
  marker + known-file sha256 all identical; trap cleanup (live data untouched).
  Executed twice (post-e2e + post-restore): 39/28/62/20/20/26/20/7/3/7 rows + 21
  files identical pre/post, then the restored stack re-verified.
- **Docs** — README/DEPLOY/PLAN §4 storage claims corrected ("local disk now;
  S3-compatible driver planned — abstraction in place"); DEPLOY §9 proxy samples
  (deploy/examples/caddy.Caddyfile + nginx.conf.example — complement the app's own
  headers; HSTS is the proxy's; client_max_body_size = upload cap), §10 JWT-secret
  rotation (all sessions invalid, no dual-secret yet, zero-downtime NOT claimed),
  §11 resource planning (concurrency × HARNESS_MEMORY_MAX_MB table, Go staging peak,
  PG/Redis + disk sizing). §8/§9 renumbered → §12/§13 (references checked).
- **Review-cycle fix (round 2)** — `restore.sh` now restarts `redis` + api + worker
  (neither api nor worker declares `depends_on: redis`; a restore from a fully-stopped
  stack previously left the worker crash-looping on the queue connection while printing
  "restore complete" — found by the reviewer executing the §8.5 DR path end-to-end;
  fixed + re-verified: worker connected (`waiting for judging jobs`), `/health/ready`
  `redis: ok`, `make smoke` 100%). `backup.sh` if-wraps its pipelines so a mid-pipe
  failure removes the partial artifact (pipefail would otherwise exit before the
  empty-check cleanup); restore's "complete backup" selection now requires all three
  artifacts (dump + tar + manifest). Reviewer pinned the worker key-contract deviations
  with `apps/worker/tests/resolve_source.rs` (4 tests).

**Key files**: `packages/prepass-storage/src/{lib,local}.rs`,
`apps/api/src/{storage,state,config}.rs` + `handlers/submissions.rs`,
`apps/worker/src/{db,config}.rs`, `apps/{api,worker}/tests/storage_driver.rs`,
`apps/worker/tests/resolve_source.rs` (reviewer),
`scripts/{backup,restore,verify-backup-roundtrip}.sh`, `Makefile`,
`deploy/{docker-compose.yml,.env.example,examples/}`, `docker/*.Dockerfile`,
`docs/DEPLOY.md`, `README.md`, `docs/PLAN.md`

**Verify by**:
```sh
make lint && make test        # 259 cargo tests green (237 pre-existing unmodified
                              # + 12 crate + 6 config-validation + 4 reviewer's resolve_source)
make web-check                # frontend untouched
make e2e                      # 7/7 — new images, real judging through the trait
make verify-backup-roundtrip  # fidelity proof (throwaway DB; live data untouched)
make audit                    # deps changed (lockfile: new member)
```

**Notes / gotchas**
- **Phase 5 tracker correction** — the Phase 5 entry's claim "Tests now cover both
  [absolute + relative STORAGE_DIR]" was inaccurate: the API tests used absolute
  temp-dir roots throughout. Real relative-`STORAGE_DIR` regression coverage landed
  with THIS phase's crate test (`prepass-storage`:
  `relative_dir_normalizes_against_the_cwd_once` — the Phase 5 bug where a relative
  root failed the in-root check and every upload 500'd). The worker-side raw-join
  semantics are pinned by the reviewer's `resolve_source.rs`.
- **The real restore run caught a bug**: `gunzip -c | tar -xzf -` double-decompresses
  (busybox tar "invalid magic"). Fixed in restore.sh (raw gzip file into the container)
  + the same pattern proactively fixed in the round-trip script. This is why the
  scripts were executed, not just written.
- **Worker rejection messages changed** ("source_file must be …" → "storage key must
  be …") and a leading `./` is no longer accepted by the worker's validator — both
  unobservable: stored keys are always API-generated canonical `submissions/<uuid>/
  source.<ext>`, and the deviations are now pinned by the reviewer's
  `apps/worker/tests/resolve_source.rs` (hardening, not a behavior change).
- **`STORAGE_DRIVER` is validated but not stored** in the configs — the only accepted
  value is the only implementation; storing it would have forced ~11 test-literal
  edits. The field returns when a second driver exists.
- **The trait is not `dyn`-compatible** (RPITIT + Send) — AppState holds the concrete
  LocalDriver; the S3 driver will introduce enum/boxed dispatch. Documented in-crate.
- **Restore chowns the volume to 1000:1000** — coupled to docker/api.Dockerfile's
  `useradd --uid 1000`; a root-owned volume would break future uploads. Commented.
- **backup.sh's TAR_IMAGE duplicates the compose postgres pin** (sync comment in all
  three scripts) — the alpine base's busybox tar/find/sha256sum are the tooling; no
  extra image is pulled.
- **Round-trip is NOT wired into CI** (deliberate: it needs a stack with data; the
  e2e/smoke jobs already own stack lifecycle) — make target + DEPLOY.md §8.4 document
  it; wire into CI as a follow-up if desired.
- Restore of an older dump forward-applies newer migrations on restart (linear,
  additive); full point-in-time rollback = redeploy the matching commit (DEPLOY §12).

### Phase 17 — Statement integrity & edit policy — ✅ Done

**Scope**: edits never destroy history or void curation — `subtasks.is_current` +
partial unique index (migration 0007; forward-looking `statements.closed_by/
closed_at/closed_reason` for Phase 18); supersede-instead-of-delete on edit
(fixes the `ON DELETE CASCADE` judge-history wipe); all subtask reads filter
`is_current` (API list/detail/author view/curation payload; worker
`load_submission` + `check.rs`); 409 while curation pending (edit + delete);
demote-on-edit for curated+approved; `io_mode='both'` rejected at authoring
(400); delete requires draft AND zero submissions; frontend edit-policy
notices; submissions tests on a dedicated Redis queue.

**Done**
- **Migration 0007 (additive)** — `subtasks.is_current BOOLEAN NOT NULL DEFAULT
  TRUE` + explicit backfill; 0001's `subtasks_statement_id_position_uniq`
  dropped → partial unique index `subtasks_statement_id_position_current_uniq
  …(statement_id, position) WHERE is_current` (superseded rows may reuse
  positions; the current set may not); `statements.closed_by/closed_at/
  closed_reason` nullable + inert until Phase 18. Proven fresh AND on data:
  staged 0001–0006 → insert rows → apply 0007 (`schema.rs`); dev volume
  (`make db-migrate` → 7 recorded); prod volume upgraded over live rows
  (reviewer verified independently: 37 statements / 82 subtasks all backfilled
  / 27 submissions / 35 subtask_results, `_sqlx_migrations` v7, then e2e 7/7
  against the upgraded stack).
- **Supersede-instead-of-delete** — `PUT /api/author/statements/{slug}` marks
  the current subtasks `is_current = FALSE` and inserts the fresh set
  (positions restart at 0) in ONE transaction (statement UPDATE + demote +
  supersede + inserts; commit at the end). Superseded rows survive →
  `subtask_results`/`judge_runs` keep their FKs — old submissions' results
  stay intact WITH their positions. Supersede-before-insert is required by
  the partial index (commented; lockstep comment ↔ `edit_preservation.rs`).
  The results-position join (`RESULT_SELECT`) deliberately does NOT filter
  `is_current` (commented) — old results keep their positions.
- **Read filtering** — `hidden_subtask_count` (SUMMARY_SELECT), SUBTASK_SELECT
  (author view + curation review payload via `author_view_by_id`), public
  example (`get_statement`), results-page example preview
  (`load_example_preview`); worker `load_subtask_records` (covers judging via
  `load_submission` + curation auto-check via `load_check_statement`/
  `check.rs`). **Judge-time semantics**: the worker loads subtasks when the job
  RUNS — a submission queued before an edit judges the post-edit subtasks;
  persisted old results keep their original subtask rows/positions (documented
  in `db.rs` + `check.rs` headers, pinned by `edit_preservation.rs`).
- **Pending lock** — edit AND delete while `curation_status='pending'` → 409
  "curation in progress — wait for the decision or reject to edit/delete";
  approve/reject flows untouched (Phase 6 suite green, 19 tests).
- **Demote-on-edit** — curated+approved → user_uploaded/none in the same
  transaction (badge/tab/disclaimer derive from these fields and follow);
  user_uploaded keeps state (rejected stays rejected); drafts untouched.
- **both-400** — statement-level AND per-subtask `io_mode='both'` rejected at
  create+update (400 "io_mode 'both' is not supported"); the old permissive
  `Both` validation branch replaced by a defensive error; the enum value stays
  in the DB for legacy rows (additive-only). Frontend select drops 'both'
  ('files' stays listed-but-disabled until Phase 21).
- **Delete rule** — draft AND zero submissions AND not-pending; owner-only
  authz unchanged. Messages: "only draft statements can be deleted" /
  "statements with submissions cannot be deleted" / "curation in progress — …".
- **Frontend** — edit page: pending-lock Alert + `locked` prop disables
  StatementForm (button "Locked — curation in progress"); demote warning Alert
  (warning tone) on curated+approved; Delete disabled-with-reason while
  pending, other API errors surfaced via the error Alert (author-list page
  already surfaces them). Kit Alert/Badge + tokens, both themes, Phase 14
  migration intact.
- **Dedicated test queue** — the submissions API tests (real enqueues) ran on
  the SHARED dev queue `prepass:judge` (a running dev worker eats test jobs;
  `lrange` assertions observe other runs' state). Now a per-harness unique key
  `prepass:judge:test-submissions-<uuid>` (exposed as `h.redis_queue`;
  assertions updated) — mirrors the curation tests' `prepass:judge:test` and
  the worker tests' `unique_queue_key`. Empty Redis keys self-expire; no
  cleanup needed.
- **Tests** — `apps/worker/tests/edit_preservation.rs` (real Docker judging,
  `make test-judging` suite): submit → judge 100 → supersede (the handler's
  exact SQL) → old results intact (row/verdict/score/position/aggregate/status
  unchanged, still referencing the superseded subtask id) → new submission
  with the old source scores 0 (wrong_answer vs the new subtask) → new source
  scores 100. API tests: demote, draft/rejected-keeps-state, pending lock
  (edit+delete, subtasks untouched by the rejected edit, unlock after the
  decision), both-400 (create+update+override), delete rule, is_current
  filtering across public detail / author view / browse hidden-count /
  curation review payload, migration-on-data (staged), and the reviewer's
  `failed_edit_rolls_back_the_supersede_and_inserts` (partial-unique violation
  mid-insert-loop → the whole transaction unwinds; the original current set
  survives byte-identical). statements suite: 38 tests.

**Key files**: `migrations/0007_statement_integrity.sql`,
`apps/api/src/handlers/{statements,submissions}.rs`,
`apps/api/src/validation.rs`, `apps/worker/src/{db,check,runner}.rs`,
`apps/web/src/lib/components/StatementForm.svelte`,
`apps/web/src/routes/author/statements/[slug]/edit/+page.svelte`,
`apps/api/tests/{statements,schema,submissions}.rs`,
`apps/worker/tests/edit_preservation.rs`, `docs/PLAN.md` §2

**Verify by**:
```sh
make lint && make test       # cargo suites green (statements 38, schema 8,
                             # submissions 13, curation 19 unchanged)
make test-judging            # sandbox suite + edit_preservation (real judging:
                             # old results intact with positions; new
                             # submissions judge the new subtasks)
make web-check && make web-test
make e2e                     # 7/7 — golden + curation paths survive the
                             # edit-path changes (0007 applied on the live
                             # prod volume over existing data)
make smoke                   # register → statement → publish → upload → 100%
```

**Notes / gotchas**
- **Demote rule matrix** (on edit): (curated, approved) → (user_uploaded,
  none); (user_uploaded, none|rejected) → unchanged; (curated, pending) →
  unreachable (the 409 lock fires first); any draft → curation fields
  untouched (drafts cannot be curated+approved — curation requires published;
  revisit if Phase 18 unpublish creates that state). The rule is
  content-based (an edit invalidates the attestation), not status-based.
- **Pending-lock scope**: edit + delete. On delete the draft check fires first
  for published statements (pending ⇒ published today), so the pending
  delete-lock is exercised via draft+pending (direct SQL in the test) — the
  state Phase 18 unpublish will make reachable; the guard exists now.
- **Transactional edit is all-or-nothing** (reviewer analysis): supersede +
  inserts run in one `sqlx::Transaction`; any pre-commit error propagates with
  `?` and the dropped transaction rolls back (sqlx-core 0.8) — a half-
  superseded statement (old rows marked, no current rows) is impossible. Pinned
  by `failed_edit_rolls_back_the_supersede_and_inserts`. The pending-lock
  pre-check mirrors the publish handler's style (no in-tx guard; the race
  window cannot corrupt data — the auto-check reads current subtasks at check
  time).
- **Judge-time semantics**: the worker judges the subtasks current at job run
  time (db.rs/check.rs comments + the edit_preservation test). The pending
  lock keeps the reviewed version and the checked version identical during
  curation.
- **Lockstep**: `update_my_statement`'s supersede/insert SQL is mirrored by
  `apps/worker/tests/edit_preservation.rs` — both sides carry pointer comments;
  handler changes must be mirrored there.
- **Legacy `io_mode='both'` rows**: the enum value is kept (additive-only);
  editing such a statement 400s until the author switches mode — the UI no
  longer offers 'both'. The worker's defensive `Both` branch fails the run
  with a clear verdict (comment refreshed — authoring rejects 'both' since
  Phase 17).
- **File modes matter for the Docker build**: 0007 initially landed mode 600 —
  the prod image's migrate bin panicked "Permission denied" (the Dockerfile
  COPYs migrations for non-root uid 1000). Fixed to 644 before the phase
  commit; e2e re-run green. Check modes on new files.
- **`subtasks_statement_id_idx` kept** (position-agnostic); audited 0001–0006 —
  nothing else assumed one row per position.
- **Submissions-test queues are unique per harness** — leftover keys self-
  expire (Redis drops empty lists).

### Phase 18 — Moderation & statement lifecycle — ✅ Done

**Scope**: full lifecycle (draft → published → closed) with takedown tools —
author unpublish lever (curation untouched), admin+moderator statement
tooling (searchable list, close/reopen + audit events), closed visibility
rules (browse/detail/submissions/reference-solutions), curation interplay
(approve 409s on unpublished/closed + review banners; reject stays open),
frontend surfaces (author status chips + unpublish, admin "Statements" tab,
results/detail/curation closed banners), e2e lifecycle spec.

**Done**
- **Closed representation (design decision)** — closed = `closed_at IS NOT
  NULL` (migration 0007's planted columns); a closed statement KEEPS
  `status='published'` (it was published when closed). NO new enum value,
  NO migration. The unused `statement_status.closed` enum value stays
  (additive-only). Admin list `?status=`: `published` = published AND open,
  `closed` = closed_at IS NOT NULL (cuts across the status column).
- **Unpublish** — `POST /api/author/statements/{slug}/unpublish` (owner;
  404 non-owners per the existence-hiding convention): published → draft,
  **curation untouched** (pending requests survive; curated+approved keeps
  its fields); 409 when already draft or closed. Publish doubles as
  republish (draft → published; verified) and now answers a clear 409 for
  closed statements ("a moderator must reopen it…") instead of the
  misleading "already published".
- **Admin/moderator tooling** (`handlers/admin.rs`; admin + moderator;
  plain user 403, curator 403 — tested):
  `GET /api/admin/statements?q=&status=&page=&per_page=` (paginated; `q` =
  title ILIKE with `\`/`%`/`_` escaped + `ESCAPE '\'`; newest-first; DTO:
  id/slug/title/status/category/curation/author/closed fields/submission
  count), `POST …/{id}/close` (reason required, trimmed, ≤500 chars; sets
  closed_by/closed_at/closed_reason; audit `statement_closed`
  `{reason}`; 409 already closed), `POST …/{id}/reopen` (clears the fields;
  audit `statement_reopened` `{closed_reason}`; 409 not closed).
- **Visibility** — browse excludes closed; public detail: closed → 404 for
  everyone except the owner (best-effort auth — new
  `AuthUser::optional_from_headers`; owner gets the detail with
  closed_at/closed_reason); new submissions → 409 "statement is closed"
  (before upload parsing; drafts still 404); reference-solution endpoint
  excludes closed; owner results access intact (endpoint unchanged +
  closed fields on `SubmissionStatementRef` → results-page banner).
- **Curation interplay** — approve pre-checks the statement lifecycle:
  unpublished → 409 "statement is unpublished — the author must republish
  it…"; closed → 409 "statement is closed…"; the guarded UPDATE stays as
  the race backstop (extended with `closed_at IS NULL`). **Reject is
  deliberately NOT blocked** on unpublished/closed (feedback loop, never a
  public act) — the reject guard's `status='published'` condition was
  removed (it previously 409'd rejects on unpublished statements). Curation
  SUBMIT rejects closed statements (409) — reviewers must never see a
  closed statement. Review page: closed/unpublished banners + Approve
  disabled in those states; CurationPanel shows a closed notice.
- **Frontend** — author list: status chips (draft/published/**closed** —
  closed_at-based, warning tone) + Unpublish (published-only, confirm) +
  closed note; admin page: new **Statements** section (search + status
  filter + kit Table + Close-via-Modal-with-required-reason + Reopen +
  pagination; moderator+admin; audit labels/details wired into Recent
  activity); results page: closed banner (warning Alert) + "Submit again"
  hidden; statement detail: Closed badge + banner, submit/reference hidden;
  edit page: closed badge + banner. Kit components + existing tokens, both
  themes, Phase 13/14 patterns intact. No new deps.
- **Moderator admin-page lockout fix** (scope-adjacent) — `loadAll` called
  the admin-only audit-events endpoint for moderators → 403 →
  `unauthorized=true` → moderators were locked out of the WHOLE admin page
  (latent since Phase 10; never exercised — e2e only uses curators/admins).
  Audit now loads admin-only; the Recent activity section is admin-only.
  Required because the Statements tab is moderator-gated.
- **Phase 17 demote matrix — confirmed, no rule change**: the demote rule
  is content-based, so editing the draft+curated+approved state that
  unpublish creates still demotes to user_uploaded/none (the edit
  invalidates the attestation). Pinned by
  `edit_still_demotes_the_draft_curated_approved_state_created_by_unpublish`.
- **Tests** — `tests/moderation.rs` (**25**: 22 in-phase + 3 reviewer-added
  — guard-order pin, close-on-draft round-trip, best-effort-auth
  fail-closed): authz matrix (moderator list/close/reopen OK; plain user
  403 ×3; curator 403 ×3; owner unpublish OK; non-owner 404); unpublish
  (curation-untouched ×2, republish + browse restore, 409s); close/reopen
  (fields + audit rows + reason validation + 409s/404s); visibility
  (browse, detail owner-only, submission 409 + no row, results access +
  stranger 404, reference-solution); curation (approve-unpublished 409 →
  works after republish, approve-closed 409, reject-works, submit-closed
  409); admin list (escaped ILIKE, filters, pagination); demote revisit.
  API suite 180, workspace **294**, 0 failed.
- **E2E** — `tests/lifecycle.spec.ts`: register → author → publish →
  browse → unpublish (confirm dialog) → chip flips → vanishes from browse
  → republish → back → still submittable (real upload judged to scored).
  Lean (4 s) + isolated (`lifecycleIdentity`). `make e2e` **8/8**.

**Key files**: `apps/api/src/handlers/{statements,admin,curation,submissions}.rs`,
`apps/api/src/{models,audit,lib}.rs`, `apps/api/src/auth/mod.rs`,
`apps/api/tests/moderation.rs`, `apps/web/src/routes/admin/+page.svelte`,
`apps/web/src/routes/author/statements/+page.svelte`,
`apps/web/src/routes/{statements/[slug],submissions/[id],curation/[id]}/+page.svelte`,
`apps/web/src/routes/author/statements/[slug]/edit/+page.svelte`,
`apps/web/src/lib/{types.ts,components/CurationPanel.svelte}`,
`apps/e2e/tests/{lifecycle.spec.ts,helpers.ts}`

**Verify by**:
```sh
make lint && make test          # 294 cargo tests (moderation 25)
make web-check && make web-test # svelte-check 0/0 + build; 70 vitest
make e2e                        # 8/8 incl. the lifecycle spec
make smoke                      # register → publish → upload → 100%
cargo test -p prepass-api --test moderation   # the phase suite alone
```

**Notes / gotchas**
- **Closed is orthogonal to `status`** — every closed-aware query must
  check `closed_at`, not `status='closed'` (the enum value is unused). The
  publish handler's `StatementStatus::Closed` branch is a defensive
  legacy-row guard only.
- **Non-owner unpublish is 404, not 403** — deliberate: existence-hiding is
  the convention on every author endpoint (Phase 3 pins it). A 403 would
  leak existence.
- **Reject-on-unpublished/closed is allowed by design** (approval is the
  state-changing act and is guarded; rejection returns feedback). If a
  future phase wants reject blocked on closed statements, it's a guard
  addition in `reject_curation_request` + a test flip.
- **The admin-page moderator lockout was a real latent bug** (Phase 10
  regression): moderators got `unauthorized=true` from the audit 403. Fixed
  here because the Statements tab is moderator-gated; the Recent activity
  section is now admin-only (matching the endpoint's authz).
- **Close works on any status** (drafts included — the close fields are
  status-independent; the reviewer's round-trip test pins it); reopen
  restores the prior state exactly. Editing a closed statement remains
  allowed (close is a visibility control, not an ownership transfer) —
  revisit if moderation ever needs edit locks.
- **Public-detail owner view uses best-effort auth**
  (`AuthUser::optional_from_headers` — missing/invalid/stale tokens are
  simply anonymous, and the reviewer's fail-closed test pins that a closed
  statement never leaks to a non-owner): the first public endpoint that
  refines its response by caller identity. Keep it best-effort only — never
  let it 401 a public page.
- **Close reason cap is 500 chars** (`MAX_CLOSE_REASON_LEN`); the reason is
  trimmed, stored, shown in the admin table and recorded in the audit event.
- **The e2e lifecycle spec asserts a real judged score** (120 s budget) —
  "still submittable" means accepted AND judgeable; the python sandbox
  image is warm by then (curation/golden specs run first).
- **Admin list ordering is `created_at DESC`** (consistent with every other
  list) — if moderation ever wants "recently closed first", it's an ORDER BY
  change, not a contract change.
- **Phase 19 handoff (reviewer)** — the lifecycle fields (`status`,
  `closed_*`) are NOT revision-snapshotted, and unpublish/close/reopen
  create NO revisions (close/reopen are audited; unpublish is not —
  consistent with publish never having been audited). Consequence: an edit
  made while a statement is closed persists through a reopen, and Phase 19
  diffs will show it. **State this explicitly in Phase 19's design so a
  lifecycle transition never lands in a content diff.**
- **Deferred cosmetic items (reviewer)** — (1) curation inbox rows carry no
  closed/unpublished indication (the spec only required the review-page
  banner); (2) the e2e lifecycle spec's page-1 browse assumption (a run
  creates few statements, so page-1 presence/absence is decisive) — revisit
  if Phase 22 reshapes browse pagination.

### Phase 19 — Revision history & diffs — ✅ Done

**Scope**: every edit recorded and reviewable (roadmap 3) —
`statement_revisions` table + creation-baseline backfill (migration 0008);
snapshot written atomically with every edit (inside the Phase 17 supersede
transaction) and at CREATE (revision 1 = initial state); revision list/detail
API (author/curator-gated) with server-computed change summaries (structured
markdown diff + subtask field-level changes + reference-solution diffs);
curation requests pinned to the reviewed revision with a "changed since last
review" indicator; author revision-history viewer + curator diff view; e2e
lifecycle extension.

**Done**
- **Migration 0008 (additive)** — `statement_revisions` (statement_id FK
  CASCADE indexed, revision_no per-statement sequence UNIQUE per
  (statement_id, revision_no), author_id FK RESTRICT, snapshot jsonb NOT
  NULL, created_at; append-only — no updated_at trigger) + backfill of every
  pre-existing statement as revision 1 (CURRENT content only — superseded
  rows excluded; author = statement author, the only available proxy).
  `curation_requests.revision_no` nullable, **no FK by design** (the pin is
  a revision number within the request's own statement; revisions die only
  via statement cascade, which removes the request too). **No lifecycle
  fields in snapshots** (Phase 18 handoff, stated explicitly per its
  requirement): revisions record CONTENT only; unpublish/close/reopen create
  NO revisions; an edit-while-closed persists through a reopen and shows in
  the diffs. Proven fresh AND on data (staged 0001–0007 → rows → 0008 in
  `schema.rs`; prod volume upgraded over live data during e2e: 56 revisions
  / 55 statements, 1 pinned + 12 legacy-NULL requests).
- **Creation baseline (decision: YES)** — `POST /api/statements` writes
  revision 1 in the create transaction; every edit appends MAX+1 in the SAME
  transaction (atomic with the edit — a failed edit rolls the revision back;
  unique index = race backstop → clear 409). "Every statement has ≥ 1
  revision" holds uniformly; the first edit is diffable without degradation.
  "Every edit creates a revision" still holds (edits append 2, 3, …).
- **Revision API** — `GET /api/author/statements/{slug}/revisions` (plain
  array, newest-first — revision counts are small, no pagination; per-row
  server-computed headline, `null` for revision 1; a NO-OP save still
  records a revision and its empty computed headline degrades to the
  explicit "No content changes" label — never a blank row) and
  `GET .../revisions/{n}` (snapshot + change summary vs the previous
  revision, or vs any earlier one with `?from={m}` — the curation page's
  "what moved since the reviewed version" across multi-edit drift; invalid
  from → 400, unknown revision → 404). Authz (existence-hiding): owner;
  curator/admin AND the statement has ≥ 1 curation request (reviewer scope;
  moderators deliberately excluded — the exposure class is hidden-subtask
  data); everyone else 404, anonymous 401.
- **Change-summary engine (`apps/api/src/revisions.rs`)** — `similar` 3.2.1
  (dep added; `make audit` clean — similar/bstr carry no advisories) for the
  line diff; lines compared newline-free (appending a line does not mark
  the previous last line as changed); STRUCTURED output
  (`DiffLine {kind: added|removed|unchanged, text}` — never rendered HTML);
  subtasks matched BY POSITION (Phase 17 restarts positions at 0 on every
  edit, so position is the stable index; content matching rejected —
  content is exactly what the diff measures); reference solutions paired BY
  LANGUAGE (first occurrence per language — they carry no stable id);
  per-field old → new for kept subtasks; headline ("1 statement field
  changed, 1 subtask added"). 7 unit tests.
- **Curation pinning** — submit-for-curation pins `revision_no` = the
  statement's current revision (in the request-insert transaction); the
  `CurationRequest` DTO carries `revision_no` (nullable) /
  `current_revision_no` (always ≥ 1) / `has_newer_revisions` on EVERY request
  endpoint (submit response, author list, curator inbox, review payload,
  approve/reject responses). Indicator = `pinned.is_some_and(current >
  pinned)` → **legacy NULL pins show NO indicator** (documented + tested).
  Reachable via post-reject edits (pending edits are locked by the Phase 17
  pending lock — the indicator covers post-decision edits) and post-approval
  edits (which demote the statement).
- **Frontend** — `types.ts` in sync (revision DTOs + CurationRequest
  fields). `RevisionDiffView` (kit + tokens, both themes; RENDERING
  DECISION: diff-rendered view — added/removed/unchanged lines as escaped
  text, NO `{@html}`/sanitization surface — chosen over Markdown-rendered
  old/new: one view shows exactly what moved) + `RevisionHistory` (edit
  page: list — no/date/author/headline — + lazy per-revision detail expand;
  refreshes via the new StatementForm `onSaved` callback). Curation review
  page: "Changed since this review" Alert (reviewed rev N → current rev M) +
  "View what changed" → cumulative pinned→current diff inline. CurationPanel
  note on decided requests with newer revisions. No redesigns; Phase
  13/14/17/18 patterns intact.
- **Tests** — `tests/revisions.rs` (**13**: baseline revision; sequential
  numbering + headlines incl. the no-op "No content changes" case; md-diff
  structure; subtask modified/added/removed + field old→new;
  reference-solution changed/removed; full authz matrix (owner +
  curator-of-record OK; stranger / non-reviewer curator / moderator 404;
  anonymous 401); pin → reject → edit → indicator true → resubmit pins the
  new revision; legacy NULL pin ⇒ no indicator; snapshot content (hidden
  data present, lifecycle + `hidden` keys absent); public endpoints never
  serve snapshots; edit-while-closed creates a revision while
  close/reopen/unpublish create none; `?from=` cumulative diff + invalid
  400s) + **2 schema tests** (`migration_0008_backfills_existing_statements`
  — staged-on-data backfill, superseded rows excluded, snapshot key set,
  enum labels; **reviewer addition**:
  `migration_0008_backfilled_snapshot_deserializes_into_the_rust_dto` — the
  SQL-built snapshot deserializes into the Rust `RevisionSnapshot` on the
  widest possible content, the true SQL↔Rust contract pin that protects
  every backfilled statement's revision list/detail from a key rename) +
  **7 unit tests** (diff structure/edge cases, position matching, language
  pairing, headline, empty-summary). API suite 180 → **202**, workspace
  294 → **316** (22 new: 13 + 2 + 7), 0 failed.
- **E2E** — lifecycle spec extended (cheap + valuable): edit after
  republish → revision history shows 2 revisions → expand → "1 statement
  field changed" + title old → new → still submittable to scored.
  `make e2e` **8/8**.

**Key files**: `migrations/0008_revisions.sql`,
`apps/api/src/{revisions,models,lib}.rs`,
`apps/api/src/handlers/{revisions,statements,curation}.rs`,
`apps/api/tests/{revisions,schema}.rs`,
`apps/web/src/lib/components/{RevisionDiffView,RevisionHistory,StatementForm,CurationPanel}.svelte`,
`apps/web/src/routes/author/statements/[slug]/edit/+page.svelte`,
`apps/web/src/routes/curation/[id]/+page.svelte`, `apps/web/src/lib/types.ts`,
`apps/e2e/tests/lifecycle.spec.ts`

**Verify by**:
```sh
make lint && make test          # 316 cargo tests (revisions 13, schema 10)
make web-check && make web-test # svelte-check 0/0 + build; 70 vitest
make e2e                        # 8/8 incl. the lifecycle revision step
make audit                      # similar 3.2.1 + bstr clean
cargo test -p prepass-api --test revisions   # the phase suite alone
```

**Notes / gotchas**
- **Lifecycle fields are NOT snapshotted** (Phase 18 handoff, stated
  explicitly per its requirement): no status/category/curation_status/
  closed_* in `snapshot`; unpublish/close/reopen create NO revisions; an
  edit made while closed persists through a reopen and shows up in content
  diffs. A lifecycle transition must never land in a content diff. `hidden`
  is not snapshotted either (derived: hidden = NOT is_example, a DB
  constraint).
- **Hidden-data rule**: snapshots contain hidden-subtask inputs/expected
  outputs — revision endpoints are author/curator-gated ONLY (same exposure
  class as the curation review payload); no public endpoint reads the table
  (pinned by test). Moderators are deliberately NOT in the reviewer set.
- **`?from=` extension** (beyond the base spec): the detail endpoint diffs
  against ANY earlier revision — the curation "changed since last review"
  needs pinned→current across multi-edit drift. Default stays
  previous-revision. Invalid from → 400.
- **Position-matching noise** (accepted heuristic): a subtask whose content
  MOVES between positions shows as cascading "modified" entries (old position
  vs new content), not a "moved" — position is the only stable index (Phase
  17 restarts positions per edit). A future content-hash matching pass could
  refine this; the diff remains correct, just noisier under reordering.
- **Reference-solution pairing is by language** (first occurrence per
  language) — solutions carry no stable id; the auto-check contract runs one
  statement language in practice. Same-language multi-solution lists pair
  first-to-first.
- **Snapshot size**: bounded by validation (statement_md ≤ 200 KiB; files ≤
  256 KiB/subtask ≤ 100 subtasks) — pathological statements could make
  revisions large; realistic statements are far smaller. Superseded subtask
  rows already retain the same data (Phase 17), so the worst case ~doubles
  that table's storage.
- **Legacy `revision_no IS NULL` requests show NO indicator** (deliberate —
  no pin to compare against); `current_revision_no` is still exposed (always
  ≥ 1 under the backfill invariant).
- **File modes matter**: 0008 + all new sources landed 644 (Phase 17 gotcha).
- **Phase 20 handoff** — (1) the quality panel (validation + lint +
  reference timings + revision diff) can reuse `RevisionDiffView` + the
  `?from=` diff directly; (2) multi-reference-solution authoring (0..5)
  makes the language pairing worth revisiting (first-to-first may mis-pair
  same-language edits); (3) the no-op-save "No content changes" headline is
  the pattern for any future "recorded but unchanged" event.

### Phase 20 — Statement validation, quality lint & reference solutions — ✅ Done

**Scope**: authors validate statements before curation (roadmap 2) — on-demand
validation reusing the auto-check pipeline (reference solutions vs ALL
subtasks, no curation request); `statement_validations` (migration 0009) +
author polling UI; quality lint (server + client mirror) blocking
publish/curation-submit; 0..5 reference-solution authoring UI; content-aware
revision pairing (the Phase 19 handoff).

**Done**
- **Migration 0009 (additive)** — `statement_validations` (statement_id FK
  CASCADE; `status` = Postgres enum `statement_validation_status`
  running/passed/failed/error — the repo's typed-status convention;
  `passed` NULL while running / false on error — terminal and negative;
  `detail` + `per_subtask` jsonb; requested_by FK RESTRICT;
  created_at/completed_at). Partial unique index `(statement_id) WHERE
  status='running'` — one running validation per statement (the API 409
  pre-check + the race backstop); composite `(statement_id, created_at
  DESC)` index — the "latest per statement" polling pattern; seeds
  `statement_validate_per_user_hour` (10). Proven staged-on-data (0001–0008
  → rows → 0009: enum labels, index, constraint rejection, cascade) AND a
  SQL↔Rust contract pin (the worker-shaped jsonb decodes into the API DTOs
  — `schema.rs`).
- **On-demand validation** — `POST /api/author/statements/{slug}/validate`
  (owner; ≥1 reference solution or 400; 409 while one is running;
  rate-limited — every validation is sandbox work, the Phase 6
  curation-submit rationale; the row is created in `running` BEFORE the
  enqueue and rolled back on enqueue failure → 503, the curation-submit
  rollback pattern). `GET .../validation` — the LATEST row (the polling
  endpoint; owner-only; 404 when never run). Same Redis queue, additive
  `job_type` discriminator: the validation payload carries BOTH ids —
  `validate_statement_id` + `validate_row_id` (the row the job
  finalizes). **Finalize-own-row** (review fix): a requeued/recovered job
  (recovery preserves the payload + attempt) finalizes ITS OWN row — even
  if the startup reaper errored it first (error → real-results overwrite;
  a worker crash mid-validation no longer loses the run) — and a stale job
  can never clobber the author's NEWER row. Both ids are REQUIRED on the
  validation shape (no compat fallback — validation jobs are brand-new this
  phase; a half-shaped payload is Malformed → discard, consistent with the
  dispatch matrix). Submission/curation payloads are byte-identical; legacy
  payloads (no `job_type`) default to the id-field meaning (new worker +
  old jobs work); the worker's `JobPayload::dispatch` is the full matrix
  (unknown/mismatched combinations → discard + ack).
- **Worker pipeline** — reuses `check.rs` (`run_reference_solutions`):
  every solution vs ALL subtasks (**the example included** — the spec is
  explicit), per-subtask reference timings + verdicts + `exceeds_time_target`
  (recorded even on `correct` — the time curve is a score curve, not a
  fairness failure; Phase 6 semantics kept), `time_target_ms` recorded per
  subtask AT VALIDATION TIME (self-contained — correct even if the
  statement is edited later). The row: running → passed/failed; the queue's
  failure paths (exhausted attempts, lost job) drive `error` + reason — a
  lost validation job fails the row, never crashes, never stays `running`.
  Phase 11 classification kept (transient → requeue, type + both ids
  preserved; exhausted → row fails naming the attempts). The Phase 8 reaper
  extended to the queue-unaccounted class (validation rows stuck `running`
  at worker start → failed with reason — the polling UI never waits on a
  job that will never come). Staging dirs are keyed by the validation ROW
  (unique per run — a re-validation restarts at attempt 1 on a fresh row, so
  a crashed attempt's leftover files are never inherited); container names
  stay seeded by the STATEMENT id (deterministic per statement — the Phase
  11 orphan-container cleanup survives across validations).
- **Validation UI** — `ValidationPanel` on the edit page (kit Card/Alert/
  Badge/Button/Table + tokens, both themes): the "Validate" button
  (disabled while running / no solutions / busy) → POST → bounded 1.5 s
  polling of the status endpoint → status badge, passed/failed/error
  alerts, the **failure detail** (which subtask, which solution, verdict,
  reason — from `detail.failures`), and the **per-subtask reference-timings
  table** (timing vs `time_target_ms`; the **"over target" warning badge +
  summary alert even when the check passes**). `StatementForm.onSaved` now
  carries the updated statement — the sibling panels stop rendering stale
  state after a save (and the header badges follow demote-on-edit without a
  reload).
- **Quality lint (server + client)** — `apps/api/src/lint.rs`: pure engine
  + DB loader. Checks: limits coherence (target ≤ limit, positive limits,
  ≤ harness memory max, weight bounds, exactly-one example), files-mode
  shape (payload present/non-empty, path rules via the SHARED
  `validation::file_path_violation` predicate — no drift, ≤16 files, ≤64
  KiB/file, ≤256 KiB/side, comparison restriction, text-in-files /
  files-in-stdin cross-checks), reference-language match, duplicate-title,
  md bounds (centralized `MAX_MD_LEN`), reference-solution checks (≤5,
  missing source, duplicate warning, no-solutions warning).
  `GET /api/author/statements/{slug}/lint` (owner) returns
  `{findings:[{severity,code,message,subtask_position?}]}`. **Errors block
  publish + curation-submit** (400 `lint_failed` + a top-level `findings`
  array — additive to the unchanged `error` envelope; the client's
  `ApiError.findings` parses them, and the edit page + CurationPanel render
  them); **warnings pass** (the documented split: errors are shapes that
  break the statement, warnings are quality signals). The blocking runs sit
  immediately before the state change (publish: inside the Draft arm;
  curation-submit: after the business rules, before the request row).
  Client mirror `#lib/lint.ts` — the same codes/bounds for instant feedback
  in StatementForm (errors block the save — the mirrored rules use the same
  data + bounds, so a client error is a server 400; warnings inform) + 25
  vitest tests. The one rule the client cannot mirror is `duplicate_title`
  (needs the DB — documented).
- **Multi-solution authoring (0..5)** — the StatementForm reference-solutions
  section is add/remove ROWS (language + source), prefilled on edit from
  the existing API shape (which already stored 0..5 — the UI showed one);
  new rows default to the statement language. **Duplicates are allowed**
  (documented rule — solutions carry no identity; the
  `duplicate_reference_solution` lint warning + the content-aware pairing
  cover the copy-paste-slip case).
- **Pairing fix (the Phase 19 handoff)** — `diff_reference_solutions` is
  now CONTENT-AWARE: pass 1 pairs verbatim-identical (language + source)
  solutions as unchanged, pass 2 pairs the remainder by language (first
  occurrence). Old=[A,B] → new=[B] now correctly reports "removed A, B
  unchanged" (the first-occurrence-per-language heuristic reported "changed
  A→B + removed B"); reorders and edit-in-place no longer mis-pair
  same-language duplicates. Stable solution identity (an id column) was
  rejected — it needs a model + migration change, and content pairing fixes
  the mis-pairing cases without one.
- **Auto-check parity** — the curation auto-check has run ALL reference
  solutions since Phase 6; validation reuses the SAME
  `run_reference_solutions` pipeline (pinned by a two-solution × two-
  subtask worker test); the revision diff consumes the same
  `reference_solutions` list from snapshots. All three agree on the list
  and on "every solution runs in the statement's language pipeline" (the
  lint rule guarantees the two never disagree).
- **Tests** — API `validation.rs` **18** (authz owner-only ×3 endpoints,
  400-no-solutions, 409-while-running, running→completed polling incl. the
  typed jsonb decode + the BOTH-ids queue-payload assertion, error-status
  reason, rollback-on-503, rate-limit 429, lint endpoint findings/warnings/
  authz, publish gate blocked-by-errors + passes-with-warnings,
  curation-submit gate duplicate-title + files-shape, 0..5 authoring +
  prefill + duplicates-allowed); worker `statement_validation.rs` **6**
  (real judging: timings + ALL-solutions + example-included, failed +
  structured detail, over-target warning, lost-job failure paths, recovery
  type-preserving + exhausted-fails-row, **the finalize-own-row
  reaper-error overwrite**); lint unit 10 + JobPayload dispatch matrix 4 +
  check.rs validation-builder unit 2 + revision pairing unit 1 + schema 0009
  2; vitest +25 (95 total). Updated: admin.rs (the 4 seeded rate-limit
  keys), moderation.rs/statements.rs (unique titles — the duplicate-title
  gate blocks publishing a second same-title statement; the slug-dedupe
  test keeps one shared body), e2e helper (the multi-row ref-solution
  flow), admin UI (the new key's label).
- **E2E** — lifecycle spec extended (cheap + valuable): authors WITH a
  reference solution → after the revision step, **Validate → passed badge +
  the per-subtask timing rows (example included)** through the real stack
  (real worker + sandbox). `make e2e` **8/8** (spec count unchanged).

**Key files**: `migrations/0009_statement_validations.sql`,
`apps/api/src/{lint,revisions,validation}.rs` (crate-root authoring
validation — the shared path predicate),
`apps/api/src/handlers/{validation,statements,curation}.rs`,
`apps/api/src/{models,queue,error,rate_limit,lib}.rs`,
`apps/worker/src/{check,queue,db,models}.rs`,
`apps/web/src/lib/{lint.ts,types.ts,api.ts}`,
`apps/web/src/lib/components/{StatementForm,ValidationPanel,CurationPanel}.svelte`,
`apps/web/src/routes/author/statements/[slug]/edit/+page.svelte`,
`apps/web/src/routes/admin/+page.svelte`,
`apps/api/tests/{validation,schema,admin,moderation,statements}.rs`,
`apps/worker/tests/statement_validation.rs`,
`apps/e2e/tests/{helpers.ts,lifecycle.spec.ts}`

**Verify by**:
```sh
make lint && make test          # 358 cargo tests (validation 18, schema 12)
make test-judging               # 113 worker tests incl. the 6 validation tests (real judging)
make web-check && make web-test # svelte-check 0/0 + build; 95 vitest (lint mirror 25)
make e2e                        # 8/8 incl. the lifecycle Validate step
```

**Notes / gotchas**
- **Queue discriminator + finalize-own-row**: the validation payload carries
  `job_type` + BOTH `validate_statement_id` and `validate_row_id` (both
  REQUIRED — no compat fallback; validation jobs are brand-new this phase).
  Legacy payloads (no `job_type`) default to the id-field meaning — new
  worker + old jobs work; submission/curation payloads are byte-identical.
  Pre-Phase-20 workers discard validation jobs (`deny_unknown_fields`) — the
  documented don't-mix-worker-revisions caveat (Phases 6/11 precedent). The
  job finalizes its OWN row: recovery requeues it with the payload +
  attempt preserved, the startup reaper may error the row first, and the
  requeued job OVERWRITES the error with the real results (pinned by
  `requeued_validation_overwrites_a_reaper_error_on_its_own_row`) — a crash
  mid-validation no longer loses the run, and a stale job can never clobber
  a newer validation's row.
- **Redis-loss window (the established Phase 8 model)**: a validation job
  lost OUTSIDE the processing list's reach (Redis flush/data loss) leaves
  the row `running` until the NEXT worker startup, when the reaper fails it
  with a reason — the same residual class submissions have always had
  (Phase 8/11: the reaper only sees queue-unaccounted work). No new
  exposure; the row always reaches a terminal state with a reason.
- **The client lint mirror vs payload coercion (ultra-edge)**: StatementForm
  lints the DRAFT (Number()-coerced strings) while the server lints the
  STORED (coerced at create/update) values — a value the client coerces
  differently from the server's parse (e.g. exotic numeric formats) could
  in principle diverge. The SERVER REMAINS THE AUTHORITY (the gates are
  server-side); the mirror is instant feedback, not a decision point.
- **Pre-Phase-20 duplicate titles**: the gate blocks PUBLISH/curation-submit
  only — legacy statements that already share a title cannot republish until
  one is renamed (the lint message names the code `duplicate_title` and is
  rendered on the edit page + CurationPanel — actionable, no migration).
  Duplicate titles remain ALLOWED at create/edit (authoring flexibility).
- **`subtask_time_coherence` (target > limit) is DB-enforced since Phase 1**
  (`subtasks_time_window_chk`) — server-side it is defense-in-depth (it
  cannot fire on this DB's data); it is a LIVE check in the client mirror
  (drafts) — covered by unit tests + vitest, not by raw-SQL API tests.
- **Hidden-data rule**: per_subtask/detail hold reference timings/verdicts/
  targets — data the author authored (subtasks AND reference solutions);
  all three endpoints are owner-only (strangers get 404, existence hidden);
  no public endpoint reads the table (grep-pinned + the non-owner 404
  tests). `CheckError::StatementNotFound` is context-neutral ("statement not
  found" — both check consumers can hit it; review nit).
- **Reference-language rule**: every solution's language must equal the
  statement language (ERROR) — the auto-check/validation pipeline runs every
  solution through the STATEMENT's language pipeline, and curation submit
  has rejected mismatches since Phase 6. No multi-language allowance exists
  in the current model.
- **File modes matter**: 0009 + all new sources landed 644 (the Phase 17/19
  gotcha — the editor's default umask produced 600; chmod'd).
- **Phase 21 handoff** — the files-mode lint checks (payload/path/count/
  size/comparison) are in place server- AND client-side; the Phase 21 file
  editor should build its rows into `LintSubtaskInput` (the client mirror is
  already tested for files-mode drafts). **Phase 24 handoff** — the quality
  panel can reuse: the lint endpoint, the validation DTOs (self-contained
  timings), `RevisionDiffView` + the `?from=` diff.

### Phase 21 — File-mode authoring & display — ✅ Done

**Scope**: file-based I/O fully usable in the UI — StatementForm per-subtask
file editor (path+content rows, add/remove; client validation mirrors the
server rules via the Phase 20 lint mirror), `files` enabled in the I/O select,
comparison restricted to `file_diff`/`custom_evaluator` in files mode, file
rendering on the statement/results/curation pages, edit prefill, and the
files-mode judging pin (the Phase 20 handoff).

**Done**
- **StatementForm file editor** — a subtask whose EFFECTIVE io_mode (its own
  override, else the statement's — the server's `effective_io_mode` rule) is
  `files` gets two `FileRowsEditor` groups (Input files / Expected files):
  path `Input` + content `Textarea` rows with add/remove (kit components +
  tokens + both themes). Rows are TEXT in the form and base64 on the wire
  (`#lib/files.ts` — the API's `FileEntry.content_b64`; UTF-8-safe chunked
  encode, lenient decode). The rows feed the Phase 20 client lint mirror as
  real `LintSubtaskInput` (built exactly as the payload is built) — so the
  files-mode rules (relative paths, no traversal, ≤16 files, ≤64 KiB/file,
  ≤256 KiB total, base64 validity, `text_in_files_mode`, `files_comparison`)
  run over the actual editor state and their errors block the save. Stored
  per-subtask io_mode overrides carry through prefill→payload (no override
  UI — the form never offered one).
- **`files` enabled in the I/O select** (the Phase 3 placeholder is gone).
  Selecting files switches the subtask editors to file mode and restricts the
  comparison select to `file_diff`/`custom_evaluator` (per-mode options + a
  converging coercion `$effect` + `validate()` + the lint mirror). The server
  enforces it twice: `validation.rs` 400s at create/update AND the Phase 20
  lint `files_comparison` (ERROR severity) gates publish/curation-submit.
- **Public example DTO — no shape change needed**: it already carried the
  example's files since Phase 3 (`PublicExampleSubtask.input_files/
  expected_files`, populated in the statement detail AND the results example
  preview); the curation payload (`AuthorStatement` via `author_view_by_id`)
  already carries files for every subtask. The deliverable became verify +
  pin: example files are public; hidden files never appear in any public
  payload (raw AND base64 marker scans); curation-payload files stay behind
  the curator/owner gate (stranger 404). The hidden-data line is unchanged.
- **Display** — new `FileBlock` component (path header + decoded content in
  `.pre`; escaped interpolation, no HTML injection; tokens, both themes) on
  the statement page's example section, the results page's example preview,
  and the curation review (example + hidden subtasks — full file rendering
  replaces the old path-list fallback).
- **Edit prefill** — stored base64 files decode back into editable rows (one
  empty row per side when none stored); the e2e asserts it on the edit page.
- **Files-mode judging pinned** — the worker pipeline (Phase 4) verified:
  correct program → 100% (python + go — pre-existing tests), wrong program →
  0 (NEW `python_files_mode_wrong_output_scores_zero`). API tests: files
  round-trip (create→author view, publish→public example, PUT→both views),
  comparison restriction (3 comparisons, exact message), public example
  files, hidden files never public, results example preview files, curation
  payload files. Vitest: encode/decode round-trips (ASCII/UTF-8/CJK/emoji/
  64 KiB/invalid) + editor→lint wiring — **+12 (95→107)**; the review added
  7 `FileRowsEditor` bind:rows propagation tests (107→**114**). E2E: NEW
  `files-mode.spec.ts` (register → author files-mode via the UI → publish →
  statement renders the example's files → edit prefill → submit → judged
  100%); the golden path stays stdin-mode. Diff: **5 new + 9 modified**
  files (+ the review's 2 test files).
- No migration (the schema stores `input_files`/`expected_files` jsonb since
  Phase 1), no new deps, `types.ts` unchanged (`FileEntry` already existed).

**Key files**: `apps/web/src/lib/{files.ts,files.test.ts}`,
`components/{FileBlock,FileRowsEditor,StatementForm}.svelte` (+
`FileRowsEditor.test.ts`), `routes/{statements/[slug],submissions/[id],curation/[id]}/+page.svelte`,
`apps/api/tests/{statements,submissions,curation}.rs`,
`apps/worker/tests/sandbox.rs`, `apps/e2e/tests/files-mode.spec.ts`

**Verify by**:
```sh
make lint && make test && make test-judging
make web-check && make web-test   # 114 tests
make e2e
```

**Notes / gotchas**
- **Wire format is base64** (`content_b64`): the form encodes text→b64 on
  submit (chunked — `btoa` alone is Latin-1) and decodes for prefill/display.
  Decode is LENIENT on the read side (invalid UTF-8 → U+FFFD, invalid b64 →
  ''); the server owns payload validity (authoring 400s + lint).
- **Comparison coercion is an `$effect`** (keyed on the statement io_mode;
  converges — it writes only when a comparison is invalid for the effective
  mode; a no-op after prefill). It keeps the select's value inside its
  options. The review verified the coercion table + the bind:rows
  propagation (7 tests, `FileRowsEditor.test.ts`).
- **Per-subtask io_mode overrides**: carried through the form (prefill +
  payload) but there is no UI to create one — the model supports them, the
  form never offered them; the editor keys on the effective mode either way.
- **Legacy `io_mode='both'` rows** (pre-Phase 17): the form shows the stdin
  editor and the lint mirror's `io_mode_both` ERROR blocks saving until the
  author picks a supported mode — intentional.
- **Files-mode auto-check/validation is untested end-to-end** (review
  finding, deferred): the curation auto-check + validation path shares the
  `execute_subtask` pipeline with judging (files staging + file_diff live
  there; `check.rs` uses `effective_io_mode`), so the risk is low. A
  `check.rs`-level files-mode test is cheap insurance if a later phase
  touches curation (e.g. Phase 24) — no code in this phase.
- **New source files chmod 644** (the Phase 17/20 umask gotcha).
- **Phase 22 handoff** — browse stays file-free (the list DTO carries no
  files; search/filter/sort are unaffected); the `filesIdentity` e2e helper
  and `FileBlock`/`FileRowsEditor` are reusable for any future
  file-bearing surface.

### Phase 22 — Browse search, filter & account UX — ✅ Done

**Scope**: discoverability + account self-service — browse `?q=`/`?language=`/
`?sort=` with shareable URL state, the `/account` settings page (profile,
change handle, change password via `PATCH /api/me`), and the owner-only
submission source view + collapsible "Your submitted code" card.

**Done**
- **Browse query params** — `GET /api/statements` gains `?q=` (title ILIKE,
  escaping SHARED with the admin list — `escape_ilike_pattern` extracted to
  `apps/api/src/search.rs`; `%`/`_`/`\` escaped + `ESCAPE '\'`; empty/
  whitespace = no filter; **200-char cap, TRUNCATED not rejected** — a
  shared URL must never 400, and the cap bounds the ILIKE cost), `?language=`
  (enum-validated python|cpp|java|rust|c|go, case-insensitive like the admin
  `?status=` filter; invalid → 400 naming the values), `?sort=`
  (newest|oldest|title whitelist; invalid → 400; **default stays newest** —
  the Phase 18 e2e/lifecycle page-1 assumption; title sort is `lower(title)`
  + id tiebreak). All combine with `category` + pagination; response shape
  unchanged (`Page<StatementSummary>` — browse stays file-free, the Phase 21
  handoff); drafts/closed never surface under any filter combination.
- **Shareable browse UI** — search input (300 ms debounce + Enter applies),
  language select (explicit "All languages" option — repo convention; a
  disabled placeholder could never be re-selected), sort select (built from
  the shared whitelist). The URL is the single source of truth
  (`?tab=&q=&language=&sort=&page=`, defaults omitted): controls write via
  `goto`, a fetch effect reads it — back/forward + shared links restore the
  view; filters reset to page 1. **History semantics**: search REPLACES the
  history entry (typing doesn't spam back); tab/language/sort/pagination
  PUSH; invalid/crafted values coerce to canonical form via a replace
  navigation. URL writes are plain gotos with `reset: false` (no scroll/
  focus jumps; the app has no load functions → no data-fetch cost).
  **Shallow routing was the wrong tool** — SvelteKit's `shallow: true` does
  NOT update `page.url` (the target lives in `page.shallow`); caught by the
  first e2e run (curated data under a selected User-created tab). Parse/
  build logic lives in `#lib/browse-state.ts`.
- **Self-write guard + the two review races (fix round)** — review found
  two URL-state races, both fixed + pinned in-tree:
  (1) *orphaned debounce hijack*: the search timer outlived the component
  (type → click a card within 300 ms → a post-unmount `goto(REPLACE)` yanked
  the user off the page they clicked, and Back couldn't return); fixed with
  `onDestroy` cleanup (+ card-click cancel — reviewer-confirmed keeper: it
  closes a real window `onDestroy` can't cover, the timer firing while the
  click's navigation is still in flight). (2) *tab/filter selection race*:
  while a self-write was in flight `page.url` lagged the controls, so a
  second selection inside the navigation window no-opped against the stale
  URL and the landing effect reverted it permanently; fixed by the
  **self-write guard** `createBrowseUrlSync` (`browse-state.ts` — pure + 8
  unit tests; `write`/`landed`/`forceWrite`; LAST selection supersedes via
  the kit's navigation-token serialization; coercion guarded identically).
  **Future browse filters (Phase 28+) must write through the guard, never
  compare against `page.url` directly.** Regression tests:
  `apps/e2e/tests/browse-race.spec.ts` (×3 — CPU-throttled deterministic
  repros: the tab race, the card hijack, the non-card nav-link hijack) +
  `Select.test.ts` (×3 — the bind:value→onchange ordering contract the
  syncUrl reads depend on).
- **`/account` page** — auth-gated (→ `/login?next=/account`); read-only
  profile (email/handle/role/member since); **change handle** (`PATCH
  /api/me {handle}` — registration rules mirrored client-side; server
  normalize + uniqueness → 409; success re-fetches `me`); **change
  password** (`{current_password, new_password}` — Argon2id proof, ≥8
  policy, **bumps `auth_version` + `password_changed_at` — the Phase 10
  mechanism, unchanged**). UX (documented): the change invalidates EVERY
  session including the caller's → the page logs out + redirects to
  `/login?next=/account&reason=password_changed` with a notice (login page
  learns the reason — additive). Nav: "Account" link (desktop + mobile menu
  — one nav-links block).
- **Two latent bugs fixed on the way** — (1) wrong/missing current password
  on `PATCH /api/me` answered **401**, tripping the Phase 10 frontend
  session machinery (drop token + "session expired" redirect) on a mere
  typo → now **400 bad_request** (the caller IS authenticated; the pinned
  `update_me_requires_current_password` updated). (2) The taken-handle 409
  path **500'd**: `query_scalar::<_, (Uuid,)>` never decodes (sqlx tuple
  Decode starts at 2-tuples) → `query_scalar::<_, Uuid>`; the Phase 22
  account test is the first ever to exercise that path.
- **Owner-only source view** — `GET /api/submissions/{id}/source` (owner-
  only; stranger/non-existent → 404, existence-hiding; unauth → 401), read
  via `prepass-storage` `read_key`; **missing file → clear 404** ("no
  longer available" — storage loss, never 500; other storage faults → 500).
  Shape `{language, content}` (text-stored source; `from_utf8_lossy`).
  Results page: collapsible **"Your submitted code"** card — native
  `<details>` disclosure, collapsed by default, lazy-fetched on first
  expand, escaped `.pre` rendering, 404 → retryable notice.
- **Tests** — `tests/phase22.rs` (**12**): q match/escape (`%`/`_`/`\` with
  unescaped-would-match-more proofs), empty/whitespace = no filter,
  truncation cap, language filter + 400s, sort whitelist + default-newest,
  combined + pagination interplay, drafts/closed hidden; account: handle
  success/409/400s + session health, wrong-current → 400 + session survives,
  change → bump + `session_expired` + old password dead + new login works;
  source: owner 200 + exact content, stranger/non-existent 404, unauth 401,
  deleted file → 404. Vitest **139** (+14 browse-state incl. the 8 guard
  tests, +3 Select ordering, +reviewer's pins). E2E **13/13**: lifecycle
  gains the browse-search step; NEW `account.spec.ts` (nav link → profile →
  handle change → password change → logout + notice → old password rejected
  → new login + new handle); NEW `browse-race.spec.ts` (×3). API suite
  **252**, workspace **378**.
- **Smoke gate repair (scope-adjacent)** — `scripts/smoke.sh` used a FIXED
  title ("Smoke test"); the Phase 20 duplicate-title lint now ERRORs at
  publish, and the production volume persists between runs (CI wipes it) —
  every post-Phase-20 smoke run on a dirty volume 400'd at the publish gate
  (proven on the dirty volume post-repair). Title now carries a per-run
  timestamp — the script's own email/handle/password pattern and the e2e
  isolation philosophy.

**Key files**: `apps/api/src/{search.rs,lib.rs,models.rs}`,
`apps/api/src/handlers/{statements,submissions,auth,admin}.rs`,
`apps/api/tests/{phase22.rs,auth.rs}`,
`apps/web/src/lib/{browse-state.ts,browse-state.test.ts,types.ts}`,
`apps/web/src/routes/{statements/+page,account/+page,submissions/[id]/+page,login/+page}.svelte`,
`apps/web/src/routes/+layout.svelte`,
`apps/web/src/lib/components/ui/{Select.test.ts,Select.test-fixture.svelte}`,
`apps/e2e/tests/{lifecycle.spec.ts,account.spec.ts,browse-race.spec.ts}`,
`scripts/smoke.sh`

**Verify by**:
```sh
make lint && make test          # 378 cargo tests (phase22 12)
make web-check && make web-test # svelte-check 0/0 + build; 139 vitest
make e2e                        # 13/13 incl. account + browse-race specs
make smoke                      # register → publish → upload → 100%
cargo test -p prepass-api --test phase22
# manual: /statements?tab=user_uploaded&q=sum&language=python&sort=title&page=2 —
#   reload restores; back/forward walks filter states; /account password change
#   → /login notice → old sessions dead; results page "Your submitted code" expands
```

**Notes / gotchas**
- **q cap = 200 chars, truncate** (documented): first 200 chars kept — a
  pasted long query still matches on its prefix; the input carries
  `maxlength=200`.
- **Shallow goto is a trap here** — `page.url` stays at the last FULL
  navigation; the shallow target lives in `page.shallow`. This page uses
  plain gotos (`reset: false`); do not "optimize" back to shallow without
  re-pointing the effect at `page.shallow?.url ?? page.url`.
- **The 401→400 change is deliberate** — 401 on `PATCH /me` kills a healthy
  session via the Phase 10 redirect machinery. API contract change pinned by
  the updated test + phase22.
- **Invalid `language`/`sort` in a shared URL self-heal** (coerced to
  defaults via a replace navigation); the API stays strict (400) — the page
  is the forgiving consumer. `tab`/`page` clamp for renderability.
- **Nav handle label goes stale after a handle change** until the next
  navigation (the layout re-fetches on `afterNavigate`) — the account page
  re-fetches `me` and shows the new handle immediately; the e2e asserts the
  nav after re-login.
- **Optional `beforeNavigate` polish DEFERRED** (round-2 review): the
  card-click cancel covers CARD links; non-card navigation (nav links,
  brand) relies on `onDestroy` alone — pinned by the third browse-race
  regression. A `beforeNavigate` hook could cancel the timer before ANY
  navigation; deferred as theoretical polish — the hijack was unreproducible
  under 6× CPU stress (5/5 clean) with the onDestroy cleanup in place.
- **History-pollution edge** (round-2 review): superseded self-writes can
  leave history entries behind (kit-standard history management — a
  superseded goto had already written its entry). Back simply walks the
  filter states, which IS the documented feature. No action.
- **Phase 34 carry-over candidates** (round-2 review): (1) brute-force
  throttling on the `PATCH /api/me` current-password proof (out of Phase 22
  scope — the caller holds a valid session; a stolen-token attacker is
  already privileged); (2) mirror the server's 72-char password CAP
  (argon2 hard limit) in the account form client-side (today only the ≥8
  floor is mirrored; the server 400s above 72).
- **Source-view content is `from_utf8_lossy`** — sources are text uploads
  (the extension map enforces the language); a mangled file stays readable
  instead of 500-ing.
- **Smoke on a dirty volume** — post-repair the title is unique per run, but
  old "Smoke test" rows remain in long-lived local volumes (harmless now);
  CI wipes anyway (`down -v`).
- **New source files chmod 644** (the Phase 17/20 umask gotcha) — applied.

### Phase 23 — Test generators, stress testing & special-judge polish — ✅ Done

**Scope**: CP-grade problem-setting tooling (roadmap 2) — sandboxed test
generators (`statements.generator_source` + args; Python, seed from argv[1],
prints the subtask input), the generate → review → save flow (candidates
return into the authoring form as drafts, saved via the existing PUT), the
stress-test action (selected solution × N generated cases, per-case report),
lightweight form helpers (bulk paste, templates, random-case builder), and
custom-evaluator polish (contract docs + templates, partial-credit display,
failure-mode fix + tests).

**Done**
- **Migration 0010 (additive)** — `statements.generator_source` (TEXT) +
  `generator_args` (JSONB — handed to the generator as a staged JSON file at
  argv[2]); `statement_generations` (kind generate|stress, typed status enum
  running/completed/failed/error, seed_count 1..=50 DB CHECK, one-running
  partial unique index EITHER kind, latest-per-statement index,
  requested_by RESTRICT) + `statement_generate_per_user_hour = 5` seed.
  DESIGN: dedicated table (not generic jobs) — the Phase 20 state-table
  machinery (row-before-enqueue, finalize-own-row, reaper/recovery) reused
  verbatim; one table for both actions via `kind`. Staged-on-data proof +
  the SQL↔Rust jsonb contract pin (schema.rs ×2).
- **Generator job** — `POST .../generate-tests` + `POST .../stress-test` +
  `GET .../generations/latest` (owner-only; 400s: no generator / no
  solutions / files-mode / count caps; 409 one-running; rate-limited;
  row-before-enqueue + rollback-on-503). Queue: additive `job_type`
  discriminator `generate_statement_tests` + BOTH ids (finalize-own-row);
  dispatch matrix extended (both ids required; mixes → Malformed). Worker
  (`generation.rs`): generator per seed in the sandbox (Phase 9 hardening,
  per-seed attempt-suffixed staging, statement-seeded container names);
  every reference solution runs the generated input through the judge's
  `execute_subtask` staging; expected output = the solutions' stdouts, which
  must be BYTE-IDENTICAL (disagreement fails the seed). Failure model:
  per-seed failures recorded (partial results); all-fail → row `failed`;
  all-fail + transient → requeue; compile failures / lost rows → terminal
  with reason; recovery + reaper coverage (pinned). Caps: seeds ≤50,
  generator stdout 256 KiB, `JUDGE_GENERATOR_TIME_LIMIT_MS` (10 s), harness
  memory cap, 8 MiB solution stdout.
- **Stress** — the SELECTED solution re-judged (FRESH run, exact comparison)
  against every generated case's agreed expected output — "does my reference
  solution reliably solve the generated cases"; the re-judge catches
  nondeterminism (pinned). Per-case pass/fail + reason + timing; generation
  failures reported as failed cases. UI: solution select + per-case report
  (kit Table, badges, summary alert).
- **UI** — StatementForm generator fields (saved via the existing POST/PUT;
  edit-mode section; templates insert) + `GeneratorPanel` (bounded 1.5 s
  polling, navigation-surviving, kit + tokens + both themes): candidates
  enter the form as DRAFT rows (idempotent prop consumption; generous
  1000/5000 ms budgets — the form's tight defaults would unfairly decay
  solvers) — NEVER auto-saved; the author saves via the existing PUT.
  Files-mode: API 400 (documented stance — the generator prints stdin
  inputs).
- **Form helpers** (docs/TEST-TOOLING.md) — bulk paste (blank-line blocks +
  `---` input/expected separator; vitest ×10), 3 starter generator templates
  (A+B sum / count vowels / max of N), random-case builder (purely
  client-side, integer bounds, capped; vitest ×4).
- **Evaluator polish** — docs/EVALUATORS.md (the contract's source of truth:
  argv + `{score, reason}` + 0..1 partial credit + failure-mode table + 4
  copy-paste templates; PLAN.md §5 points at it). RESULTS: `custom_evaluator`
  flag on the result DTO (methodology only — no hidden data) → "output
  credit N%" display (the Phase 4 `{score}` → `output_score`). FAILURE-MODE
  FIX: evaluator crash/timeout/invalid JSON/missing score used to collapse
  into `wrong_answer`, contradicting the documented contract — now
  `runtime_error` (ComparisonResult split); a legitimate score (even 0)
  grades normally. Pinned ×5 (sandbox.rs).
- **Test-isolation fix (round-2 review blocker)** — the generation suite's
  queue usage reproduced a flake: the API suites shared the
  `prepass:judge:test` Redis key while cargo runs test binaries concurrently
  (and libtest runs tests within a binary concurrently), so a concurrent
  DEL could wipe the queue between a POST and its LRANGE. Fixed per the
  Phase 17 pattern across ALL FIVE redis-touching API suites (generation,
  validation, curation, revisions + the pre-existing submissions/phase22):
  per-harness unique queue keys (`prepass:judge:test-<suite>-<uuid>` via a
  `TestHarness { router, redis_queue }`), threaded through every
  DEL/LRANGE/assert site; `grep '"prepass:judge:test"' apps/api/tests/` →
  0 matches — the flake class is structurally dead (three consecutive clean
  411/0 `make test` runs proved it). Bonus: the revisions suite now cleans
  its queue (the curation-check jobs it enqueues no longer pile up; the
  harness field gained a consumer).
- **Tests** — API generation.rs 12 (lifecycle + payload shape, stress decode,
  precondition 400s, 409, authz, rollback, rate limit, author-only leak
  scan, bounds); schema 0010 ×2; worker statement_generation.rs 10 (real
  judging: per-seed runs + argv seed/args contracts, partial results,
  disagreement, all-fail, timeout, stress pass + nondeterminism catch,
  lost-job/reaper, recovery — PLUS the reviewer-added
  `generation_requeues_when_every_seed_fails_transiently`: a failing-docker
  shim makes every seed fail transiently → the job requeues (Err +
  transient), the row stays `running` with NULL detail/result); sandbox.rs
  26 incl. the 5 evaluator failure-mode tests; vitest +14 (153); e2e
  lifecycle +2 steps (generate → review → save; stress report) through the
  real stack. Worker suite 133, workspace 411.
- **E2E repair (scope-adjacent)** — the curation spec's page-wide
  `.pp-alert--info` locator collided with the GeneratorPanel's "no generator
  yet" alert (strict-mode violation); CurationPanel gained the
  `.curation-panel` root class (the ValidationPanel/GeneratorPanel
  convention) + the spec scopes to it.
- **Doc/comment fixes (round-2 review)** — docs/EVALUATORS.md: the evaluator
  timeout row now reads "killed at budget" (the kill GRACE is added only for
  judged programs — Phase 11 semantics; evaluator containers die AT budget);
  the worker `JobPayload` NOTE names the Phase 23 `generate_statement_id`/
  `generate_row_id` fields (the same pre-Phase-20-worker rejection
  mechanism).

**Key files**: `migrations/0010_test_generators.sql`,
`apps/api/src/handlers/generation.rs`, `apps/api/src/{models,validation,queue,rate_limit,lib}.rs`,
`apps/api/src/handlers/{statements,submissions,mod}.rs`,
`apps/worker/src/{generation,models,queue,db,config,runner,lib}.rs`,
`apps/web/src/lib/{bulk-paste,random-cases,generator-templates}.ts`,
`components/{GeneratorPanel,StatementForm,CurationPanel}.svelte`,
`routes/{author/statements/[slug]/edit,submissions/[id],admin}/+page.svelte`,
`docs/{EVALUATORS,TEST-TOOLING}.md`,
`apps/api/tests/{generation,schema,admin,validation,curation,revisions}.rs`,
`apps/worker/tests/{statement_generation,sandbox,common}.rs`,
`apps/e2e/tests/{lifecycle,curation}.spec.ts`

**Verify by**:
```sh
make lint && make test          # 411 cargo tests (API 266: generation 12, schema 14)
make test-judging               # 133 worker tests incl. generation 10 + evaluator failure modes 5
make web-check && make web-test # svelte-check 0/0 + build; 153 vitest
make e2e                        # 13/13 incl. the lifecycle generate + stress steps
make smoke                      # register → publish → upload → 100%
```

**Notes / gotchas**
- **Queue discriminator + finalize-own-row**: the generation payload carries
  `job_type` + BOTH `generate_statement_id`/`generate_row_id` (both REQUIRED
  — brand-new shape, no compat fallback). Recovery requeues type-preserving;
  the reaper errors stuck rows; a requeued job overwrites a reaper error on
  its OWN row (the Phase 20 contract, verbatim). Pre-Phase-23 workers discard
  generation jobs (deny_unknown_fields) — the documented don't-mix caveat.
- **Evaluator failure verdict is a behavior change** (Phase 4 intent made
  real): infrastructure failures are `runtime_error`, not `wrong_answer`.
  Legitimate scores (incl. 0) unchanged. Old persisted results are untouched.
- **The agreement rule is strict on purpose**: reference solutions must
  produce BYTE-IDENTICAL stdouts for a seed to yield a candidate (stricter
  than the judge's whitespace-normalizing exact comparison — authoring ground
  truth, not grading).
- **Transient requeue decision**: all-seeds-failed + any transient fault →
  requeue (row stays running); a transient failure ALONGSIDE successful seeds
  completes the run with partial results (the author can re-run). Pinned by
  `generation_requeues_when_every_seed_fails_transiently` (reviewer-added).
- **Reaper-vs-requeued-row transient `error` window (Phase 20 parity)**: a
  generation job lost outside the processing list's reach is failed by the
  startup reaper (status `error`), but a REQUEUED job (processing-list
  recovery, attempt < max) finalizes ITS OWN row afterwards and OVERWRITES
  the reaper's error with the real results — a worker crash mid-generation
  never loses the run. Identical to the Phase 20 pinned behavior
  (`requeued_validation_overwrites_a_reaper_error_on_its_own_row`); the
  Phase 24 quality panel should treat a generation row's `error` as
  provisional while a job for it may still be in flight (recovery runs
  before the reaper at every worker startup).
- **Latest-only polling endpoint**: one running generation per statement
  makes `generations/latest` unambiguous; older runs stay queryable only via
  the table (no GET-by-id — documented shape choice).
- **Generator fields are NOT in revision snapshots** (author tooling; the
  revision diff tracks user-facing content + reference solutions) — scope
  decision, revisit if curation wants generator diffs.
- **Files-mode generation is out of scope** (API 400 + worker fail-closed);
  the contract is "printing subtask input" (stdin).
- **Test queues are per-harness unique** (Phase 17 pattern, all five
  redis-touching API suites) — a future suite that enqueues MUST follow it;
  the shared `prepass:judge:test` key is a flake trap (round-2 blocker).
- **The e2e curation-spec scoping fix** was forced by the new panel's alert
  (page-wide locators are fragile next to sibling panels) — the spec now
  scopes to `.curation-panel`, the convention the other panels follow.
- **New source files chmod 644** (the Phase 17/20 umask gotcha) — applied.
- **Phase 24 handoff** — the quality panel can reuse: the generation rows
  (typed DTOs), the lint endpoint, the validation DTOs, the
  `RevisionDiffView` + the `?from=` diff. **Phase 34**: the authz matrix
  should cover the three new endpoints (owner-only 404s pinned here) + the
  hidden-data scan pattern (the generator-field leak scan is pinned in
  generation.rs tests).

### Phase 24 — Curation v2: editorial review & comments — ✅ Done

**Scope**: structured, communicative curation (roadmap 3) — the per-request
comment thread (both sides, in-app badge, no email) + the editorial checklist
with structured rejection + the review page's quality panel (validation + lint
+ revision diff alongside the auto-check).

**Done**
- **Migration 0011 (additive)** — `curation_comments` (request_id FK CASCADE
  indexed, author_id FK RESTRICT, parent_id self-FK **reserved** — Phase 24 is
  a flat list by decision; body markdown 1..=10 000-char CHECK; soft-delete
  deleted_at/deleted_by); `curation_requests.checklist` jsonb (five fixed-key
  items, tri-state passed + optional note ≤2000); `curation_requests.
  comment_seen_by` jsonb (the per-user last-view map for the badge's "new"
  state); `curation_comment_per_user_hour = 20` seed. Staged-on-data proof
  (0001–0010 → rows → 0011) + the checklist jsonb↔Rust contract pin
  (schema.rs ×2).
- **Comments API** — `GET/POST /api/curation/requests/{id}/comments`,
  `DELETE .../comments/{comment_id}`, `POST .../comments/seen`. Scope = the
  review payload's audience (curators/admins + the request's submitter);
  strangers 404 everywhere (existence hidden), anonymous 401. Post: markdown
  text, trim + 10k cap, **rate-limited via the Phase 10 limiter** (validation
  before the budget — a 400 costs nothing, the Phase 10 ordering). Soft-
  delete: the row stays, the API retracts the content (`body: null` +
  `deleted_at`/`deleted_by_handle`); the UI renders a "[deleted]" placeholder.
  Mark-seen advances the caller's view (atomic jsonb merge); not rate-limited
  (idempotent state, not content). The Phase 13 sanitized renderer is the XSS
  boundary — the API stores text, and no new component has a raw-HTML path
  (grep-pinned + the vitest mount tests).
- **In-app badge** — the comment COUNT rides the request DTO (correlated
  subquery — every request endpoint); the "new" state = comments created after
  the viewer's last view (`comment_seen_by` map), excluding the viewer's own
  and soft-deleted ones, returned as `new_comment_count`; opening the thread
  marks it seen. No email, no per-comment receipts — the smallest server-side
  state that gives both sides an honest "N new since your last visit".
- **Threaded UI both sides** — `CommentThread` (kit + tokens, both themes,
  mobile-responsive): the review page gets the thread (list + post box +
  soft-delete affordance); the author's CurationPanel gets the same thread
  behind a "Comments (N)" toggle — the two-way conversation.
- **Editorial checklist + structured rejection** — `EditorialChecklist` on the
  review page (Pass/Fail toggle + optional note per item; tri-state `passed` —
  an untouched item never reads as a failure). **Save timing: live-save AND
  with the decision** — every change fires the live-save PUT (toggle immediate,
  note on blur) and the decision payload carries the checklist as the
  authoritative snapshot (payload wins over stored). **Rejecting with ZERO
  failed items → 400** "mark at least one checklist item as failed —
  rejections must be actionable"; the failed items (+ notes) are the
  structured author feedback (rendered in the CurationPanel + carried on the
  request DTO). The free-text rejection note became **optional**. **Approve
  does NOT require a checklist** (documented stance; `COALESCE` keeps a
  live-saved checklist on checklist-less approvals).
- **Quality panel** (review page, reviewer-gated) — the latest validation
  (status + per-subtask reference timings — the Phase 20 DTOs + the
  ValidationPanel's rendering patterns), the lint findings (the Phase 20
  endpoint — errors/warnings), and the cumulative pinned→current revision diff
  (the Phase 19 `?from=` via RevisionDiffView — deepening the "changed since
  last review" indicator). The validation + lint READ endpoints' authz was
  extended to the reviewer scope (curator/admin + the statement carries ≥ 1
  curation request — the Phase 19 revisions pattern; moderators excluded);
  POST validate stays owner-only. The Phase 23 transient-error window is
  handled: a validation row's `error` renders with a "may be provisional"
  caveat (a recovery/requeued job can overwrite it). The author's panel does
  NOT get the quality panel (the author has their own ValidationPanel + lint
  on the edit page — documented).
- **Tests** — API `curation_v2.rs` **13** (thread both sides + scope/authz
  matrix; body validation + the 10k cap boundary; rate-limit 429 + the
  validation-before-budget ordering; soft-delete rules — author/curator/
  in-scope-403/stranger-404/already-deleted-404/cross-request-404 + the row
  stays; seen-mark + new-count mechanics (own-comments excluded, strangers
  can't mark); checklist PUT rules (curator-only, submitter 403, stranger 404,
  decided 409, note cap); reject payload-over-stored precedence; approve
  checklist-free; quality-panel reachability (validation + lint + `?from=`
  diff in the reviewer scope; moderator/stranger 404; owner unchanged); the
  request DTO carries checklist + comment_count on every endpoint) — INCLUDING
  the reviewer's 3 coverage-gap additions kept in-tree
  (`comment_delete_cross_request_is_404`,
  `comment_seen_by_malformed_map_degrades_gracefully`,
  `approve_keeps_live_saved_checklist`); schema 0011 ×2; Phase 6 curation.rs
  reject tests **rewritten** for the structured rule (20); admin.rs seeded
  keys 5→6; moderation.rs + revisions.rs reject payloads updated (the Phase
  18/19 semantics they pin are unchanged). Vitest +4 (157): the CommentThread
  mount tests — no script in the DOM (or executed), onerror/javascript:
  stripped, safe markdown renders, "[deleted]" placeholder, badge + seen-mark
  contract. **Workspace suite 426, 0 failed.**
- **E2E** — the curation spec extended (+1, **14/14**, fresh-volume proven by
  the reviewer): a SEPARATOR curator (not the author) comments on the review
  page (markdown + an XSS vector — the script never executes,
  `window.__e2e_pwned` stays undefined) → the author sees the comment in their
  panel's thread + replies → the curator sees the reply with the "1 new"
  badge → the structured rejection (one failed checklist item, **no note** —
  the note is optional) → the author sees WHICH items failed; the quality
  panel's sections render for the reviewer.

**Key files**: `migrations/0011_curation_v2.sql`,
`apps/api/src/handlers/{curation,validation}.rs`,
`apps/api/src/{models,rate_limit,lib}.rs`,
`apps/api/tests/{curation_v2,curation,schema,admin,moderation,revisions}.rs`,
`apps/web/src/lib/components/{CommentThread,EditorialChecklist,QualityPanel,CurationPanel}.svelte`,
`apps/web/src/lib/types.ts`,
`apps/web/src/routes/curation/[id]/+page.svelte`,
`apps/web/src/routes/admin/+page.svelte`,
`apps/e2e/tests/curation.spec.ts`

**Verify by**:
```sh
make lint && make test          # 426 cargo tests (curation_v2 13, schema 16, curation 20)
make web-check && make web-test # svelte-check 0/0 + build; 157 vitest
make e2e                        # 14/14 incl. the curation v2 comment + structured-rejection spec
make smoke                      # register → publish → upload → 100%
```

**Notes / gotchas**
- **Flat threading is a decision, not an omission** (reviewer finding 5):
  `parent_id` is in the schema (CASCADE self-FK) for a future threaded
  adoption; the API/DTO/UI intentionally do not expose it — curation
  conversations are short two-party exchanges. Phase 27's statement
  discussions get the two-level threading in their own table.
- **The submitter sees the checklist** (reviewer finding 4): the request DTO
  carries the full checklist (incl. the working state) to everyone in the
  request scope — the submitter included. No new exposure class: the submitter
  authored everything being assessed AND already sees the full review payload
  (hidden subtasks + reference solutions). The author's UI renders only the
  FAILED items on a rejection — the working state is not surfaced to them.
- **Tri-state `passed`** (null ≠ false) is load-bearing: the reject gate
  counts `Some(false)` only; an untouched item never reads as a failure.
- **Reject precedence**: the payload checklist wins over the stored one — a
  payload with zero failed items 400s even if the stored checklist has a
  failure (pinned by `reject_uses_payload_checklist_over_stored`).
- **Auto-check system rejections** (the worker path) keep the note-only shape
  — the structured gate is on the curator API path.
- **Rate-limit ordering** follows Phase 10: input validation before the
  budget (400s cost nothing); mark-seen/checklist saves are not rate-limited
  (idempotent state updates, not content creation).
- **Soft-delete retracts content** (body → null in the API) — a deletion is a
  retraction, not just a hide; the row stays for the audit trail.
- **Migration checksums**: editing an APPLIED migration file trips the sqlx
  checksum gate on existing volumes — 0011's comment text was edited
  mid-phase; the throwaway deploy-stack volume was wiped and re-migrated
  cleanly. The dev base DB is one migration behind (harmless —
  `make db-migrate` brings it current; the test suite migrates throwaway DBs
  from scratch every run).
- **chrono advisory**: `make audit`'s cargo side carries the pre-existing
  allowed chrono-unmaintained warning (RUSTSEC-2026-0543) — the gate stays
  green; track for Phase 25+ (bump or ignore-list decision).
- **Corrupted `comment_seen_by` map** (tamper-only): a malformed map degrades
  to "never seen" + a warning — the badge over-counts until the entry is
  rewritten (mark-seen heals it). Cosmetic, not self-healing otherwise;
  pinned by the reviewer's `comment_seen_by_malformed_map_degrades_gracefully`.
- **Phase 25 handoff** — the reputation awards hook into the APPROVE
  transaction (+10 curator-accepted) and the PUBLISH path (+1 first publish
  of a user-created statement, dedup per statement); the reviewer-scope authz
  pattern (this phase's validation/lint extension) is the template for any
  profile-scoped reads. **Phase 34 handoff** — the authz matrix should cover
  the five new endpoints (the scope 404s are pinned in curation_v2.rs) + the
  validation/lint reviewer-scope extension + the submitter-checklist line
  above (full-checklist visibility is deliberate — keep the test).

### Phase 25 — Profiles, contribution history & reputation — ✅ Done

**Scope**: visible contributor identity (roadmap 4) — public profiles
`/u/{handle}` (handle, role badge, joined date, reputation, contribution
history, submission counts) + the lean reputation (`users.reputation` +
`reputation_events` log; curator-accepted +10, first publish +1, dedup per
statement) + author links to the profile wherever a statement shows its author.

**Done**
- **Migration 0012 (additive)** — `users.reputation` (INTEGER NOT NULL DEFAULT
  0, CHECK ≥0) + `reputation_events` (user_id FK CASCADE, statement_id nullable
  FK SET NULL — a statement's deletion must not destroy the log,
  `reputation_event_type` enum `curator_accepted`/`first_publish`, delta,
  created_at). **Dedup**: partial unique index `(user_id, statement_id) WHERE
  event_type = 'first_publish'` — one first-publish award per (user, statement)
  ("no farming"); publish→unpublish→republish awards exactly once.
  `curator_accepted` deliberately carries NO unique (a statement can be curated
  repeatedly over its lifetime — approve → edit demotes → resubmit → approve
  again — and each approval awards); the approval path's idempotency (a request
  is decided once; the guarded flip is the race backstop) is the guarantee,
  pinned by tests. Staged-on-data proof + enum-label contract pin (schema.rs).
- **Public profile** — `GET /api/users/{handle}/profile` (no auth): handle,
  role, joined_at, reputation, contribution history (PUBLISHED + OPEN
  statements only — the exact browse visibility rule; drafts private, closed
  statements never resurrect; the browse-identical curation badge), submission
  activity = COUNTS ONLY (total + scored). 404 unknown handles; lookup
  normalizes trim+lowercase (mirrors storage). **Leak rule pinned**: no email,
  user id, password hash, `auth_version`, rate-limit state or submission rows
  (the leak-scan test greps the body). Route `/u/{handle}` renders (kit Table
  + Badge + EmptyState; tokens; both themes; mobile table-scroll).
- **Reputation awards** — **curator-accepted +10** fires INSIDE the approve
  transaction (the guarded flip now RETURNs the author; event row + bump commit
  with the decision or roll back with it); **first publish +1** fires inside
  the publish path's draft→published transaction (now transactional). Both
  insert `reputation_events` + bump `users.reputation` atomically
  (`reputation.rs` — the single source of award logic). First-publish
  eligibility: category `user_uploaded` (the authoring API's creation
  classification — "user-created"; defensive today — curation approval is the
  only path to `curated` and requires published); roles NOT consulted (the
  statement's creation-time classification decides, not the author's current
  role). **Events log = audit trail** (documented): no separate `audit_events`
  entry — every award is already recorded with user/statement/type/delta/
  timestamp, atomically with the bump.
- **Author links** — every place a statement shows its author now links to
  `/u/{handle}`: browse card, statement page (meta + disclaimer), results-page
  disclaimer, curation-review meta, submit-page disclaimer (verified: Phase 22
  had NOT added author links — plain text). **Browse card restructure**: the
  whole-card anchor became a STRETCHED LINK (title anchor + full-card overlay)
  because nested anchors are invalid HTML (the parser splits them) — the author
  handle is a real link above the overlay; whole-card click behavior + the
  Phase 22 debounce-hijack guard preserved (both links cancel the pending
  search). Two stale card-text e2e assertions retargeted to `.card-item`
  (golden-path, curation step 9).
- **Tests** — API `phase25.rs` **11** (profile public render w/o auth; leak
  scan; 404 + case-insensitive lookup; contribution history = published+open
  only + curation state flips on approve + reputation arithmetic; submission
  counts only; first-publish once per statement (republish dedup) +
  per-statement not per-user; curator-accept +10 atomic with approval (both
  events logged, reputation == events sum); re-approval 409 + exactly one
  award; rejection awards nothing; REVIEWER-ADDED
  `concurrent_double_publish_awards_exactly_once` — the concurrent race the
  sequential dedup test cannot reach: both publishes may pass the draft
  pre-check, and the partial unique index + ON CONFLICT gating must still
  award EXACTLY ONCE under either interleaving (both 200, or 200+409)).
  Schema 0012 ×1 (staged-on-data: backfill 0, CHECK, enum labels, dedup-index
  shape, SET NULL/CASCADE FKs). Workspace suite **438** (426 + 12). Vitest 157
  unchanged (the profile is a route — covered by e2e + web-check; no new lib
  components).
- **E2E** — curation spec extended (**14/14**): after the approval, the
  statement page's author link leads to `/u/{handle}` — the profile carries
  reputation **11** (first publish +1 + curator-accepted +10), the promoted
  curator role badge, and the curated statement in the contribution history.

**Key files**: `migrations/0012_profiles_reputation.sql`,
`apps/api/src/{reputation,models,lib}.rs`,
`apps/api/src/handlers/{profile,curation,statements,mod}.rs`,
`apps/api/tests/{phase25,schema}.rs`,
`apps/web/src/routes/u/[handle]/+page.svelte`,
`apps/web/src/routes/statements/+page.svelte`, `apps/web/src/app.css`,
`apps/web/src/lib/types.ts`,
`apps/e2e/tests/{curation,golden-path}.spec.ts`

**Verify by**:
```sh
make lint && make test          # 438 cargo tests (phase25 11, schema 17)
make web-check && make web-test # svelte-check 0/0 + build; 157 vitest
make e2e                        # 14/14 incl. the profile-visit step
make smoke                      # register → publish → upload → 100%
# manual: /statements → click an author handle → /u/{handle} renders (role
#   badge, reputation, joined date, contribution history, submission counts);
#   approve a curation request → the author's profile reputation +10
```

**Notes / gotchas**
- **Contribution-history scope (decision)**: published + OPEN only (the browse
  rule). Drafts private; closed statements never resurrect (a takedown must not
  reappear on a profile). `curation_status`/`status` ride the contract (both
  already public on the browse DTO); the page renders the browse-identical
  category badge.
- **First-publish eligibility (decision)**: the `user_uploaded` category guard
  (the authoring API's creation classification); defensive today — every
  API-created statement carries it (curation approval is the only path to
  `curated` and requires published). Roles NOT consulted: a user promoted to
  curator keeps earning for statements they authored as a plain user (the e2e
  curation spec exercises exactly this — the author is promoted, then their own
  approval awards +10).
- **Dedup shape (decision)**: partial unique index on first_publish only;
  curator_accepted repeats per approval BY DESIGN. NULL statement_id rows never
  collide (SQL NULLs distinct) — fine: a deleted statement can never re-award.
- **Award placement**: the approve flip RETURNs the author (one query, same
  race-backstop semantics as the old rows_affected check); the publish flip
  moved into a transaction. A concurrent double-publish stays benign (idempotent
  flip; deduped award fires once — pinned by the reviewer's race test).
- **Events log = audit (decision)**: no `audit_events` entry — awards are
  system-generated domain events, already fully recorded in `reputation_events`
  atomically with the bump. `audit_events` stays the trail of PRIVILEGED
  MUTATIONS (Phase 10).
- **Stretched-link browse card**: the card was one whole-card anchor; the author
  link forced the standard pattern (title anchor + full-card ::after overlay;
  author link above via z-index). Whole-card clicks preserved; the `.card-link`
  class now serves TWO usages (browse = stretched title link; curation inbox =
  whole-card link — app.css comment updated). The Phase 22 debounce-hijack
  cancel rides both browse links.
- **Not linked (scope)**: admin statements-table author column (internal
  tooling, not enumerated), curation-inbox submitter (inside a whole-card
  anchor; not enumerated), CommentThread/RevisionHistory authors (not
  statement-author displays).
- **`user_id` FK CASCADE** (the spec's shape) vs the repo's "users are never
  deleted" RESTRICT stance — unobservable through the app today (no user-delete
  path); pinned in the schema test as the documented choice.
- **Residual behavior (documented, NOT a farming vector)**: statements
  published BEFORE Phase 25 have no `first_publish` event — their next
  unpublish→republish cycle awards +1 once (the dedup index then covers them).
  A bounded, one-time top-up for legacy content, not an exploit (each
  pre-existing statement can gain at most one award, ever).
- **chrono advisory (RUSTSEC-2026-0543)**: unchanged — no fixed version exists
  ("No fixed upgrade is available!"), chrono is a transitive sqlx dep;
  `make audit` stays green (allowed unmaintained warning). Tracked for a future
  phase (bump or ignore-list decision).
- **Phase 26 handoff** — (1) the profile's contribution-history query
  (`handlers/profile.rs`) is the natural place to surface favourites (the
  profile already joins statements per author); (2) HYGIENE CANDIDATE:
  `scripts/e2e.sh` carries the `DOCKER_BUILDKIT=0` fallback for sandboxed
  sessions where `~/.docker/buildx/activity` is not writable (buildx then dies
  on its "builder last activity" bookkeeping) — the same guard belongs in the
  Makefile `deploy-up`/`e2e` path so `make deploy-up` + `make smoke` work in
  sandboxed sessions too (found while running the smoke gate for this phase);
  (3) the `/u/[handle]` route fetches onMount only (no load functions — the
  repo's route convention; the profile re-fetches per navigation, like every
  other page).
- **Phase 34 handoff** — the authz matrix should cover
  `GET /api/users/{handle}/profile` (public — no auth; the 404 shape is pinned)
  + the two award paths (atomicity/idempotency pins live in phase25.rs).

### Phase 26 — Favourites & collections — ✅ Done

**Scope**: problem organisation (roadmap 4) — favourites (heart + toggle
API + `?favourited=true` browse filter + `GET /api/me/favourites`) and
collections (owner-ordered statement lists: CRUD + items + reorder +
`/collections` + `/collections/{slug}` pages + "Add to collection" on
statement pages + official collections).

**Done**
- **Migration 0013 (additive)** — `favorites` (UNIQUE (user_id,
  statement_id) + `favorites_statement_idx` for the filter), `collections`
  (owner CASCADE; `collection_visibility` enum public/private — the repo's
  enum convention; `is_official` + the `NOT is_official OR visibility =
  'public'` CHECK; `updated_at` trigger), `collection_items` (GAP-ALLOWING
  `position` — a sort key, UNIQUE only on (collection_id, statement_id);
  `(collection_id, position)` index). Statement deletion CASCADEs
  favourites/items (collections survive with empty lists — the Phase 17
  delete rule makes a favourited statement deletable only rarely; CASCADE
  is the simple correct shape); owner deletion CASCADEs collections/
  favourites (the documented user-CASCADE stance). Staged-on-data proof +
  contract pins (`schema.rs`, 18 tests).
- **Favourites** — `POST /api/statements/{slug}/favourite` (toggle; auth;
  idempotent; returns the NEW state; EXISTS + ON CONFLICT race-safe — a
  lost insert race answers `true`, the UNIQUE constraint is the invariant,
  never a 500), `GET /api/me/favourites` (paginated; published+open only —
  a takedown never resurrects; public DTOs + `favourited_at`), the state
  FOLDED INTO the statement detail DTO (`is_favourited`, best-effort auth,
  anonymous = false — no separate endpoint, the spec's recommendation).
  Browse `?favourited=true` (combines with every filter; **anonymous →
  EMPTY page (200)** + a UI sign-in hint — a shared/crafted URL must never
  error the public browse page; invalid values → 400, the strict-API /
  forgiving-page split). Heart on statement pages (server-authoritative
  toggle — the response IS the new state; inline SVG; both themes; mobile)
  + "Favourites only" browse control — **through the `createBrowseUrlSync`
  guard** (the Phase 22 inheritance rule: the filter rides the same URL
  state, never a direct `page.url` comparison; browse-state.ts
  parse/build/API-query/isDefaultView extended + unit-tested).
- **Collections** — `GET /api/collections` (visibility-filtered: public +
  official for everyone, own incl. private when authed; official-first
  then newest), `POST` (slug user-chosen or auto — the statement shape;
  `is_official` **curator/admin-only**, 400 otherwise — no silent
  downgrade), `GET /{slug}` (private → **404 for non-owners** — existence
  hidden, the documented 404-vs-403 choice, pinned shape-identical to the
  missing-collection error), owner `PATCH` (title/description/visibility)
  + staff-only `is_official` (forces public; staff can't flag others'
  PRIVATE collections — 404, they can't see what they can't flag), owner
  `DELETE` (items cascade), items `POST` (append or explicit position;
  duplicate → 409; published+open statements only — never create invisible
  items), item `DELETE`, `PUT …/items/order` (the FULL visible list →
  renumbered 0..n-1 in one transaction; wrong-set/duplicate → 400; hidden
  items keep their positions). Non-owner mutations: **403 public / 404
  private** (the existence-hiding split). Item visibility: the items list
  + `item_count` show published+open only — a takedown never resurrects
  through a collection, a draft never leaks through a public one; hidden
  rows survive (only statement DELETION cascades) and reappear in place on
  republish. Bounds: title ≤120, description ≤2000, slug 3–64 (the
  statement rules).
- **Collection pages** — `/collections` (kit cards; Official/Private/Yours
  badges; EmptyState; create modal) + `/collections/{slug}` (ordered items
  linking to statement pages; owner controls: add-by-slug / up-down
  reorder / edit modal / delete-confirm; the `is_owner` flag rides the DTO
  — no me() needed) + "Add to collection" modal on statement pages (the
  caller's collections with membership toggles + create-new-and-add). Nav
  "Collections" link (public surface — outside the isAuthed block, like
  Browse). **Profile UNCHANGED** (the spec's recommendation — collections
  have their own pages; the Phase 25 handoff said favourites could surface
  on the profile LATER — deliberately not taken this phase).
- **Buildx hygiene (the Phase 25 handoff)** — the `DOCKER_BUILDKIT=0`
  fallback mirrored into the Makefile (`BUILDX_GUARD`, the SAME recipe line
  as the build — the export only lives for its shell) on deploy-up /
  deploy-migrate / deploy-seed; `make deploy-up` + `make smoke` verified in
  a sandboxed session (`~/.docker` not writable → the note fires → both
  pass). CONDITIONAL by design — CI (writable `~/.docker`) keeps the
  default buildx path.
- **Tests** — `phase26.rs` (**25**: 18 in-phase + 5 reviewer round-1 pins +
  2 fix pins): toggle round-trip + detail/list state + per-caller views;
  auth 401s; draft/unknown 404s; browse filter (combinatorics, anonymous
  empty, invalid 400); favourites scope (unpublished/closed leave the list,
  republish/reopen restores — rows survive); collection CRUD + slug/text
  rules; visibility (private 404 = the missing shape; list filtering);
  owner-only mutations (403/404 split); items (append/gap/duplicate 409/
  draft 404/negative 400/remove 404/reorder + wrong-set & duplicate 400s);
  item visibility (unpublish hides, row survives, republish restores);
  official (staff-only create/patch, contradiction 400, forces public,
  staff can't flag others' private, anonymous visibility); statement-
  deletion CASCADE; leak scan (no hidden data through favourites/
  collections). **Reviewer round-1 pins (5)**: stranger×official-flag
  leak-safe authz ORDER, closed statements leave the favourites list AND
  the browse filter, owner-can-favourite-own-closed, reorder-preserves-
  hidden-positions, concurrent-toggle race (no 500, no duplicates,
  response/state agreement). `schema.rs` 0013 staged test. Vitest **158**
  (+favourites filter parse/build/API-query/default-view). E2E **15/15**
  (NEW `collections.spec.ts` — heart → browse filter → create → add →
  visit → remove → delete; ~10s; API setup after the UI register).
- **Review fixes (round 1, findings 1 + 2)** — (1) the favourite-toggle
  **existence oracle** CLOSED: `toggle_favourite`'s published-only lookup
  would let any authenticated user probe closed-statement existence (200 vs
  404) while the detail endpoint hides closed existence from non-owners
  (Phase 18) — the toggle now applies the same rule: closed + non-owner →
  the shape-identical 404 (owner path + open statements unaffected);
  pinned by `favourite_toggle_closed_statement_404s_for_non_owners`
  (the reviewer's owner pin stays green). (2) the auto-generated
  collection **slug truncation**: the `-2`..`-500` collision suffix can
  exceed the 64-char cap — the candidate is truncated to the cap BEFORE the
  uniqueness check (the check runs on exactly what gets inserted; the n >
  500 guard is the exhaustion backstop); pinned by
  `auto_generated_collection_slug_stays_within_the_cap`.

**Key files**: `migrations/0013_favourites_collections.sql`,
`apps/api/src/handlers/{favourites,collections,statements,mod}.rs`,
`apps/api/src/{models,lib}.rs`, `apps/api/tests/{phase26,schema}.rs`,
`apps/web/src/lib/{browse-state,browse-state.test,types}.ts`,
`apps/web/src/lib/components/{FavouriteToggle,AddToCollectionModal}.svelte`,
`apps/web/src/routes/{+layout,statements/+page,statements/[slug]/+page}.svelte`,
`apps/web/src/routes/collections/{+page,[slug]/+page}.svelte`,
`apps/e2e/tests/collections.spec.ts`, `Makefile`, `AGENTS.md`

**Verify by**:
```sh
make lint && make test          # 464 cargo tests (phase26 25, schema 18)
make web-check && make web-test # svelte-check 0/0 + build; 158 vitest
make e2e                        # 15/15 incl. the collections spec
make smoke                      # register → publish → upload → 100% (buildx guard)
# manual: /statements → heart a statement → "Favourites only" (URL
#   ?favourited=true — shareable; back/forward walks it) → /collections →
#   New collection → statement page "Add to collection" → collection page
#   (reorder arrows, remove, edit, delete) vs the anonymous read-only view
```

**Notes / gotchas**
- **`StatementDetail.id` + `CollectionItem.statement_id` are new public
  fields** (UUIDs — not secret; the slug stays the public identifier and
  grants the same access). The items endpoints are statement_id-keyed (the
  spec's shape), so the owner's UI needs them; the leak-scan test pins that
  nothing hidden rides along.
- **The browse filter's placeholder order**: the favourites bind is `$4`
  and LIMIT/OFFSET moved to `$5/$6` — sqlx binds POSITIONALLY, so the COUNT
  query (binds $1..$4 only) and the items query must agree (a `$6`
  favourites predicate 500'd the count during development; the phase tests
  pin it now).
- **Favourites scope vs toggle asymmetry (documented, review-signed)**: the
  toggle accepts any `status='published'` statement — closed keeps that
  status, so the OWNER can still toggle from the owner-only detail (the
  reviewer's pin), and closed + NON-OWNER is the Phase 18 404 (the review
  fix above); the favourites LIST shows published+open only (the row
  survives; it reappears on reopen).
- **Reorder validates against the VISIBLE set** — hidden items (unpublished/
  closed) keep their positions untouched (gaps allowed; they reappear in
  place on republish — the reviewer's pin); the UI can only ever send the
  list it renders (the full-list PUT is the documented shape).
- **`is_owner` decodes via `COALESCE(c.owner_id = $1::uuid, FALSE)`** — the
  caller id is ALWAYS bound ($1; NULL anonymous → FALSE); a plain `=` would
  decode NULL into a non-Option bool.
- **The buildx guard is a VARIABLE, not a recipe line** — the export only
  lives for its shell, so guard + build share ONE recipe line (a `define`
  on a separate line silently wouldn't reach docker compose). e2e.sh keeps
  its own guard (harmless double). CONDITIONAL: CI keeps buildx (writable
  `~/.docker`).
- **The AddToCollection modal's membership is an N+1 on open** (list →
  per-collection details) — acceptable for personal collection counts; a
  membership-by-statement endpoint is a future optimisation (documented).
- **Collection creation is not rate-limited this phase** (owner-gated,
  cheap — the Phase 10 limiter is available if abuse shows).
- **The e2e collections spec sets the statement up via the API** (login
  after the UI register — the `request` FIXTURE is itself an
  APIRequestContext; the top-level `request.newContext()` factory is for
  non-test code) and uses ONE `page.once('dialog')` handler (two would
  double-accept the delete confirm).
- **New source files chmod 644** (the Phase 17/20 umask gotcha recurred via
  the write tool — applied; the runtime image only carries generated
  artifacts + 644 migrations, so the pre-existing 600-mode test files never
  reach the image).
- **chrono advisory (RUSTSEC-2026-0543)**: unchanged — no fixed version
  exists; `make audit` stays green (allowed unmaintained warning). No
  dependency changes this phase (`make audit` not re-run).
- **Phase 27 handoff** — the rate-limiter keys (`rate_limit_configs`) are
  the pattern for the discussion cooldown/daily cap; the soft-delete +
  report/flag shapes parallel `curation_comments` (Phase 24) and the
  phase-18 admin queue; `discussion_comments` rides the same sanitized
  markdown renderer.
- **Phase 33 handoff** — the official "Starter pack" collection seeds via
  the admin identity (`is_official` is already staff-settable); the
  seed-content binary should upsert by slug like the admin seed.

### Phase 27 — Discussions & community moderation — ✅ Done

**Scope**: per-statement discussion with abuse controls (roadmap 4) — the
statement comment thread (two-level threading, soft-delete, sanitized markdown,
pagination), per-user rate limits (cooldown + daily cap on the Phase 10
limiter), the report/flag flow feeding the moderator/admin queue (the Phase 18
admin surface), and soft-delete by comment author + moderators/admins.

**Done**
- **Migration 0014 (additive)** — `discussion_comments` (statement/user FK
  CASCADE, `parent_id` self-FK CASCADE, body markdown 1..=10 000 CHECK,
  soft-delete `deleted_at`/`deleted_by` SET NULL; `(statement_id, created_at)`
  + `(parent_id)` indexes) + `comment_reports` (comment/reporter FK CASCADE,
  reason ≤2 000 CHECK, `comment_report_status` enum pending/resolved/dismissed,
  `resolved_by` SET NULL, `UNIQUE(comment_id, reporter_id)`, status index) +
  the two rate-limit keys. Statement deletion cascades comments+reports (the
  report cascade chains through `comment_id`); user deletion cascades both (the
  Phase 26 user-CASCADE stance — unobservable, no user-delete path).
  Staged-on-data proof + contract pins (`schema.rs`, 19 tests).
- **Comments API** — `GET/POST /api/statements/{slug}/comments` +
  `DELETE .../comments/{id}`. Visibility FOLLOWS THE STATEMENT (published →
  everyone incl. anonymous readers; closed → owner-only 404; draft → 404);
  posting requires open (409). TWO-LEVEL threading enforced in the API (a
  reply's parent must be a top-level comment of the same statement —
  reply-to-reply 400, missing/cross-statement parent 404, existence not
  leaked). Soft-delete by the AUTHOR or MODERATOR/ADMIN (NOT curators — the
  documented divergence from the curation thread); in-scope-403 /
  out-of-scope+already-deleted-404; the body is retracted to null (the Phase 24
  pattern); "[deleted]" placeholders keep the thread's shape (replies under a
  deleted top-level survive). The Phase 13 sanitized renderer is the only
  render path (grep-pinned — no `{@html}` in the new components).
- **Rate limits** — `discussion_comment_cooldown_sec`=30 (the limiter's sliding
  window whose WINDOW IS THE COOLDOWN — budget 1/window; the key's value is its
  window in seconds, passed per check via the new
  `SlidingWindow::check_with_window`) + `discussion_comment_per_day`=50 (fixed
  24 h window, budget from config). Validation before the budget (the Phase 24
  ordering — a 400/404 costs nothing); the cooldown is checked before the daily
  cap. Reports are NOT rate-limited beyond the UNIQUE constraint (documented).
- **Report/flag flow** — `POST .../comments/{id}/report` (auth; reason ≤2 000;
  self-report 400; duplicate 409 incl. the insert race — never a 500).
  Moderator/admin queue `GET /api/admin/comment-reports?status=` (paginated,
  oldest-first FIFO, 403 for plain users) + `POST
  .../comment-reports/{id}/resolve` (`resolve` = upheld → soft-delete the
  comment + mark resolved; `dismiss` = rejected → the comment stays + mark
  dismissed; both set resolved_by/resolved_at + an audit event, committed
  atomically; pending-only 409). Admin UI "Comment reports" section (kit Table
  + status filter + Pagination + Resolve/Dismiss, confirm on the destructive
  resolve).
- **Discussion UI** — new `DiscussionThread` (the documented choice over
  generalizing `CommentThread`: statement-scoped vs request-scoped, two-level vs
  flat, paginated vs badge-driven). The statement-scoped two-level thread: reply
  affordance on top-level comments only, post box, soft-delete affordance,
  "[deleted]" placeholders, per-comment Report modal, kit Pagination, sanitized
  `Markdown`; kit + tokens + both themes + mobile. Embedded on the statement
  page (anonymous → sign-in prompt; closed → read-only).
- **Tests** — API `phase27.rs` **17** + `phase27_review.rs` **4** (the
  reviewer's round-1 pins, kept in-tree) + `schema.rs` 0014 + `admin.rs` seeded
  keys 6→8 + `throttle.rs` unit; Vitest **166** (+8 DiscussionThread
  mount/sanitization, incl. the round-1 no-post-box pin); E2E **16/16** (NEW
  `discussions.spec.ts`: post w/ XSS vector → reply → report → admin resolves →
  "[deleted]" + surviving reply + audit). **Workspace suite 487, 0 failed**
  (483 without the reviewer's 4).
- **Review fixes (round 1, findings 1 + 2)** — (1) the wrong-statement DELETE
  probe in `comment_soft_delete_rules` reused an already-soft-deleted comment
  (its 404 could not distinguish the statement-MISMATCH branch from the
  already-DELETED branch) — the probe now uses a LIVE comment (a fresh user
  posts it), pinning the mismatch branch unambiguously in-suite; the reviewer's
  `phase27_review.rs` pins the same branch independently (both kept). (2) a
  draft-owner (or a stale page whose statement was unpublished) could see a
  post box that 404s on submit (the API 404s draft discussions even for the
  owner — correct per spec) — the discussion section is now gated on
  `status === 'published'` (a non-published statement never renders a post
  box), the component suppresses the post box when the thread 404s
  (`unavailable`), and a post/reply 404 self-heals to that state; the
  closed→owner-only read-only behavior is unchanged. Pinned by the new vitest
  (no post box on a 404 thread) + the reviewer's draft-404 API pin.
- **Scope-adjacent fix** — the admin page's `loadAll` discarded the
  `loadStatements()` result (the Statements table only populated after a
  filter/page interaction); it now captures the Statements + Comment-reports
  results so both render on first visit (the queue had to). Both endpoints are
  admin+moderator, so a moderator is never 403'd.

**Key files**: `migrations/0014_discussions.sql`,
`apps/api/src/handlers/discussions.rs`,
`apps/api/src/{rate_limit,models,state,audit,lib}.rs`,
`apps/api/src/auth/throttle.rs`,
`apps/api/tests/{phase27,phase27_review,schema,admin}.rs`,
`apps/web/src/lib/components/DiscussionThread.svelte` (+test),
`apps/web/src/lib/types.ts`,
`apps/web/src/routes/{admin,statements/[slug]}/+page.svelte`,
`apps/e2e/tests/discussions.spec.ts`

**Verify by**:
```sh
make lint && make test          # 487 cargo tests (phase27 17, phase27_review 4, schema 19)
make web-check && make web-test # svelte-check 0/0 + build; 166 vitest
make e2e                        # 16/16 incl. the discussions spec
make smoke                      # reviewer re-ran: register → publish → upload → 100%
# manual: a published statement page → Discussion section → post a comment
#   (markdown) → Reply → Report (reason modal) → /admin "Comment reports" →
#   Resolve (confirm) → the comment shows "[deleted]", the action is audited
```

**Notes / gotchas**
- **Visibility follows the statement** (documented): the discussion is visible
  exactly where the statement is visible; posting requires open (409). The
  admin queue is role-gated only — a moderator can action reports on a closed
  statement's comments through the queue even though the statement-scoped
  surface is owner-only.
- **Soft-delete retracts content** (body → null) and keeps the row; replies
  under a deleted top-level comment survive ("[deleted]" placeholder). A
  resolved report over an already-deleted comment is a no-op soft-delete (the
  report still closes).
- **The two Phase 27 rate-limit keys have DIFFERENT value semantics** —
  `discussion_comment_cooldown_sec`'s value is its WINDOW (seconds),
  `discussion_comment_per_day`'s value is its BUDGET. **Future generic
  rate-limit tooling must not assume "value = budget"** (every Phase 10 key is
  a budget). The cooldown's window is read per check
  (`SlidingWindow::check_with_window`); the admin rate-limit editor's 1..1000
  bound applies to both, so the cooldown is capped at ~16.7 minutes (1 000 s).
- **The limiter is in-memory per process** (the Phase 10 stance): the discussion
  cooldown/daily cap inherit it — per-replica windows, reset on restart.
  Acceptable for the single-process self-hosted topology; the limit is always
  enforced, never spoofable.
- **Curators are NOT moderators on the discussion** (the public surface gets
  the Phase 18 moderator/admin pair) — a curator deleting a comment gets 403.
- **Two-level depth is API-enforced** (the DB self-FK is CASCADE); the UI
  offers "Reply" on top-level comments only.
- **The queue is oldest-first** (FIFO — reports aren't starved); the admin
  statements/audit lists stay newest-first.
- **Request DTOs follow `deny_unknown_fields`** (the repo's typed-contract
  convention) — Phase 28+ request DTOs should do the same.
- **New source files chmod 644** (the Phase 17/20 umask gotcha) — applied.
- **chrono advisory (RUSTSEC-2026-0543)**: unchanged — no dependency changes
  this phase; `make audit` stays green (allowed unmaintained warning; the
  reviewer re-ran it).
- **Phase 34 handoff** — the authz matrix should cover the five new endpoints
  (the scope 404s/403s are pinned in phase27.rs + phase27_review.rs); the
  sanitized-renderer line (no `{@html}` outside `Markdown.svelte`) is
  grep-pinned.

### Phase 28 — Tags & difficulty ratings — ✅ Done

**Scope**: problem metadata (roadmap 5) — the tag vocabulary (authors
assign/create; curators adjust on approval), difficulty ratings (1–5,
author-set), browse filters + tag pages (`/tags/{slug}`) + statement badges.

**Done**
- **Migration 0015 (additive)** — `tags` (name UNIQUE + 1..=50 CHECK — the
  documented cap, auto-generated slug UNIQUE — the `/tags/{slug}` route key,
  `lower(name)` unique index = the case-insensitive-dedup invariant,
  created_at; NO updated_at — tags are immutable this phase: no update or
  delete endpoint), `statement_tags` (both FKs CASCADE, UNIQUE pair,
  indexes on both FKs), `statements.difficulty` (smallint nullable, CHECK
  1..=5, no backfill). Documented stances: a deleted statement cascades its
  LINKS (the tags survive — shared vocabulary); tags are NEVER DELETED in
  this phase (no delete endpoint; an unused tag just sits). Staged-on-data
  proof + contract pins (`schema.rs`, 20 tests).
- **Tagging API** — the create/update statement endpoints accept
  `tags: string[]` (names): trimmed, case-insensitively deduped (first
  casing canonical), capped ≤10 distinct / ≤50 chars (400s); missing tags
  CREATED (assign-or-create — `lower(name)` match, slug collision suffixes,
  ON CONFLICT + re-resolve races never 500). The PUT is a FULL REPLACEMENT
  (omitted/empty clears — the generator_source stance). `GET /api/tags`
  (name/slug/statement_count — the count follows the BROWSE VISIBILITY rule)
  + `GET /api/tags/{slug}` (404 unknown). Every statement DTO carries
  `tags` (name + slug — the shared SUMMARY_COLUMNS rule:
  browse/favourites/collection-items/author-list never drift). **Curator
  override**: the approve path accepts optional `tags` — Some REPLACES the
  author's set atomically with the approval (empty clears), None keeps;
  reject ignores it.
- **Difficulty** — author-set 1..=5 nullable (400 outside); rides the public
  DTOs; the update replaces (null clears).
- **Browse filters** — `?tag=` (SLUG only — the route key; unknown slug →
  the documented EMPTY page, the Phase 26 favourites-anonymous precedent),
  `?difficulty=` (1..=5; invalid 400 — the language/sort strictness),
  `?sort=` gains `difficulty` (ascending, NULLS LAST). **Both filters + the
  sort option ride `createBrowseUrlSync`** (the Phase 22 inheritance rule —
  browse-state.ts parse/build + the guard; the guard-inheritance unit test
  pins it). UI: tag PICKER fed by /api/tags + difficulty select + the sort
  option; shareable URL state like every filter.
- **Tag pages** — `/tags/{slug}`: the reused browse stretched-link card, the
  tag's name + statement count, EmptyState for none, the repo's client-side
  not-found card for an unknown slug. NO pagination (the API's 100-per-page
  max + a truncation note — documented). The `/tags` index is SKIPPED (the
  spec doesn't require it; the pages are linked from the statement badges +
  the browse tag filter).
- **Statement badges** — the statement page: difficulty badge + the FULL tag
  set (linked to /tags/{slug}); the browse cards: difficulty + up to 3 tags
  + "+N more" (the documented split; the tag links sit above the
  stretched-link overlay).
- **Authoring UI** — `TagInput` (new shared component: chips + suggestions
  fed by /api/tags + free-text CREATE; keyboard nav; cap/name bounds
  mirrored client-side; case-insensitive dedup mirror). StatementForm:
  TagInput + difficulty Select (Unset/1–5), prefilled on edit. The curation
  review page: reviewer-gated tag editor seeded from the author's tags —
  the approve decision carries the set as the authoritative override (the
  Phase 24 checklist pattern); the decision body is now the typed
  `CurationDecisionRequest`.
- **Review fixes (round 2 — the Unicode case-variant 500)** — review found
  (and pinned RED-first, `phase28_review.rs` ×2, kept in-tree as the
  regression guard): `normalize_tag_names` dedups with ASCII-only folding,
  but the DB's `lower(name)` folds NON-ASCII case under en_US.utf8
  (`lower('Ä') = lower('ä')`) — a request carrying ["Ä", "ä"] resolved both
  names to the SAME tag id and the plain link INSERT hit UNIQUE
  (statement_id, tag_id) → **500**. Fixed with **id-level dedup in
  `resolve_tag_ids`** (first occurrence wins — the collapse semantics: one
  tag, first casing canonical) as the primary fix + **`ON CONFLICT
  (statement_id, tag_id) DO NOTHING`** on the link insert as the
  belt-and-braces backstop; the shared helpers cover all three callers
  (create/update/approve). The same pass added the **stable `lower(name)`-
  sorted resolution** — deterministic lock ordering, closing the concurrent
  speculative-insert deadlock edge the reviewer flagged (Postgres would
  otherwise detect + abort one transaction; no corruption either way). The
  pins assert the documented collapse on BOTH the create and PUT paths +
  the cross-casing reuse of an existing tag (unregressed).
- **Tests** — API `phase28.rs` **18** + `phase28_review.rs` **2** (the
  reviewer's pins) + schema 0015 + Vitest **177** (+3 browse-state incl. the
  guard-inheritance pin, +8 TagInput) + E2E **17/17** (NEW `tags.spec.ts`:
  author w/ chips + difficulty → badges → tag page → not-found → browse
  filters + sort, URL-shareable). **Workspace suite 508, 0 failed** — 506
  (the round-1 tree) + the 2 review pins (recorded at 508 per the reviewer:
  the pins are part of the phase's suite).

**Key files**: `migrations/0015_tags_difficulty.sql`,
`apps/api/src/handlers/tags.rs`,
`apps/api/src/{models,validation,lib}.rs`,
`apps/api/src/handlers/{statements,curation}.rs`,
`apps/api/tests/{phase28,phase28_review,schema}.rs`,
`apps/web/src/lib/components/TagInput.svelte` (+test/fixture),
`apps/web/src/lib/{types,browse-state,browse-state.test}.ts`,
`apps/web/src/lib/components/StatementForm.svelte`,
`apps/web/src/routes/{statements,statements/[slug],tags/[slug],curation/[id]}/+page.svelte`,
`apps/e2e/tests/{tags.spec.ts,helpers.ts}`

**Verify by**:
```sh
make lint && make test          # 508 cargo tests (phase28 18, phase28_review 2, schema 20)
make web-check && make web-test # svelte-check 0/0 + build; 177 vitest
make e2e                        # 17/17 incl. the tags spec (green on the round-1 tree;
                                #   the round-2 diff is API-level, pinned, behavior-neutral)
make smoke                      # register → publish → upload → 100% (round-1 tree)
# manual: /statements/new — assign a NEW tag (chips) + difficulty →
#   publish → the statement page badges → click a tag badge → /tags/{slug}
#   (name + count + the card) → /statements — the tag + difficulty filters
#   + the difficulty sort (shareable URLs) → the curation review page's
#   tag editor (curator) → approve with the adjusted set
```

**Notes / gotchas**
- **The tag filter takes SLUGS only** (the `/tags/{slug}` route key) — names
  are not accepted (deterministic identifier; every UI control writes
  slugs). An unknown slug answers the EMPTY page (the favourites-anonymous
  precedent), never a 400.
- **Case-insensitive dedup is DB-enforced** — `lower(name)` unique index;
  the API matches on `lower(name)` and stores the canonical (first) name.
  "Algorithms"/"algorithms" can never coexist, even under a race.
- **GENERAL LESSON (the round-2 fix) — ASCII-fold vs the DB's `lower()`**:
  `normalize_tag_names` folds ASCII only (`eq_ignore_ascii_case`), but the
  DB's collation folds NON-ASCII case too — a name-based dedup at the API
  layer must NEVER assume its folding matches the DB's. The robust layer is
  the RESOLVED-IDS dedup in `resolve_tag_ids` (what the DB actually matches
  on), with the UNIQUE constraint as the invariant backstop — the Phase 26
  favourites stance. Any future name-keyed dedup (handles, slugs, …) should
  dedup at the resolved-key layer, not the input layer.
- **Exotic folding note (no action)** — the lock-ordering sort key is Rust's
  `to_lowercase()`, while the DB match is Postgres's `lower()`; for exotic
  characters (e.g. `İ`/`i`) the two foldings may not agree exactly. Deadlock
  safety holds for ANY deterministic order, and the canonical casing is
  decided by the DB's `lower(name)` match — so the mismatch is benign;
  recorded for future reference only.
- **The PUT is a full replacement for tags/difficulty** (the
  generator_source stance): an omitted/empty `tags` list or null
  `difficulty` CLEARS them. The authoring form always sends both fields.
- **The curator override is Some-replaces / None-keeps** — `Some([])` clears
  explicitly; the reject path ignores the field. The override is atomic
  with the approval (a 409'd approval changes nothing).
- **Tags/difficulty are OUTSIDE the Phase 19 revision snapshot** — the diff
  tracks the statement text/subtasks/reference solutions (the snapshot's
  fixed shape); tag edits are not revision-diffed.
- **`statement_count` follows the browse visibility rule** (published +
  open) — the count always matches what the tag page + the `?tag=` filter
  list (drafts/closed never surface).
- **Tags are immutable / never deleted this phase** — no update or delete
  endpoint (DELETE on `/api/tags/{slug}` answers 405; the tag survives);
  the tag pages render a zero count for an unused tag. A future rename/gc
  feature is a deliberate additive change.
- **The tag page has no pagination** — one fetch at the API's 100-per-page
  max + a truncation note (a >100-statement tag is far beyond scale; the
  browse page owns pagination for the general case). Documented stance.
- **The browse ListQuery structs stay LENIENT** (the Phase 22/26 convention);
  the REQUEST DTOs stay strict (`deny_unknown_fields` — the Phase 27
  handoff). Deliberate split, documented.
- **New source files chmod 644** (the Phase 17/20 umask gotcha) — applied.
- **chrono advisory (RUSTSEC-2026-0543)**: unchanged — no dependency changes
  this phase; `make audit` not re-run (the lockfiles are untouched).
- **Phase 33 handoff** — the seed-content binary should give the seeded
  statements tags/difficulty (the spec's "tags/difficulty" seed item); the
  tag vocabulary + endpoints are ready for it.

### Phase 29 — Leaderboards — ✅ Done

**Scope**: competitive rankings (roadmap 5) — `scores` best+latest tracking
(`GREATEST` in `upsert_score`), `users.leaderboard_opt_out` + the /account
setting, the per-statement leaderboard API (top N by best,
earliest-achieved tie-break, "your rank") + the global leaderboard
(documented sum-of-bests formula), leaderboard cards on statement pages +
the `/leaderboards` page — public by default, opt-out honored (self/admin
views excepted).

**Done**
- **Migration 0016 (additive)** — `scores`: the cached columns RENAMED onto
  the Phase 29 vocabulary (`aggregate_pct → latest_score`,
  `computed_at → latest_achieved_at` — data-preserving; the worker's
  `upsert_score` is the SOLE writer, updated in-phase) + `best_score`
  (DOUBLE PRECISION, CHECK 0..=100) + `best_achieved_at` (TIMESTAMPTZ)
  added. Backfill (nullable-first → UPDATE → SET NOT NULL — a forgotten
  backfill can never silently zero rows): `best_score = latest_score`,
  `best_achieved_at = latest_achieved_at` (the cached score WAS the best;
  computed_at is the only achievement time ever recorded — scores has no
  created_at). Index `scores_statement_best_idx (statement_id, best_score
  DESC, best_achieved_at ASC)` — the per-statement board's exact order;
  the global board reuses it for its statement-side filter (boards computed
  live per request — no materialized view, documented).
  `users.leaderboard_opt_out BOOLEAN NOT NULL DEFAULT false`. Staged-on-data
  proof + contract pins (`schema.rs`, `migration_0016_...`: backfill values,
  column types/NOT NULL, old names gone, CHECK rejects 101/-1, opt-out
  default, index shape, additive-ness).
- **Best tracking** — `upsert_score` (the sole `scores` writer — the API
  never writes scores; it recomputes submission aggregates live from
  judge_runs): the INSERT seeds BOTH (a first score is its own best); on
  conflict the latest ALWAYS updates, `best_score = GREATEST(best, new)`,
  and `best_achieved_at` moves ONLY when the best is strictly raised (ties
  keep the EARLIEST — the tie-break depends on it). Pinned by worker tests
  (`apps/worker/tests/leaderboard.rs` — deterministic via fixed seed
  timestamps) + the sandbox suite's cached-score pin (both latest AND best
  asserted for a first submission).
- **Opt-out** — `PATCH /api/me` accepts `leaderboard_opt_out` (absent = no
  change); the `User` DTO carries it (self/admin surfaces — register/login/
  me + the admin user lists; the PUBLIC profile DTO deliberately does NOT).
  Setting lives on `/account` (a "Leaderboards" card — account settings
  alongside handle/password). RULE (documented in the handler): public
  board rows exclude opted-out users; SELF VIEW — the caller's own row
  always rides `entries` (flagged `is_you`) + the `you` object (rank +
  scores), even opted out or off the top N; ADMINS see everyone (MODERATORS
  are NOT an exception holder — the documented narrowing, pinned by the
  reviewer's `phase29_review.rs`); RANKS NEVER MOVE (population-based —
  opt-out hides rows, never reshuffles others; rank gaps documented +
  tested).
- **Per-statement API** — `GET /api/statements/{slug}/leaderboard?limit=`
  (public; best-effort auth; default 10, 1..=50, else 400): top N by
  best_score DESC, tie-break best_achieved_at ASC, then handle ASC (full
  determinism). DTO: `entries` (rank/handle/role/best_score/latest_score/
  best_achieved_at/is_you — leak-pinned: no user id/email), `you` (rank/
  best/latest/best_achieved_at/opted_out; null for anonymous AND the
  unscored), `participants`. Follows the statement's own visibility rule
  (published → everyone incl. anonymous; closed → owner only; draft/missing
  → 404 — the Phase 18 stance).
- **Global API** — `GET /api/leaderboards?limit=`. **FORMULA (documented —
  the handler module doc + this entry + the `/leaderboards` page note all
  agree)**: counted statements = `status='published' AND closed_at IS NULL`
  (the browse/profile visibility rule — takedown never resurrects
  standing); `total = SUM(best_score)` over the user's scores rows on them;
  ATTEMPTED-ONLY (the sum spans statements the user HAS a score on — no
  zero-row penalty for unattempted statements; users without a counted best
  are absent); tie-break: total DESC → `MIN(best_achieved_at)` ASC (the
  earliest best across counted bests — the same "earliest wins" philosophy,
  no submissions join) → handle ASC. DTO: entries (rank/handle/role/total/
  statements_scored/is_you) + you + participants. Same opt-out rule.
- **UI** — `StatementLeaderboard` card on statement pages (kit Table:
  rank/user/best/latest/best-achieved; your-rank strip + highlighted row
  via the kit Table's new additive `rowClass` prop; EmptyState "No scores
  yet"; opt-out note for the opted-out caller; sign-in prompt for anonymous
  + "score to get on the board" for the unscored; non-`user` role badges
  using the profile's documented tone mapping; handles link to
  `/u/{handle}`; mobile scroll wrapper). Card gated on
  `status === 'published'` (the discussion's gate — covers open-for-everyone
  + closed-for-owner). `/leaderboards` page (global board: rank/user/total/
  statements; your-rank strip; EmptyState with a browse CTA; formula note;
  participants line). Nav link **"Leaderboards"** (public surface — outside
  the isAuthed block like Browse/Collections). Token-driven, both themes,
  mobile-safe. `types.ts` in sync (5 new interfaces + the AuthUser/
  UpdateMeRequest fields).
- **Tests** — worker best/latest tracking (2), the 0016 schema contract
  (staged-on-data), API boards (7: ordering + tie-break, limit bounds,
  your-rank shapes, is_you, opt-out self/admin/exclusion + PATCH
  round-trip + rank-gap stability, visibility, the global formula incl.
  closed/draft exclusions + tie-break, leak key-set pins on both boards),
  the reviewer's moderator opt-out-exclusion pin (`phase29_review.rs` —
  workspace **519**), E2E `leaderboards.spec.ts` (fixture-driven: statement
  card + your-rank + `/leaderboards` + the opt-out round-trip through the
  REAL /account checkbox + the anonymous exclusion).

**Key files**: `migrations/0016_leaderboards.sql`, `apps/worker/src/db.rs`,
`apps/api/src/handlers/leaderboard.rs`, `apps/api/src/models.rs`,
`apps/api/src/handlers/auth.rs`,
`apps/web/src/lib/components/StatementLeaderboard.svelte`,
`apps/web/src/routes/leaderboards/+page.svelte`,
`apps/web/src/routes/account/+page.svelte`, `apps/web/src/lib/types.ts`

**Verify by**:
```sh
make lint && make test && make test-judging && make web-check && make web-test
make e2e    # leaderboards.spec.ts included (production stack, real judging)
cargo test -p prepass-worker --test leaderboard         # best/latest tracking
cargo test -p prepass-api --test phase29 --test phase29_review  # boards + opt-out
cargo test -p prepass-api --test schema migration_0016 # migration contract
```

**Notes / gotchas**
- **Renaming a column? Grep the OLD name across the WHOLE repo —
  INCLUDING env-gated tests.** The round-1 review caught exactly this:
  `apps/worker/tests/sandbox.rs::fetch_cached_score` still selected
  `aggregate_pct` — invisible to `make test` (the test is gated behind
  `PREPASS_RUN_DOCKER_TESTS=1`) but it broke `make test-judging`
  (sqlx 42703). Fixed in-phase (the helper now selects `latest_score,
  best_score` and asserts BOTH ≈ 100 for a first submission — the stronger
  pin the reviewer suggested). The judging suite is green (135).
- **Migration files MUST be mode 644** — the production image runs
  `migrate` as the non-root `app` user and `COPY` preserves the mode: a
  600-mode migration broke `deploy-up` during E2E (permission denied
  reading `/app/migrations/0016`). The same umask gotcha as the Phase 17/20
  source-file notes — now it also covers migrations.
- **The global formula is documented in THREE agreeing places** (the
  handler module doc — source of truth; this entry; the `/leaderboards`
  page note). The attempted-only choice + the MIN(best_achieved_at)
  tie-break are deliberate (the alternative — summing across ALL
  published+open statements — was considered and rejected: zero-row
  penalty).
- **The entries/`you` SQL pairs are kept in sync by TESTS only** (identical
  ORDER BY windows — a drift would desync ranks; the tests pin both sides).
  An optional shared-constants extraction is a possible follow-up; not done
  to keep this phase scoped.
- **Boards are computed live per request** (≤3 small indexed queries per
  statement board; one aggregate for the global board) — deliberate for
  this scale; `scores_statement_best_idx` serves both. Revisit only if
  boards get slow (no materialized view yet — documented).
- **`make smoke` not re-run in round 2** — the round-2 diff is test-only
  (`sandbox.rs`); smoke was green on the round-1 tree (the reviewer ran
  it). Same for `make audit` (no dependency changes; the chrono advisory
  stays tracked).
- **Phase 30 handoff** — `practice_sessions` TAG SUBMISSIONS
  (`practice_session_id`), NOT `scores`: the Phase 29 `scores` table stays
  the all-time best/latest cache (never session-scoped). Per-session
  per-problem bests need a SEPARATE aggregation over `judge_runs`
  (submission-tagged), not a read of `scores`.
- **Phase 34 handoff** — the authz matrix must cover the TWO leaderboard
  endpoints (`GET /api/statements/{slug}/leaderboard` +
  `GET /api/leaderboards`: public + best-effort auth, the opt-out
  self/admin rule); the boards' DTO key-set leak-pin pattern
  (`assert_entry_keys`/`assert_global_entry_keys` in `phase29.rs`) is the
  response-body scan pattern to reuse for the hidden-data leak scans.

### Phase 30 — Timed practice sessions — ✅ Done

**Scope**: self-paced timed practice (roadmap 5) — `practice_sessions`
(user, time budget, status) + `practice_session_items` (the FIXED pick);
flow: pick problems (browse/collection) → start → statement pages offer
"solve in this session" → submissions tagged `practice_session_id` →
session summary (per-problem best during session, elapsed time, scores);
lifecycle start/active/summary/abandon; self-paced (no synchronized start).

**Done**
- **Migration 0017 (additive)** — `practice_sessions`: user FK CASCADE;
  `time_budget_minutes` INTEGER CHECK 5..=480 (DECISION: MINUTES — the
  natural unit; the API 400s outside, the CHECK is the backstop); `status`
  Postgres enum `practice_session_status` (active/summary/abandoned — the
  repo's status-column convention); the ended_at lifecycle CHECK (active ⇒
  NULL, terminal ⇒ NOT NULL); `summary` JSONB (the store-on-end snapshot);
  the PARTIAL UNIQUE INDEX `WHERE status='active'` — **ONE ACTIVE SESSION
  PER USER** (DECISION: a new start while one is active → **409** "end or
  abandon your current session first"; auto-abandon considered + rejected —
  silently killing a running session destroys its in-flight state; the
  index is the race backstop, 23505 → the same 409); `(user_id,
  created_at DESC)` history index; the updated_at trigger.
  `practice_session_items`: both FKs CASCADE (the Phase 13/26 stance — a
  deleted statement's items vanish, the session survives with a shorter
  list); `position >= 0` dense 0..n-1 = the PICK ORDER, written once at
  start (the problems are FIXED — no add/remove endpoints exist); UNIQUE
  (session_id, statement_id); (session_id, position) index.
  `submissions.practice_session_id` nullable FK **SET NULL** + index
  (DECISION: a deleted session's submissions SURVIVE untagged — a
  submission is the user's work). **No session-delete endpoint** (DECISION:
  the summary IS the record; the FK stances are future-proofing). Staged-on-
  data proof + contract pins (`schema.rs` `migration_0017_...`: additive on
  a pre-existing submission, column shapes, the exact FK delete rules,
  bounds CHECK, one-active + its partiality, ended_at/position CHECKs,
  unique, trigger, jsonb→Rust-DTO deserialize); the enum-label lock + the
  fresh-DB table list extended.
- **Session API** (`handlers/practice.rs`) — `POST /api/practice/sessions`
  (auth; `time_budget_minutes` + `statement_slugs` 1..=20 — the documented
  cap; 400 empty/over-cap/duplicate; statements published+open → **404**
  otherwise, the collections-items convention; one transaction);
  `GET …/sessions/current` (**200 + null** when none — DECISION: not a 404,
  "no session" is a normal state the UI polls); `GET …/sessions/{id}`
  (owner-only — stranger/missing → the same **404**, existence hidden, the
  submissions convention); `POST …/end` (computes + STORES the summary;
  the `AND status='active'` UPDATE guard makes the transition race-safe —
  the loser 409s); `POST …/abandon` (NO summary — DECISION: the
  abandonment IS the record); `GET …/sessions` (paginated history, newest
  first, caller-scoped, carries the stored summary per row). Non-active
  transitions → 409 (terminal states are immutable).
- **Submission tagging** — the submit endpoint's OPTIONAL
  `practice_session_id` multipart text field (DECISION: explicit over
  derived — a derived tag would surprise users submitting outside the
  session; the server validates regardless, so the UI can't forge it).
  Validation runs BEFORE the rate limit + INSERT (the Phase 10
  anti-lockout ordering): malformed → 400; missing/not-the-caller's → 404
  (existence hidden); not ACTIVE → 409 (the lifecycle state rejects the
  tag); statement not in the session → 400; empty string → untagged.
  **Sessions TAG SUBMISSIONS, NOT `scores`** (the Phase 29 handoff — the
  all-time best/latest cache is untouched; per-session bests are a separate
  aggregation). Untagged submissions unaffected. The point-in-time race
  (session ended between validation and INSERT → the submission stays
  tagged but misses the snapshot) is documented + accepted (milliseconds,
  harmless — the submission remains tagged + visible).
- **The session summary** — computed on `end`, **stored** on the row
  (DECISION: store-on-end snapshot over live-compute — the summary is the
  session's record; submissions are immutable after judging, so the only
  thing the snapshot can miss is a submission IN FLIGHT at end time).
  AGGREGATION SOURCE (the Phase 29 handoff): a SEPARATE aggregation over
  `judge_runs` — never a read of `scores`. Each tagged submission's score =
  its LATEST judge run's aggregate (the results page's rule); the
  per-problem BEST = the highest such aggregate; ties keep the EARLIEST
  submission; unscored submissions (no run / failed run) count as ATTEMPTS
  only. Totals (documented): `total_score` = the sum of the per-problem
  bests (no best → 0 — an honest record); `average_score` = total over ALL
  session problems (the fixed set is the denominator); `problems_scored`;
  `attempts`; `elapsed_seconds` = started → ended. Per-problem rows
  snapshot slug/title/position (the record survives renames/deletes).
  Scores/titles only — owner-visible; no hidden-subtask data (the leak
  scan + key-set pins).
- **UI** — `/practice` hub (the active session card, or the start form:
  budget Input + 30/60/90/120 presets + the problem picker — search over
  the public list → Add → picked list → Start; the `?collection={slug}`
  prefill from the collections' "Practice these problems" button; the
  paginated history) + `/practice/sessions/{id}` (every state, the shared
  `PracticeSessionCard`: status badge, elapsed-vs-budget progress with the
  live tick + over-budget warning, the FIXED problem list with Solve
  links, the summary table + totals, End/Abandon with confirm). Statement
  page: the info Alert + the leading "Solve in this session" button when
  the caller's active session includes the statement. Submit page: the
  tagging checkbox (checked by default — declineable; the note explains
  the snapshot). Collections: "Practice these problems" (visible to
  everyone who can see the collection; the hub's auth gate handles the
  anonymous → `/login?next=` round-trip). Nav **"Practice"** INSIDE the
  isAuthed block (DECISION: sessions are private — unlike the public
  Browse/Collections/Leaderboards). Kit + tokens, both themes, 375px-safe
  (flex-wrap + table scroll wrappers).
- **Tests** — `phase30.rs` (**13**: lifecycle — start/items/one-active
  409/bounds/slug-rules incl. all-or-nothing + `deny_unknown_fields`;
  current/detail incl. per-caller isolation + 401; the summary ACCURACY
  over seeded judge_runs — latest-run-wins, superseded runs, tie→earliest,
  unscored attempts, cross-session + untagged decoys at 100 that never
  count, totals/average/problems_scored/attempts, backdated elapsed;
  abandon + terminal immutability both ways; history pagination/order/
  scope; the tagging round-trip through the REAL submit path (Redis-
  gated, the tests/submissions.rs pattern); the tag-validation rules +
  NO submission row on any reject; the FK stances — statement-delete
  cascade, session-delete SET NULL, unique). The 0017 schema contract
  (above). E2E `practice.spec.ts` (start via picker → statement-page
  offer → tagging checkbox → REAL judged 100% → end → summary
  100%/1-of-1/1 attempt → the abandon path → history order) + the
  reviewer's `practice-prefill.spec.ts` (**2** tests, kept in-tree: the
  `?collection=` prefill path — seeded via API, started from the prefilled
  problems — and the /practice routes at 375px; suite **21**).
- **Review + the two pre-commit fixes** — the review (all seven scrutiny
  points verified; SQL-injection + privacy + migration + summary-SQL
  audits clean) landed two small fixes in-phase: (1) the elapsed-tick
  double-count on the detail-page ERROR path (a failed end/abandon
  refetches the still-active session → the stale tick stacked on the fresh
  server baseline ≈ 2× true; self-healing, summary unaffected — FIXED: the
  tick effect reads the `session` prop so it re-runs on EVERY prop
  replacement and resets `tick = 0` before arming); (2) the summary-SQL
  timestamp-tie non-determinism (FIXED: `jr.id DESC` on the latest-run
  subquery + `ss.submission_id ASC` on the best LATERAL — fully
  deterministic; `best_score` was tie-independent either way). Verified:
  `make lint` + `make test` + `make web-check` + `make web-test` (177) +
  `make e2e` (**21/21**) + `make smoke` all green on the final tree.

**Key files**: `migrations/0017_practice_sessions.sql`,
`apps/api/src/handlers/practice.rs`, `apps/api/src/handlers/submissions.rs`,
`apps/api/src/models.rs`, `apps/api/tests/phase30.rs`,
`apps/web/src/routes/practice/+page.svelte`,
`apps/web/src/lib/components/PracticeSessionCard.svelte`,
`apps/e2e/tests/practice.spec.ts`, `apps/e2e/tests/practice-prefill.spec.ts`,
`apps/web/src/lib/types.ts`

**Verify by**:
```sh
make lint && make test && make web-check && make web-test
make e2e    # practice.spec.ts + practice-prefill.spec.ts (production stack)
cargo test -p prepass-api --test phase30               # lifecycle + tagging + summary
cargo test -p prepass-api --test schema migration_0017 # migration contract
```

**Notes / gotchas**
- **Phase 31 handoff** — contests tag submissions the SAME way
  (`submissions.contest_id`): the `validate_session_tag` shape in
  submissions.rs (owner → 404, window/state → 409, inclusion → 400,
  validated before the rate limit) is the reusable template — and the
  tagging race window (point-in-time validation vs the stored snapshot)
  recurs for contests; decide the stance there (the practice stance:
  documented + accepted, the submission stays tagged). The partial unique
  index + 409 pattern covers "one active participation per user" if the
  contest model needs it. Phase 32's standings compute LIVE over the
  window (not a stored snapshot) but can reuse the summary's aggregation
  shape (per-problem best over a submission set, the tie-break rules).
- **The summary SQL** (CTE + two LATERALs + ROW_NUMBER) pins three rules
  at once: latest-run-per-submission (`jr.id DESC` tie-break), MAX-per-
  problem, earliest-tie (`submitted_at ASC, submission_id ASC`).
  `phase30.rs::session_end_stores_an_accurate_summary` seeds a scenario
  for EACH (superseded run, 80/80 tie, 90-then-10 latest-wins) + decoys
  (other-session + untagged at 100 that never count).
- **Session items are NOT visibility-filtered after start** (the
  documented divergence from the collections rule): a session is the
  owner's PRIVATE surface — no public resurrection risk — and the problems
  are FIXED at start; a statement that leaves the public surface mid-
  session stays in the record (its Solve button simply stops being
  offered; the submit endpoint's own closed-409 stands).
- **The hub after `end`** shows the start form again (current → null —
  the API's current is active-only) + the history row; the summary is one
  click away (history → detail). Deliberate: the start form returning is
  the "you can practice again" signal.
- **Deferred review finding (follow-up candidate)** — the `?collection=`
  prefill SILENTLY TRUNCATES collections over 20 items (the session cap)
  to the first 20; a UX notice (or a cap decision) is a product call, not
  a bug — the current behavior is acceptable + the cap is documented.
- **New source files landed 600 twice** (the Phase 17/20 umask gotcha —
  this phase it also caught the migration-adjacent test + e2e files, not
  just sources); every file verified 644 before the gates. The production
  image's `migrate` runs as the non-root app user (the Phase 29 gotcha) —
  0017 is 644.
- **`make audit` not run** — no dependency changes (the chrono advisory
  stays tracked). `make smoke` WAS run (green) since the e2e stack left
  the sandbox images warm.

### Phase 31 — Contests: model, management & participation — ✅ Done

**Scope**: scheduled contests (roadmap 5, final category) — `contests`
(slug, title, description_md, starts_at/ends_at UTC, status
draft→published→finished/cancelled, creator, visibility) +
`contest_problems` (ordered); submissions tagged `contest_id` when inside
the window; management UI (creator/admin: create, schedule, add/remove
problems, publish, finish/cancel); contest pages (problem list, window
status, submit-during-window flow); public contest listing. Standings are
Phase 32 (NOT this phase).

**Done**
- **Migration 0018 (additive)** — `contests`: slug UNIQUE (3..=64 API-
  validated); the window CHECK (`ends_at > starts_at`; DECISION: a past
  window is ALLOWED at creation — a draft is just a record, the lifecycle
  gates participation); `status` Postgres enum `contest_status`
  (draft/published/finished/cancelled — the spec's lifecycle; finished +
  cancelled are TERMINAL); `creator_id` FK **RESTRICT** (DECISION: a
  contest is a RECORD — the community may have participated, tagged
  submissions reference it; CASCADE considered + rejected; no user-delete
  path exists today); `visibility` enum `contest_visibility` (DECISION:
  the repo's visibility-enum convention — collection_visibility — not a
  boolean; default public); the updated_at trigger.
  `contest_problems`: both FKs CASCADE; `position >= 0` (append = max+1
  or explicit — gaps allowed, the collection_items ordering shape); UNIQUE
  (contest_id, statement_id); (contest_id, position) index. DECISION: the
  problem set is MUTABLE while draft (the management surface adds/removes)
  and LOCKED at publish (the contest is live). `submissions.contest_id`
  nullable FK **SET NULL** + index (DECISION: a deleted contest's
  submissions SURVIVE untagged — the Phase 30 stance; moot — no delete
  path — but the safe one). **No contest-delete endpoint** (DECISION: the
  lifecycle IS the record; cancelled is terminal). Staged-on-data proof +
  contract pins (`schema.rs` `migration_0018_...`: additive on a
  pre-existing submission, column shapes, the exact FK rules — RESTRICT/
  CASCADE×2/SET NULL **exercised behaviorally**, both window CHECKs, slug
  + problem uniques, the position CHECK via a DISTINCT statement (so the
  pin is the CHECK, not the unique), indexes, trigger, enum labels); the
  enum-label lock + the fresh-DB table list extended.
- **Contest API** (`handlers/contests.rs`) — `POST /api/contests` (auth;
  DECISION: creator = CALLER — no admin "create for someone else" path;
  draft by default; slug explicit-or-generated (the collections' shape);
  window 400; duplicate slug 409; `deny_unknown_fields`); `GET
  /api/contests` (visibility-filtered PUBLIC listing — public for
  everyone, own + admin see all; published-first ordering; the card data
  only — status/window/problem-count, never hidden data; plain array, the
  collections convention); `GET …/{slug}` (visibility-enforced: private →
  creator/admin, 404 for others — existence hidden; the detail carries the
  ordered problems (public DTOs, published+open only — the collections
  item rule: a takedown must not resurrect) + the server-computed
  `window_state` (not_started/open/ended) + the caller's `you`
  participation); `PATCH …/{slug}` (creator/admin; 403 public / 404
  private for non-managers; EDIT RULES: draft fully editable, published →
  window+problems LOCKED (409) but title/description/visibility editable,
  finished/cancelled immutable (409); the slug never editable); `POST/
  DELETE …/problems` (draft-only; statement published+open → 404;
  duplicate → 409); `POST …/publish` (DECISION: the window must NOT have
  ended — `ends_at > now()` — "future or present"; the strict
  `starts_at >= now()` alternative REJECTED: it would strand a contest
  whose window opened moments before the click, and tagging already
  requires inside-window; mid-window publish allowed + documented);
  `POST …/finish` (DECISION: MANUAL — the auto-finish at `ends_at` is
  Phase 32's scope); `POST …/cancel` (terminal; finished/cancelled → 409).
  `GET /api/statements/{slug}/contests` — the statement-scoped LIVE-contest
  surface (published + inside window + includes the statement,
  visibility-filtered): the Phase 30 "solve in this session" parallel,
  statement-scoped instead of caller-scoped (participation isn't
  caller-bound). All transitions race-safe (status-guarded UPDATEs; the
  loser 409s).
- **Submission tagging** — the submit endpoint's OPTIONAL `contest_id`
  multipart field; `validate_contest_tag` follows the Phase 30
  `validate_session_tag` template: validated BEFORE the rate limit +
  INSERT (the Phase 10 anti-lockout ordering); malformed → 400; missing OR
  private-invisible-to-caller → 404 (the documented split — existence
  hidden); not published / outside the window → 409 (the lifecycle/window
  state); statement not included → 400; empty → untagged. **Contests TAG
  SUBMISSIONS, NOT `scores`** (the Phase 29/30 handoff — the all-time
  best/latest cache is untouched). DECISION: a submission may carry BOTH
  tags (session AND contest — the columns + consumers are independent;
  mutual exclusion rejected: cross-validation would 4xx legitimate
  submissions unresolvably). The point-in-time race (contest finished/
  cancelled between validation and INSERT) is documented + accepted (the
  Phase 30 stance; harmless — Phase 32 aggregates only in-window SCORED
  submissions).
- **UI** — `/contests` (kit cards: status badge Draft/Scheduled/Live/
  Ended/Finished/Cancelled + window text + problem-count + creator;
  EmptyState; the "Create contest" modal for authenticated users —
  datetime-local window with +1h/+4h defaults, client-side window
  validation) + `/contests/{slug}` (the window-status card — server
  `window_state` + a local countdown tick with a clock-skew guard (a
  baseline already ≤ 0 never arms the tick — no re-fetch loop; crossing
  zero re-fetches once); the ordered problem list (Solve when live+open,
  View otherwise); the management surface for `is_manager` — draft:
  edit/add/remove/publish/cancel, published: card-edit + finish/cancel
  (window+problems locked), terminal: frozen). Statement page: the
  "submit to this contest" offer (live + includes the statement — info
  Alert + secondary button → `/submit?contest={slug}`; "+N more" note;
  coexists with the Phase 30 session offer). Submit page: the contest
  tagging checkbox (checked by default, `?contest=`-pre-selected; both
  tags can ride one submission). Nav **"Contests"** OUTSIDE the isAuthed
  block (public surface — like Browse/Collections/Leaderboards). Kit +
  tokens, both themes, 375px-safe. `types.ts` in sync (11 interfaces);
  `Input.svelte` gained `datetime-local` (additive union extension).
- **Tests** — `phase31.rs` (**8**): create defaults + validation (incl.
  the typed-contract 422s — the repo's `deny_unknown_fields` convention);
  the transitions + the edit rules (publish window rule incl. mid-window
  allowed / fully-past rejected; finish/cancel terminality); visibility +
  the 403/404 authz split + the admin tier; problem management (draft-only,
  404/409 splits, ordering, lock); the tagging validation split — 409/
  400/404, NO submission row on any reject (the before-rate-limit
  ordering); the REAL-submit round-trip (the row carries contest_id;
  **`scores` NEVER touched — pinned**; untagged unaffected; BOTH tags;
  participation counts); the statement-scoped surface (live/inclusion/
  visibility filters, draft-statement 404, cancel drops it); the leak pins
  (recursive key-set scan + pinned detail/summary key sets). The 0018
  schema contract (above). E2E `contests.spec.ts` (**2** — the lean spec):
  the full lifecycle through the REAL UI (create modal → add problem →
  publish → statement offer → tagged REAL judged 100% → participation →
  cancel → terminal badge) + the /contests routes at 375px.
- **Review + the one in-phase test addition** — the review (all nine
  scrutiny points verified; SQL-injection + privacy audits clean) added
  ONE test: `contest_partial_window_patch_merges_and_validates` — the
  DRAFT partial-window merge (one side of the pair untouched) had no pin:
  the merged window is validated as a PAIR (a partial touch whose merged
  pair is inverted → 400 + NOTHING written; a valid partial touch → 200,
  the untouched side keeps its value). Workspace **542**.

**Carry-overs for Phase 32 (review findings — recorded, NOT fixed here)**
- **F1 — unguarded contest-mutation writes**: `update_contest` /
  `add_contest_problem` / `remove_contest_problem` lack status guards —
  they can race a concurrent lifecycle transition (a mutation landing
  between the load and the write of a publish/cancel). The reviewer's fix:
  add `AND status = $N` to the mutations' WHERE + map
  `rows_affected() == 0` to the existing 409 (the transitions' race-safe
  shape). Phase 32 carry-over (the contest handlers; the reviewer scoped
  it there — deliberately NOT touched in Phase 31).
- **F4 — the leaderboard e2e fragility (pre-existing, NOT a Phase 31
  regression)**: the global board renders the top 10 (`DEFAULT_LIMIT =
  10`, earliest-achieved tie-break) and `leaderboards.spec.ts`'s fixture
  scores LAST among 100.0-ties — on a PERSISTENT local volume (16+
  accumulated scored users) the fixture lands at #17, outside the rendered
  rows (the first Phase 31 e2e run proved it: `Your rank: #17 — total
  100.0%` in the error context; CI wipes the volume — `down -v` — so CI
  was green; local `make e2e` deterministically failed). FIXED right after
  this close (standalone `test:` commit): the rank-agnostic "Your rank:
  #N" strip assertion stays; the row/formula checks moved to the API
  layer (`GET /api/leaderboards?limit=50` — `MAX_LIMIT=50` includes the
  fixture regardless of accumulated ties) — the spec is now
  volume-independent (fresh AND persistent volumes).

**Key files**: `migrations/0018_contests.sql`,
`apps/api/src/handlers/contests.rs`,
`apps/api/src/handlers/submissions.rs`, `apps/api/src/models.rs`,
`apps/api/tests/phase31.rs`, `apps/api/tests/schema.rs`,
`apps/web/src/routes/contests/+page.svelte`,
`apps/web/src/routes/contests/[slug]/+page.svelte`,
`apps/web/src/routes/statements/[slug]/+page.svelte`,
`apps/web/src/routes/statements/[slug]/submit/+page.svelte`,
`apps/e2e/tests/contests.spec.ts`, `apps/web/src/lib/types.ts`

**Verify by**:
```sh
make lint && make test && make web-check && make web-test
make e2e    # contests.spec.ts included (production stack, real judging)
cargo test -p prepass-api --test phase31                 # lifecycle + tagging
cargo test -p prepass-api --test schema migration_0018   # migration contract
```

**Notes / gotchas**
- **Phase 32 handoff** — the standings compute LIVE over the window (NOT
  a stored snapshot): per-problem best over `submissions.contest_id` +
  the CLOSED window interval (`starts_at <= submitted_at <= ends_at` —
  the tagging validation uses the same closed interval), reusing the
  phase-30 summary's aggregation shape (latest-run-per-submission,
  MAX-per-problem, earliest-tie — `SUMMARY_PROBLEMS_SELECT` in
  `practice.rs` is the template). The inputs are ready:
  `submissions_contest_id_idx` serves the aggregation. The AUTO-FINISH
  transition at `ends_at` (worker or lazy compute) is Phase 32's — a
  published contest past its window stays `published` until someone
  finishes it (the detail's window card says so). The tagging race stance
  (point-in-time validation; the late tag stays) carries over — harmless
  for the standings (in-window scored submissions only).
- **The E2E leaderboard fragility** — see carry-over F4 above (fixed
  right after this close; local e2e runs on a dirty volume could
  reproduce the one failure BEFORE the fix — wipe first or expect it).
- **The 600 gotcha struck twice** (the write tool's umask): the migration
  + `phase31.rs` landed 600 — caught + fixed; every file verified 644
  before the gates (the Phase 17/20/29/30 notes stand).
- **The `deny_unknown_fields` convention is 422** (axum maps unknown-field
  serde errors to UNPROCESSABLE_ENTITY) — the phase-31 tests pin it (the
  phase-30 precedent); a body-carried `status` / a slug edit are 422s.
- **The auto-slug degenerate case** (the collision-suffix truncation edge
  — titles whose generated base reaches the 64-char cap) is pre-existing
  (collections/statements share the identical generation shape) and
  out-of-scope for this phase per review.
- **`make audit` not run** — no dependency changes (the chrono advisory
  stays tracked). `make smoke` WAS run (green) since the e2e stack left
  the sandbox images warm.

### Phase 32 — Contests: standings & rules — ✅ Done

**Scope**: contest rankings (roadmap 5, final category) — the standings
engine (per-problem best submission inside the window, aggregate pct; user
total = the sum of the per-problem bests; tie-break earliest-achieved; live
standings until `ends_at`, final after; the auto-finish transition at
`ends_at` — decided at implementation, documented); the F1 carry-over (the
contest-mutation status guards — the Phase 31 review finding); the standings
UI on the contest page.

**Done**
- **Standings engine** — `GET /api/contests/{slug}/standings`, computed
  LIVE over the window (NOT a stored snapshot — the Phase 31 handoff),
  reusing the Phase 30 `SUMMARY_PROBLEMS_SELECT` aggregation shape: per
  submission = its LATEST judge run's aggregate (`ORDER BY created_at DESC,
  id DESC LIMIT 1`); per (user, problem) = the highest aggregate, ties
  keeping the EARLIEST submission (`submitted_at ASC, submission_id ASC` —
  fully deterministic); user total = the SUM of the per-problem bests;
  rank = total DESC → `first_best` ASC (the EARLIEST per-problem best time
  across the user's bests — the Phase 29 global-board tie-break semantics,
  "earliest achievement wins") → handle ASC. The CLOSED window
  (`starts_at <= submitted_at <= ends_at`, bound from the stored window) —
  the tagging race's out-of-window tags are EXCLUDED at compute time (the
  Phase 31 handoff: "aggregate filters window + status at compute time");
  scored only (the latest run's aggregate NULL never raises a best); only
  the contest's VISIBLE problems aggregate (published + open — the
  item-visibility rule + the Phase 29 counted-statement rule: a taken-down
  statement's bests stop counting + its column disappears). No zero rows
  (users without an in-window scored best don't appear); the FULL board
  (no cap — documented: the pool is bounded by visibility + window; the
  leaderboard's top N exists for the global board's scale). The caller's
  rank (`you` — null for anonymous + callers without an in-window best);
  `participants` = the full population. VISIBILITY per the contest's
  (public → everyone, best-effort auth; private → creator/admin — 404 for
  others, existence hidden — the Phase 31 rule). OPT-OUT honored (the
  Phase 29 pattern — opted-out rows excluded from other callers' entries;
  the self/admin views; ranks never move; `participants` counts the full
  population; the rule extends to PRIVATE boards too — the conservative
  reading, documented + endorsed + pinned by the review's test). STATE:
  `live` until `ends_at`, `final` after — the AUTO-FINISH is LAZY COMPUTE
  (the decision, documented in handlers/contests.rs): NO worker job, NO
  status flip — a published contest past its window stays `published`
  (the manual finish remains available; the Phase 31 semantics carry over)
  while the board reports FINAL. Rationale: the worker is a pure queue
  consumer (no scheduler to hang a sweep on); the standings compute live
  anyway, so finality is a read-time function of (status, now, ends_at) —
  flipping a column adds no information and a read-side write would be
  surprising + race-prone; and a manager's cancel-after-window-end stays
  possible (an auto-flip to `finished` would make it terminal). Draft →
  the empty board (nothing can be tagged before publication);
  finished/cancelled → `final` (terminal — the board is the frozen record).
- **F1 carry-over** (the Phase 31 review finding — the unguarded
  contest-mutation writes) — all three writes are now STATUS-GUARDED (the
  reviewer's fix shape): `update_contest` / `add_contest_problem` /
  `remove_contest_problem` each carry `AND status = <the loaded status>`
  (the transitions' race-safe shape) + map `rows_affected() == 0` to the
  existing "the contest state changed concurrently — reload and retry"
  409. The contest_problems writes (INSERT/DELETE) re-check the CONTEST's
  status at write time (the problem row carries no status) and resolve the
  guard-vs-duplicate/missing split with a status re-read (each case keeps
  its honest message: 409 "state changed concurrently" vs 409 "already in
  this contest" / 404 "problem not found"). A window edit can no longer
  touch a now-published contest; an edit can no longer touch a terminal
  one. The `update_contest` guard is airtight (READ COMMITTED
  re-evaluation on the same row); the problem-set writes' residual race is
  narrowed to the load→snapshot window — the tagging's point-in-time class
  (documented; harmless for the standings — the aggregate filters at
  compute time regardless).
- **UI** — the contest page (`/contests/{slug}`) gains the STANDINGS card
  (the window-status card's complement): the LIVE/FINAL badge (the
  server-computed state), the rank TABLE (the Phase 29 leaderboard pattern
  — `#`, user + role badge, one column per problem, Total; the caller's row
  highlighted via `row-you`; per-problem bests aligned to the columns by
  statement_id; "–" for no best), the "Your rank: #N — total X%" strip +
  the opt-out note, the participants note, and the empty state. Shown for
  PUBLISHED + FINISHED contests (draft: no board — nothing tags before
  publication; cancelled: never ran). Kit + tokens, both themes, 375px-safe
  (the table scroll wrapper — the leaderboard pattern). The window card's
  "standings arrive with the next phase" copy retired. `types.ts` in sync
  (6 new interfaces).
- **Tests** — `phase32.rs` (**7**): the aggregation ACCURACY over a seeded
  scenario — one pin per rule (latest-run-per-submission + superseded runs,
  latest-run-wins stark, the per-problem TIE → earliest (pinned via
  achieved_at), unscored attempts, the OUT-OF-WINDOW exclusions both sides
  (the tagging race), untagged + other-contest decoys at 100 that never
  count, the TAKEDOWN exclusion (a closed statement's best drops at compute
  time + its column disappears), totals = the sum of bests, the cross-user
  tie-break (equal totals → the earlier first_best first), the caller's
  rank + `you`, participants, no zero rows, the key-set leak pins + the
  recursive hidden-data scan); the CLOSED-INTERVAL window (the boundary
  timestamps count; ±1s outside never does); the LIVE/FINAL states (published+open
  → live; published past the window → final WITH the lazy pin — the status
  stays `published` + the manual finish still works; finished/cancelled →
  final; draft → the empty board); VISIBILITY (public → everyone incl.
  anonymous; private → creator/admin; 404 others); OPT-OUT (excluded from
  other callers' rows; the self/admin views; ranks never move — the gap;
  participants full) + the review's
  `standings_opt_out_applies_to_private_contests_too` (the conservative
  opt-out reading on a PRIVATE board — an opted-out participant hidden from
  a non-admin creator's view; the judgment call the module docs document);
  the F1 GUARD — deterministic via a row-lock interleave (a transaction
  holds the contest row's lock with an UNCOMMITTED publish; the racing
  window edit loads the stale committed draft — MVCC ignores the lock — and
  its guarded UPDATE blocks on the lock; the commit → the UPDATE
  re-evaluates the status guard → 0 rows → the 409 + the window unchanged;
  WITHOUT the guard the edit would land — the test fails). Workspace
  **549**. E2E `contests.spec.ts` extended (the lean standings step: the
  LIVE card — the Standings heading + the Live badge + the highlighted row
  + "Your rank: #1 — total 100.0%" — PLUS the API-layer board check
  (state/entries/you/participants); volume-independent + run-scoped — the
  F4 lesson applied; suite **23**).
- **Review** — APPROVED, no blockers. All seven scrutiny points resolved in
  the implementer's favor; the SQL-injection + privacy audits clean; the
  standings-correctness + F1-guard audits verified. The reviewer ENDORSED
  both judgment calls: the LAZY auto-finish (KEEP) and the conservative
  opt-out reading (KEEP — + the pinning test above). The four optional
  findings are recorded below as follow-up candidates (none needing a fix).

**Follow-up candidates (review findings — optional/observational, NOT fixed here)**
- **The derive inconsistency nit** — `ContestStandingsBest` /
  `ContestStandingsState` derive `Deserialize` while the other response DTOs
  derive `Serialize` only (the standings response is never deserialized —
  the extra derives are harmless; a consistency cleanup is a product call).
- **The cancelled-contest board stance** — the API is permissive (a
  cancelled contest's board computes as a `final` "frozen record") while the
  UI is conservative (the card hides for cancelled — "never ran"); a product
  call (align one way or the other), not a bug.
- **The triple-aggregation observation** — the standings handler runs the
  aggregation CTE three times (entries / you / participants — the
  leaderboard's duplicated-CTE convention); at contest scale it is fine, a
  single-query fold is a possible optimization.
- **The F1 test's 750ms timing** — the lock-trick test's generous sleep
  before committing the held transition (stable across repeated runs; a
  lock-wait signal would remove the timing assumption entirely).

**Residual notes**
- **The add/remove F1 guards narrow but don't fully close the race** — the
  load→snapshot window remains (the optimistic guard on a different row);
  it is the tagging's point-in-time class (documented + accepted) and
  harmless for the standings (the aggregate filters window + status +
  visibility at compute time regardless). The `update_contest` guard is
  airtight + deterministically tested.
- **The lazy auto-finish means a published contest past its window stays
  `published`** until a manager finishes it manually (the board reports
  FINAL regardless). Phase 33's seed content should NOT assume contests
  auto-transition at `ends_at` (the lifecycle record is manager-driven; the
  standings/detail report the window state on read).
- **No migration** — the standings compute over the existing
  `submissions.contest_id` + `judge_runs` (`submissions_contest_id_idx`
  serves the aggregation; the `finished` status already exists in the
  `contest_status` enum — the auto-finish is lazy, no column change).

**Key files**: `apps/api/src/handlers/contests.rs`,
`apps/api/src/models.rs`, `apps/api/src/lib.rs`,
`apps/api/tests/phase32.rs`,
`apps/web/src/routes/contests/[slug]/+page.svelte`,
`apps/web/src/lib/types.ts`, `apps/e2e/tests/contests.spec.ts`

**Verify by**:
```sh
make lint && make test && make web-check && make web-test
make e2e    # contests.spec.ts incl. the standings step (production stack)
cargo test -p prepass-api --test phase32               # standings + F1 guard
```

**Notes / gotchas**
- **The auto-finish decision (LAZY COMPUTE)** — documented in
  handlers/contests.rs (the STANDINGS section) + endorsed by the review: the
  standings report live/final on read (now vs `ends_at` + the status); NO
  worker job, NO status flip; the manual finish remains available; a
  published contest past its window stays `published`. Pinned by a test
  (the status stays `published` past the window + the finish still works).
- **The opt-out extends to the contest board** — the conservative reading
  (the promise covers every board the app renders; self/admin exceptions;
  ranks never move); private-contest boards honor it too (the review's pin).
  The task spec did not explicitly require opt-out for standings — the
  reviewer endorsed the conservative extension.
- **The standings aggregation filters at COMPUTE time** — window (closed
  interval) + scored (latest-run aggregate non-NULL) + visible problems
  (published + open — the takedown rule). The tagging race (out-of-window
  late tags) is excluded here — the Phase 31 handoff's stance.
- **The tie-break is `first_best` = MIN** (the earliest per-problem best —
  the Phase 29 global-board semantics) — the MAX-based "total-completed"
  alternative was considered and rejected for repo consistency (documented).
- **The 600 gotcha struck again** (the write tool's umask — phase32.rs
  landed 600; caught + fixed; every file verified 644 before the gates —
  the Phase 17/20/29/30/31 notes stand).
- **`make audit` not run** — no dependency changes (the chrono advisory
  stays tracked). `make smoke` WAS run (green) on the e2e stack (kept up
  via E2E_KEEP_STACK=1, then torn down). The e2e's first run failed on an
  e2e-fixture typo (`request.newContext` isn't on the Playwright `request`
  fixture — fixed to the fixture's direct pattern, matching the 375px
  test); the final run was 23/23.

### Phase 33 — First-run & release hygiene — ✅ Done

**Scope**: a fresh deploy feels complete — the `seed-content` binary
(idempotent by slug): statements covering every comparison mode (exact /
numeric tolerance / unordered lines / file diff / custom evaluator), both I/O
modes (stdin + files) and all six languages (the Phase 12 Rust/C/Go included
where sensible) — each with example + hidden subtasks + a reference solution
+ tags/difficulty; authored by the seeded admin; the official "Starter pack"
collection; `make db-seed-content` + `make deploy-seed-content`; the DEPLOY.md
optional first-run section; `CHANGELOG.md` (0.1.0 = phases 0–8; 0.2.0 = the
v2 roadmap); the version bump api/worker/web → 0.2.0; `.github` issue/PR
templates; the final docs pass.

**Done**
- **seed-content engine + binary** — `apps/api/src/seed_content.rs` (the lib
  module — the content definitions + the engine; shared with the tests) +
  `src/bin/seed_content.rs` (thin main; `[[bin]] seed-content` in the api
  crate, parallel to `seed`/`migrate` — the documented shape: a new binary in
  `apps/api/src/bin/`, NOT a separate crate, so it reuses the api crate's
  validation/lint/tag helpers + DB pool). EIGHT statements: hello-prepass
  (python/stdin/exact), class-average (python/stdin/numeric_tolerance),
  digit-sum (java/stdin/exact), word-frequency (cpp/stdin/unordered_lines),
  fibonacci (rust/stdin/exact), merge-two-files (go/files/file_diff),
  signal-smoothing (c/stdin/custom_evaluator), box-blur (python/files/custom
  evaluator) — 29 subtasks total (each: 1 example + 2–3 hidden), 8 tags
  (beginner/strings/math/maps/files/numerical/dynamic-programming/arrays),
  difficulties 1–3. The official **Starter pack** collection (Phase 26
  shape): owner = the seeded admin, public, `is_official = true`, the eight
  statements in learning order.
- **Author = the seeded admin** — looked up by `SEED_ADMIN_EMAIL` (default
  `admin@prepass.local`, the Phase 1 seed's variable); missing admin → a
  clear error naming the fix (`make db-seed` / `make deploy-seed`), never a
  fallback author.
- **Idempotency — SKIP-IF-EXISTS by slug** (the documented mechanism; over
  an upsert — a re-seed must never clobber owner edits to seeded content):
  statements keyed by slug (existing → left alone), the collection reused +
  its items topped up (`ON CONFLICT DO NOTHING`), tags resolved
  assign-or-create BY NAME (the Phase 28 helper, case-insensitive). A free
  slug but a TAKEN title skips just that statement (the Phase 20
  duplicate-title lint would block it anyway) — an environment condition,
  never a content failure.
- **Validated + linted at seed time** — every definition runs through the
  SAME `validate_statement` + `lint_statement` functions the publish gate
  uses before its rows are written; an error-severity finding aborts the run
  loudly (a content bug can never become a statement that refuses to publish
  later). Inserts mirror the API handlers exactly (statement + subtasks +
  the Phase 19 revision-1 baseline + the Phase 28 tag links, one transaction
  per statement), classified `curated`/`approved`/`published` — admin
  content ships curator-verified (the DECISION; the user curation pipeline
  is for user-uploaded statements — seeding through it would manufacture
  review records + reputation that never happened). No reputation /
  rate-limit / audit side effects (a seed is not a user action — documented).
- **The references are correct BY CONSTRUCTION + verified** — every expected
  output was generated by running each reference solution through the judge's
  EXACT pinned toolchains (the worker registry's compile/run commands in the
  pinned images, incl. the Go offline-build env), AND through the REAL judge:
  all 8 statements pass on-demand validation (the sandbox auto-check, examples
  included, the custom evaluators scoring 1.0) on the dev stack. A
  hand-computed blur value was wrong — the verified runs corrected it.
- **Wiring** — `make db-seed-content` (local) + `make deploy-seed-content`
  (the profile-gated `tools` `seed-content` compose service, same shape as
  `seed`; `SEED_ADMIN_EMAIL` passthrough; the api Dockerfile copies the
  binary). Documented in the Makefile + DEPLOY.md §3 "Optional: first-run
  content" (+ the §13 cheat sheet + the prerequisites image list) + the
  README quickstart/deployment sections.
- **Release hygiene** — `CHANGELOG.md` (Keep a Changelog 1.1.0 — the
  DECISION, documented in the header: 0.1.0 = phases 0–8 per-phase entries;
  0.2.0 = the v2 roadmap by the six PLAN §9.2 categories + an "Also in this
  release" section; phase 34 described as the closing step, in progress);
  api/worker → 0.2.0 (Cargo.toml + Cargo.lock), web → 0.2.0 (package.json;
  pnpm-lock unaffected — workspace versions aren't recorded there);
  `prepass-storage` left at 0.1.0 (out of the spec's bump scope —
  documented). `.github` ISSUE_TEMPLATE (bug_report + feature_request —
  markdown templates, the DECISION) + PULL_REQUEST_TEMPLATE (the §5 gates +
  the hidden-data rule + docs/changelog checklist).
- **Final docs pass** — checked README / DEPLOY.md / PLAN.md / SECURITY.md /
  PROGRESS.md / TEST-TOOLING.md / EVALUATORS.md; fixed the drift: the README
  "phases 0–8" status line (→ v2 state + CHANGELOG pointer), the README
  stale notes (host-measured `time_ms` → the Phase 11 in-container
  measurement; "io_mode both accepted at authoring" → rejected since
  Phase 17), the DEPLOY.md prerequisites image list (+rust/golang), the
  SECURITY.md threat-model language list (→ all six, two places), the PLAN.md
  decision-1 annotation (→ "+ Rust, C, Go; §9.1"). PLAN §7 "MVP scope (v1)"
  left as the historical record it is labelled.
- **Tests** — `tests/seed_content.rs` (**6** — the implementer's 4 + the
  reviewer's 2): the full shape (published/curated/approved/admin-authored,
  the subtask invariants, the tag links, revision 1, the collection shape +
  order) + the STORED-statement lint with ZERO findings on every statement
  (the publish gate's own engine) + idempotency (row-count parity on a
  re-run) + the missing-admin error + the title-squat skip; the REVIEWER's
  additions: `public_surfaces_never_carry_hidden_or_reference_data` (the
  value-level + key-level hidden-data scan across 13 public surfaces —
  browse, all 8 details, the collections list + the Starter pack, the tags
  list + a tag page, all unauthenticated — with the example-visibility
  sanity so the scan isn't vacuous) +
  `a_squatted_slug_is_skipped_and_a_draft_squatter_never_leaks` (the
  slug-squat leak path: a DRAFT user statement squatting a seeded slug is
  left untouched, the collection references it per the documented stance,
  but it never surfaces through the public collection/detail while draft).
  Workspace **555**.
- **Review** — APPROVED, no blockers. All five scrutiny points resolved in
  the implementer's favor; the content definitions HAND-RECOMPUTED + the
  8/8 real-judge validation sweep verified; the release-hygiene + privacy
  audits clean. The reviewer ENDORSED the judgment calls: the
  curated+approved classification (KEEP) and the skip-if-exists stance
  (KEEP — now pinned by the squatted-slug test). The reviewer wiped the prod
  volume back to pristine after the deploy-seed-content verification.

**Follow-up candidates (review findings — optional/observational, NOT fixed here)**
- **The CHANGELOG empty `## [Unreleased]` header nit** — PHASE-34/TAGGING-TIME
  item (the reviewer): fold or drop the empty header when the 0.2.0 tag lands.
- **The 0.2.0 changelog finalization** — PHASE-34/TAGGING-TIME item (the
  reviewer): the phase-34 closing step + the release date/status update when
  the tag exists (the version-compare links were intentionally omitted — no
  git tags exist yet; the file carries the comment).
- **The non-atomic exists-check→insert seed hardening** — an edge-case
  observation (the reviewer): the slug/title checks and the insert are not
  one statement (a concurrent create could race the skip); acceptable for a
  one-shot seeding tool (the 23505 slug conflict surfaces as a clear error,
  never a duplicate) — a `WHERE NOT EXISTS`-style hardening is a possible
  polish, not a fix.
- **The apps/e2e package.json 0.0.0 nit** — out of the bump scope (the
  reviewer; the spec names api/worker/web): the e2e package is a dev-only
  harness, never published — bumping it is a product call.

**Residual notes**
- **The seeded content's judge-correctness is pinned at SEED TIME, not
  continuously** — the references were verified through the real judge (the
  8/8 validation sweep) and the definitions are static, but nothing
  re-checks a deployed deployment's seeded rows after the fact. Phase 34's
  hidden-data leak scans should keep covering the seeded surfaces (the
  reviewer's public-surface scan test is the pattern).
- **The prod volume is PRISTINE** — the reviewer wiped it after the
  deploy-seed-content verification (the seeded content it held was the
  verification artifact, not a deliverable state).
- **`make test-judging` was not re-run by the reviewer** — no judge-code
  changes this phase (the seed content exercises the judge through the e2e +
  smoke + the validation sweep, end-to-end); the gate remains green from the
  phase-32 run.
- **No contests seeded, and nothing assumes contest auto-transition** (the
  Phase 32 handoff — a published contest past its window stays `published`
  until a manager finishes it; the seed simply does not touch contests).
- **The 600 gotcha struck again** (the write tool's umask — the new files
  landed 600; caught + fixed; every new/modified file verified 644 before
  the commit — the Phase 17/20/29/30/31/32 notes stand).

**Key files**: `apps/api/src/seed_content.rs`,
`apps/api/src/bin/seed_content.rs`, `apps/api/tests/seed_content.rs`,
`Makefile`, `deploy/docker-compose.yml`, `docker/api.Dockerfile`,
`CHANGELOG.md`, `.github/ISSUE_TEMPLATE/`, `.github/PULL_REQUEST_TEMPLATE.md`,
`apps/api/Cargo.toml`, `apps/worker/Cargo.toml`, `apps/web/package.json`,
`docs/DEPLOY.md`, `README.md`

**Verify by**:
```sh
make lint && make test && make web-check && make web-test
make e2e && make smoke && make audit
make db-seed          # the admin first (the content's author)
make db-seed-content  # idempotent — re-run to see the skips
cargo test -p prepass-api --test seed_content   # the 6-test suite
```

**Notes / gotchas**
- **The seed-content binary shape** (documented decision): a new binary in
  `apps/api/src/bin/` + the engine in the LIB (`src/seed_content.rs`) so the
  integration tests drive it directly (no CARGO_BIN_EXE shelling). The
  deploy compose carries a profile-gated `seed-content` service (the
  `tools` profile — never part of `deploy-up`); the api Dockerfile copies
  the binary alongside `seed`.
- **The files-mode contract bit during authoring**: the run wrapper does NOT
  pipe stdin in files mode — the programs read `input/<path>` and write
  `output/<path>` (cwd = the subtask dir); the expected_files paths are
  relative to the output dir. The blur reference was corrected accordingly
  (and its hand-computed expected value by the verified run).
- **The evaluator robustness stance**: both seeded evaluators grade
  unparseable output as a legitimate low score (never a crash →
  `runtime_error`); the reference-vs-expected score is exactly 1.0
  (verified). The `{score, reason}` contract + the failure-mode split follow
  docs/EVALUATORS.md.
- **Gates run on this tree**: lint ✓, test ✓ (555), web-check ✓, web-test ✓
  (177), e2e ✓ (23/23), smoke ✓ (100% with the seeded content live on the
  prod stack), audit ✓ (only the tracked chrono-unmaintained warning —
  RUSTSEC-2026-0543, no fixed version; the stance is unchanged).

### Phase 34 — Security review & final verification — ✅ Done

**Scope**: prove the security posture before release — the authz matrix across
every endpoint × role (incl. admin statements, comments, reports, collections,
contests, leaderboards); hidden-data leak scans for all new DTOs (the
response-body scan pattern reused); CSP hash verification in the production
build; dependency audits + gVisor CI verification green; the `SECURITY.md`
threat-model update + disclosure policy final; the full gate run (`make check
&& make test-judging && make web-test && make e2e && make smoke && make audit`);
the 0.2.0 CHANGELOG finalized. **This phase closed the v2 roadmap (phases
9–34) — the app is releasable as 0.2.0.**

**Done**
- **Authz matrix** — `apps/api/tests/phase34_authz.rs` (table-driven): **107
  endpoint rows × 6 role columns = 642 cells** over 12 per-surface fixtures
  (each a fresh throwaway DB + six role users + the surface's resources), plus
  the **route-coverage pin** (`route_coverage_is_complete` — parses
  `src/lib.rs`, asserts every `.route()` registration has a matrix row and no
  row is phantom; the anti-drift guarantee). Pins the documented semantics:
  401 (no creds), 403 (wrong role), 404 (existence-hiding on owner-only /
  private / closed surfaces), 2xx. **No authz holes** — every cell matched the
  handler code + the phase suites that pinned them. (The reviewer verified the
  pin is real — demonstrated drift detection.)
- **Hidden-data leak scans** — `apps/api/tests/phase34_leaks.rs`: the
  response-body scan pattern (recursive key-set + value-level fragment) with
  per-run **nonce markers**, over **50 surfaces** — 32 v2 DTO surfaces (browse,
  stdin+files detail, both leaderboards, discussions, contests + standings,
  collections + private, tags, profile, favourites, submissions list/detail/
  source, practice, lint, curation thread, the admin/moderator surfaces) + 18
  seeded surfaces (the Phase 33 handoff: the seed engine's surfaces + v2
  surfaces built on seeded content). **No leaks.** By-design exclusions
  documented (author view, revisions, the curation review payload,
  generations/latest, the public reference-solution endpoint — the Phase 5
  spoiler-prompt design).
- **CSP hash in the production build** — a `make smoke` step: against the REAL
  production container (the stack builds the SPA + serves it with `STATIC_DIR`
  set) it asserts `script-src` carries the `'sha256-…'` expressions, then
  **independently recomputes** every inline `<script>`'s sha256+base64 (over
  the entity-decoded bytes the browser hashes) and checks the header covers
  each; `'unsafe-inline'` dropped from `script-src` (scoped to the directive —
  `style-src` legitimately keeps it). The local-build unit pin stays
  `apps/api/tests/csp.rs`. (Negative-controlled: a tampered boot script fails.)
- **Symlink-safe output read-back (the Phase 9 deferred finding — FIXED, the
  round-2 focus)** — a sandbox program (or an author-supplied generator) can
  leave a symlink in the host-side staging dir whose absolute target resolves
  against the WORKER's filesystem at read-back (the container is gone by then).
  Round 1 guarded `collect_files`/`visit`, `read_capped`, and the `.peakmem` /
  `.etime` readers. **Round 2 (the reviewer's BLOCKERs) closed the remaining
  two host-side read paths + the compile guard**:
  - **Finding 1 (BLOCKER)** — the custom-evaluator **stdin-mode prep** copied
    the run's captures with a raw `std::fs::read` (followed symlinks, **uncapped**);
    the content sat in the evaluator's staging where an author-controlled
    evaluator could exfiltrate it via `reason` → `diff_summary` → the results
    DTO. Fixed: extracted `copy_captures_for_evaluator`, routing both reads
    through the guarded `read_capped` (never follows + always caps; the lenient
    skip-on-error preserved).
  - **Finding 2 (BLOCKER)** — the **generator's stdout** capture
    (`generation.rs::read_bounded_text`) read with a raw `File::open` (followed
    symlinks; the content would flow into the candidate subtask inputs). Fixed:
    a `symlink_metadata` guard — a symlinked capture **fails the seed** with a
    clear `Staging` reason. (The generator's *stderr* was already guarded.)
  - **Finding 3 (LOW, defense-in-depth)** — `compile.rs`'s `.compiler_stderr`
    read: the same `symlink_metadata` guard (treated as absent). Not exploitable
    today (no code execution in the compile phase) but guarded for consistency.
  - **2 new pin tests** (both RED against the pre-fix code, green now):
    `runner::tests::evaluator_prep_does_not_follow_symlinked_captures` +
    `generation::tests::read_bounded_text_refuses_symlinks`. The worker lib is
    now **60 tests**. `SECURITY.md` §1.2 carries the complete inventory table
    (every guarded path + its guard + symlink behaviour); the `dir_size_bytes`
    disk-watchdog walk (lstat-based since Phase 9, 2 dedicated tests) is listed
    too — the inventory is literally complete.
- **Audits + gVisor CI** — `make audit` green (272 crates, **0 vulns**; only
  the tracked chrono-unmaintained warning RUSTSEC-2026-0543) + `pnpm audit`
  clean; the `judging-runsc` job (pinned gVisor `20261207.0`, sha512-checked
  tarball, runtime hard-verified via `docker info`) green in CI run
  `48467769921` on main.
- **SECURITY.md** — §1.1 the v2 application-surface threat model (a
  threat/control table for the community + competitive surfaces + the Phase 34
  artifacts), §1.2 the symlink-safe read-back inventory table, the asset-table +
  residual-risk updates, the **finalized §10 disclosure policy** (scope in/out,
  good-faith request, embargo window, 7-day ack, sandbox-escape priority —
  marked "final — 0.2.0"), a CSP item on the operator checklist.
- **CHANGELOG 0.2.0 finalized** — dated 2026-12-10, the version-compare links
  added (`[0.2.0]` compare + `[0.1.0]` tag), the phase-34 bullet flipped to
  shipped (incl. the read-back closure), the empty `## [Unreleased]` header
  dropped (the Phase 33 tagging-time nit), the trailing newline added.
- **The 72-char password cap mirror** (a parked validation item — folded in):
  the account page now mirrors the server's 72-char cap (client check +
  `maxlength`); the register flow already surfaces the server's 400.
- **Tests** — workspace **575** (555 + 20: 13 authz + 2 leak + 5 symlink pin
  tests).
- **Review** — round 1 APPROVED with changes requested (the 2 BLOCKERs + the
  LOW + 2 observations above); **round 2 APPROVED + SECURITY SIGN-OFF granted**
  (all five findings fixed correctly, both pin tests verified real, every gate
  green on the reviewer's own runs, the §1.2 claim verified per-path). The
  reviewer confirmed **the v2 roadmap is RELEASABLE**.

**Security review checklist (sign-off — the reviewer granted the sign-off)**
- [x] Authz matrix comprehensive (every endpoint × role) + green — no holes.
- [x] Hidden-data leak scans over all v2 DTOs + the seeded surfaces — no leaks.
- [x] CSP hash verified in the production build (`make smoke`).
- [x] Dependency audits green (`make audit`; the chrono warning tracked).
- [x] gVisor containment CI green (`judging-runsc`, run `48467769921`).
- [x] Containment suite green under runc (`make test-judging`).
- [x] The Phase 9 deferred symlink read-back FIXED + pinned (every host-side
      read-back path guarded — SECURITY.md §1.2 inventory).
- [x] SECURITY.md threat model covers the v2 surfaces; disclosure policy final.
- [x] Full gate run green (check / test-judging / web-test / e2e / smoke / audit).
- [x] CHANGELOG 0.2.0 finalized.

**Follow-up candidates (review findings — NOT fixed here)**
- **`PATCH /api/me` current-password throttling** (the Phase 22 carry-over):
  brute-force throttling on the password-change proof. NOT folded in — the
  Phase 22 review scoped it out ("a stolen-token attacker is already
  privileged"), and it needs a design decision (failure-only counting, a
  dedicated rate-limit key, the lockout-DoS consideration) + an auth-endpoint
  behavior change — out of scope for a final phase per AGENTS.md §6. The
  `auth_version` invalidation + admin reset cover the recovery path.
- **The sqlx 0.9.x upgrade** (the Phase 9 note) — clears the two documented
  audit ignores (libsqlite3-sys / rsa, optional backends never enabled); do it
  with a full test run, then drop the ignores.
- **The Phase 33 polish items** — the non-atomic seed exists-check → insert
  (a `WHERE NOT EXISTS`-style hardening), the apps/e2e package version (0.0.0 —
  out of the bump scope, a product call).

**Residual notes**
- **The seeded content's judge-correctness is pinned at seed time** — the
  Phase 34 leak scans keep covering the seeded surfaces (the seeded-surface
  scan test is the pattern), per the Phase 33 handoff.
- **The reference-solution endpoint is PUBLIC by the documented Phase 5
  design** (the UI gates it behind the spoiler prompt) — noted, not a gap; its
  existence + published-only rule are pinned by the authz matrix.
- **The CHANGELOG compare links** resolve at tag time — the `v0.1.0` (the
  phase-8 commit, 2026-12-06) + `v0.2.0` (the phase-34 commit) tags are pushed
  with this release.
- **The prod volume** holds the e2e/smoke run data (the e2e admin + the smoke
  statement); the next deploy can `down -v` to reset.

**Key files**: `apps/api/tests/phase34_authz.rs`,
`apps/api/tests/phase34_leaks.rs`, `apps/worker/src/runner.rs`,
`apps/worker/src/generation.rs`, `apps/worker/src/compile.rs`,
`apps/worker/src/docker.rs`, `scripts/smoke.sh`, `docs/SECURITY.md`,
`CHANGELOG.md`, `apps/web/src/routes/account/+page.svelte`

**Verify by**:
```sh
make check && make test-judging && make web-test
make e2e && make smoke && make audit
cargo test -p prepass-api --test phase34_authz   # the 13-test matrix + pin
cargo test -p prepass-api --test phase34_leaks   # the 2 leak scans
cargo test -p prepass-worker --lib               # the 60 worker lib tests
```

**Notes / gotchas**
- **The authz matrix's per-role `Six` targets** exist so a mutating row whose
  two succeeding role columns share a resource can't produce a leftover-state
  artifact (a duplicate 409 / a missing 404) in place of the authz outcome —
  each mutating column gets its own target; the failing columns' targets just
  need to EXIST (the gate fires first).
- **The leak scans' nonce markers** make a leak impossible to mistake for an
  accidental substring; the file fragments are checked raw AND base64 (the
  files-mode wire shape).
- **The CSP smoke check scopes `'unsafe-inline'` to the `script-src`
  directive** — `style-src` legitimately keeps it (SvelteKit inline styles).
- **The symlink read-back fix** has no TOCTOU window (the container is gone by
  read-back — nothing can write between the check and the open); the seccomp
  profile allows unlink/symlink (the attack vector the guard closes).
- **New source files chmod 644** (the Phase 17/20 umask gotcha) — applied (the
  two new test files landed 600; caught + fixed).
- **Gates run on this tree** (the reviewer re-ran them): lint ✓, test ✓ (575),
  web-check ✓, web-test ✓ (177), test-judging ✓ (140), e2e ✓ (23/23),
  smoke ✓ (100% + the CSP prod-build verification), audit ✓ (0 vulns; only the
  tracked chrono-unmaintained warning).
