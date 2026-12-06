# AGENTS.md — Prepass

Instructions for any agent (human or AI) implementing the Prepass project.
Read `docs/PLAN.md` first — it is the source of truth for the product design.
This file is the source of truth for **how** to implement it.

**Prepass** is a web app that hosts short programming tasks. Users receive an
example input set, upload a single-file program, Prepass compiles/runs it
against the hidden subtasks, and returns an aggregate score based on output
correctness, time performance, and memory usage.

---

## 1. Tech stack (from PLAN.md §4)

| Layer | Tech |
|---|---|
| Frontend | SvelteKit (TypeScript) |
| API server | Rust + `axum`, `sqlx` (Postgres), Argon2id + JWT, multipart uploads, serves the frontend |
| Queue | Redis + `apalis` (or Postgres-backed) |
| Judge workers | Rust, pull jobs, run each subtask in a fresh sandbox |
| Sandbox | Docker containers per run (pinned base images per language, `--network none`, CPU/memory/pids limits, read-only rootfs, tmpfs workdir, non-root user, seccomp) |
| Storage | Postgres (metadata) + local disk or S3-compatible object storage (sources/bundles) |
| Deploy | Docker Compose for dev; self-hosted VM for production; cloud-deployable |

Languages supported by the judge: **Python, C++, Java** (extensible).
I/O modes: **stdin/stdout and file-based**.

**Rules of the stack:**
- Untrusted code NEVER runs on the API host. Only judge workers execute submissions.
- Hidden subtasks (and their expected outputs) are NEVER sent to the frontend.
- Configuration via environment variables — never hardcode secrets, hosts, or paths.
- No host-bound filesystem paths; storage is local disk or S3-compatible.

## 2. Repo layout (target)

```
/
├── AGENTS.md                 # this file
├── docs/PLAN.md              # product design (source of truth)
├── apps/
│   ├── api/                  # Rust + axum API server
│   ├── web/                  # SvelteKit frontend
│   └── worker/               # judge workers
├── packages/                 # shared types (Rust crates / TS types if needed)
├── deploy/                   # docker-compose, production configs
├── migrations/               # Postgres migrations (sqlx)
└── docker/                   # Dockerfiles, sandbox base images
```

Adjust layout sparingly; if you restructure, update this section in the same commit.

## 3. Git discipline

- Repo is initialized at project root. Work on the default branch (`main`) unless told otherwise.
- **Every completed phase must be committed.** When a phase's acceptance criteria are met:
  1. Tick the phase checkbox in §4 (`- [x]`).
  2. Run the quality gates (§5). If anything fails, fix it or stop — do NOT mark the phase complete.
  3. Commit with a message of the form: `phase N: <short phase title>` (e.g. `phase 3: statement & subtask domain`).
  4. Stage only files related to that phase; do not sweep unrelated changes into the phase commit.
- Never mark a phase complete because it is "mostly done". If blocked, document the blocker in the phase notes and stop.
- Never rewrite or delete code from prior phases to "make progress" without a clear reason in the commit message.

## 4. Implementation phases

Work **strictly in order**. Do not start phase N+1 until phase N is committed and ticked.
Each phase lists its goals and acceptance criteria. If a phase is too large, split it into
sub-steps in its own commit(s), but keep the single phase checkbox.

Live per-phase status (what's done, what's next, gotchas) lives in `docs/PROGRESS.md` —
read it at session start. It is updated in the same commit as phase completions and blockers.

- [x] **Phase 0 — Repository bootstrap & tooling**
  - Goal: working monorepo skeleton, git initialized, CI-ready.
  - Deliverables: pnpm/npm workspace OR cargo workspace + SvelteKit app, `.env.example`, docker-compose for dev (Postgres, Redis), README skeleton, root `Makefile` or task runner, pre-commit checks.
  - Acceptance: `docker compose up` brings up Postgres + Redis; `make dev` (or equivalent) starts API + worker; frontend builds.

- [x] **Phase 1 — Database schema & migrations**
  - Goal: Postgres schema matching PLAN.md §3.
  - Deliverables: sqlx migrations for `users`, `statements`, `subtasks`, `submissions`, `judge_runs`, `subtask_results`, `curation_requests`, `scores` (cached), `rate_limit_configs`. Constraints: email unique; `subtasks.is_example` exactly one per statement (hidden=false, the visible example); `memory_limit_mb` ≤ harness max; exactly one example subtask enforced in code.
  - Acceptance: migrations run cleanly from empty DB; schema tests / `sqlx migrate run` documented; seed script for dev (admin user).

- [x] **Phase 2 — Auth & API foundation**
  - Goal: working email/password auth, roles, API skeleton.
  - Deliverables: Argon2id password hashing, JWT issuance/validation, `users` CRUD (signup/login/me), role check (user/author/curator/moderator/admin), error types, config loading, health endpoint, pagination helpers.
  - Acceptance: register/login/me flows with tests; unauthorized access returns 401; role-gated routes return 403.

- [x] **Phase 3 — Statements & subtasks (authoring & browse)**
  - Goal: full statement/subtask CRUD with validation; browse UI.
  - Deliverables: create/update statement (text, language, io_mode, category, curation state, status), example subtask + ≥1 hidden subtasks, per-subtask `time_target_ms`, `time_limit_ms`, `memory_limit_mb` (validated ≤ `HARNESS_MEMORY_MAX_MB`), built-in comparison specs (exact, numeric tolerance, unordered lines, file diff) and custom evaluator spec; browse tabs (Curated / User-created) with category badges; example subtask view with expected output; no hidden subtask data ever sent to the frontend.
  - Acceptance: author creates statement; example visible; hidden subtasks absent from API responses; authoring validation rejects memory > max and missing example subtask.

- [x] **Phase 4 — Judging engine**
  - Goal: compile/run and score submissions in a sandbox.
  - Deliverables: Redis queue + worker; Docker sandbox per run (pinned images, `--network none`, cpu/mem/pids limits, read-only rootfs, tmpfs workdir, non-root, seccomp); Python + C++ + Java pipelines; stdin/stdout and file-based I/O; per-subtask execution; scoring — output (exact/numeric/unordered-lines/file-diff/custom evaluator), time curve (≤ target → 1.0; target..limit → linear decay 1.0→0.25; beyond limit → killed → 0.0), memory hard gate (exceed → terminate → 0.0, verdict `memory_limit_exceeded`); aggregate formula over hidden subtasks only (example excluded); verdicts per PLAN.md §5.
  - Acceptance: a trivial Python program scores 100%; time/memory limit cases score 0; stdin and file-based modes both work; custom evaluator returns JSON `{score, reason}`; results persisted.

- [x] **Phase 5 — Submissions & results**
  - Goal: user upload flow and results page.
  - Deliverables: multipart source upload (rate-limited, 15/user/hour default from `RateLimitConfig`, enforced at submit time), submission status tracking (queued/compiling/running/scored/failed), results page: per-subtask verdict, time, memory, score; aggregate percentage; category badge; submission history; example-subtask preview with expected output; reference solution viewable only via explicit prompt with spoiler warning (never shown by default).
  - Acceptance: upload → judge → results render with correct per-subtask data; aggregate excludes example subtask; rate limit enforced and configurable.

- [x] **Phase 6 — Curation workflow**
  - Goal: user-uploaded statements → curation → curated.
  - Deliverables: "submit for curation" flow (statement text + subtasks + reference solutions + evaluator); auto-check: reference solution(s) run in sandbox against all subtasks (failure → rejected with detail); curator review screen (text, scorer, example, hidden subtasks) with approve/reject + note; approval moves statement to Curated category (author remains original uploader); rejection returns to author with feedback; user-created statements carry "not curator-verified" badge + liability disclaimer everywhere they appear; approval flips badge to "curator-verified".
  - Acceptance: auto-check blocks broken statements; curator approve/reject works end-to-end; badges/disclaimers render in browse, statement header, and results.

- [ ] **Phase 7 — Admin & rate limits**
  - Goal: admin tooling.
  - Deliverables: admin API/UI to manage curators (role changes), view jobs/submissions (status, throughput), edit `RateLimitConfig` (submission_per_user_hour, default 15, admin-configurable) with audit trail (`updated_by`); moderator tools as specified.
  - Acceptance: admin can change rate limit and see it enforced; role changes take effect on next request; admin sees live job/submission counts.

- [ ] **Phase 8 — Hardening & deploy**
  - Goal: production-ready self-hosted deployment.
  - Deliverables: production Dockerfile(s), docker-compose production profile, env-based config docs, health checks, sandbox base images pinned, README with self-hosted deployment steps, graceful degradation for worker outages, security review pass (untrusted code confinement, auth session handling, upload validation).
  - Acceptance: fresh VM can be deployed from docs; `docker compose up` works with no host-bound paths; end-to-end smoke test (register → create statement → upload → results) passes in CI or locally.

## 5. Quality gates (run before every phase commit)

Everything is a `make <command>` target — use them, do not mix raw commands.
The full local gate is `make check` (fmt + clippy + tests + frontend check);
`make test-judging` additionally runs the Docker-sandbox judging tests.

- `make lint` / `make clippy` / `make fmt` — static gates (fmt + clippy, no warnings allowed)
- `make test` — full test suite (cargo test --workspace). **Always preceded by
  `make up`** — the target itself brings Postgres + Redis up and waits for them,
  so tests that need Postgres have it, locally and in CI (CI calls `make test` too)
- `make test-judging` — judging-engine integration tests (Docker sandbox; images pulled on demand)
- `make check` — fmt + clippy + `make test` + frontend check (and `make web-check` for build)
- Frontend: `make web-check` (svelte-check + build)
- DB migrations apply cleanly on a fresh database (validated by every test's throwaway DB and `make db-migrate`)
- No secrets in the repo; `.env` is gitignored
- No hidden submission/subtask data exposed to the frontend (grep/assert endpoints if in doubt)
- Lint/format passes (rustfmt, eslint/prettier)

## 5a. Task runner discipline (make is the single entry point)

The repo has **one** canonical way to run everything. Use `make` targets, not the
raw underlying commands, so local dev, CI and the git hooks stay identical.

- `make dev` / `make dev-web` — run the app (API+worker, then the SvelteKit dev server)
- `make up` — ensure Postgres + Redis are running and healthy (creates `.env` from `.env.example` if missing); also the first step of `make test` / `make test-judging` / `make check` / `make dev` / `make db-migrate` / `make db-seed`
- `make test` / `make test-judging` / `make check` / `make build` / `make hooks` — tests, gates, builds
- `make down` — stop services (data persists in named volumes; `make clean` removes artifacts)
- Never run `cargo test --workspace`, `cargo clippy`, `pnpm check` etc. directly as the primary entry — call the make target (`make test`, `make lint`, `make web-check`) so the environment (services, `.env`, images) is prepared the same way everywhere.

**When you add a test step** (new suite, new tool, new gate), add a make target for it and wire it into `check`/CI — do not only document a bare command in docs or PROGRESS.md. If you rename or remove a target, update every place that documents it (README, docs/PROGRESS.md, AGENTS.md, CI, hooks).

## 6. Standing rules for agents

- **Never** mark a phase complete unless its acceptance criteria are verified and gates pass (via `make check`).
- **Never** bypass a make gate in bulk; `SKIP_PRE_COMMIT=1` / `SKIP_PRE_PUSH=1` exist for emergencies only.
- **Never** commit half-finished work under a phase commit. Partial progress goes in its own `wip:`-style commit or stays uncommitted.
- **Never** run untrusted submissions on the API host or outside the sandbox.
- **Never** expose hidden subtasks, expected outputs, or reference solutions to the frontend by default.
- **Never** bypass the rate limiter; it is checked at submission time.
- **Never** commit `.env` or secrets.
- Keep commits scoped: one phase = one commit; `wip:` commits allowed mid-phase but never presented as phase completion.
- If you find yourself in a phase and need a new design decision, stop and document it — do not silently improvise.
- The frontend and API must speak only through typed JSON contracts (OpenAPI or generated types), not ad-hoc field shapes.
- Update `docs/PROGRESS.md` in the same commit as any phase completion or blocker. The tracker must agree with the §4 checkboxes — if you find them drifted, fix the tracker first.

## 7. Reference points

- `docs/PLAN.md` §1 — confirmed decisions (scorer, rate limits, visibility rules)
- `docs/PLAN.md` §3 — domain model (users, statements, subtasks, submissions, judge runs, verdicts, curation)
- `docs/PLAN.md` §4 — architecture (SvelteKit / axum / Postgres / Redis + apalis / Docker sandbox)
- `docs/PLAN.md` §5 — sandbox & scoring (time curve, memory gate, aggregate formula)
- `docs/PLAN.md` §6 — curation workflow (auto-check, approve/reject, disclaimers)
- `docs/PLAN.md` §7 — MVP scope
