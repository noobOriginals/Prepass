# AGENTS.md — Prepass

Instructions for any agent (human or AI) working on the Prepass project.
This file is the **operating manual**: how work is planned, implemented,
reviewed, verified, and recorded here. It is intentionally slim and always
loaded — task-specific depth lives in `.agents/skills/` and `docs/`.

**Prepass** is a web app that hosts short programming tasks. Users receive an
example input set, upload a single-file program, Prepass compiles/runs it
against the hidden subtasks in a sandbox, and returns an aggregate score based
on output correctness, time performance, and memory usage.

- **Product design (what / why)** → `docs/PLAN.md` — the source of truth.
- **What's true now, what's next** → `docs/PROGRESS.md` — read at every session start.
- **Why we chose X** → `docs/DECISIONS.md` — read before any design decision.

## 1. Tech stack (summary)

SvelteKit (TypeScript) frontend · Rust + `axum` API (Argon2id + JWT,
`sqlx`/Postgres) · Rust judge workers · Redis + `apalis` queue · Docker
sandboxes per run (pinned images, `--network none`, cpu/mem/pids limits,
read-only rootfs, tmpfs workdir, non-root, seccomp; optional gVisor `runsc`
via `SANDBOX_RUNTIME`) · Postgres + local disk / S3-compatible storage ·
Docker Compose for dev, self-hosted VM for production. Languages judged:
**Python, C++, Java, Rust, C, Go**. I/O modes: stdin/stdout and file-based.
Full stack and architecture: `docs/PLAN.md` §4.

**Rules of the stack (non-negotiable):**
- Untrusted code NEVER runs on the API host. Only judge workers execute submissions, in sandboxes.
- Hidden subtasks (and their expected outputs) are NEVER sent to the frontend.
- Configuration via environment variables — never hardcode secrets, hosts, or paths.
- No host-bound filesystem paths; storage is local disk or S3-compatible.

## 2. Repo map

| Path | What |
|---|---|
| `apps/api` | Rust + axum API server (crate `prepass-api`) |
| `apps/web` | SvelteKit frontend |
| `apps/worker` | Judge workers (crate `prepass-worker`) |
| `apps/e2e` | Playwright browser E2E suite |
| `packages/` | Shared crates (`prepass-storage`) |
| `migrations/` | Postgres migrations (sqlx) |
| `deploy/`, `docker/` | Production compose profile; Dockerfiles + sandbox base images |
| `scripts/` | dev / e2e / smoke / backup helper scripts |
| `docs/` | See §7 |
| `.agents/skills/` | Task guides: `prepass-dev`, `prepass-gates`, `prepass-judge`, `prepass-security`, `prepass-roadmap`, `prepass-orchestrator` (whole plan), `prepass-workflow-agent` (one phase) |

Work on `main` unless told otherwise. Adjust the layout sparingly; if you
restructure, update this section and the README in the same commit.

## 3. The development loop

Work happens in **sessions**; each session completes **one unit of work**: a
phase of an approved plan (Track A) or a fix-queue item/batch (Track B, §4).
Every session must end with the tracker cold-start resumable (step 6).

1. **ORIENT** — you have this file. Then read `docs/PROGRESS.md` (Current
   state → Blockers → Capture → Fix queue), `git log --oneline -10`, and
   `git status`. Track A: also read the active plan file (named in PROGRESS
   "Current state"). Never read `docs/history/` whole — grep for the phase
   whose record you need.
2. **PLAN** — restate the unit's acceptance criteria before touching code.
   Track A: work only from a plan file with `Status: approved`
   (`docs/plans/`); phases run strictly in order, one per session. Track B:
   pick queue items — batch ≤3 related single-area items unless a plan says
   otherwise. A **new design decision** means: stop, write a
   `docs/DECISIONS.md` entry (Context / Decision / Consequences), and ask the
   user if it changes product behavior. Implementation reads decisions; it
   never invents them.
3. **IMPLEMENT** — make-target changes only (§5); `wip:` commits allowed
   mid-unit. **Delegation pattern** — preferred whenever the harness supports
   sub-agents (DSH: `subagent`; otherwise any task/delegation mechanism):
   - Delegate an **implementer** agent: it makes the changes, reasons about
     how the feature should be added, and writes/extends its tests. It returns
     a summary of what it did.
   - Then delegate a **reviewer** agent with fresh context: it reviews the
     implementer's diff against the acceptance criteria, hunts for bugs, and
     writes additional tests if necessary. **The reviewer reports — it never
     edits code**; fixes are the implementer's job.
   - Reviewer verdict good → continue to VERIFY. Changes needed → delegate the
     implementer again with the reviewer's findings as its instructions.
   - **Maximum 3 implement→review rounds per unit.** If the implementation is
     still not solid after round 3 → **stop and ask the user**, proposing
     architectural changes or simplifications that would make it tractable.
   - Harness without sub-agents: run the same two roles as sequential passes —
     after the implement pass, review the diff in reviewer mode (fresh context
     where possible): findings only, no edits.
4. **VERIFY** — gates matched to the blast radius (§5; decision tree: the
   `prepass-gates` skill). Nothing is done on unverified green. A unit's
   acceptance criteria are **demonstrated**: test runs, command output, or
   recorded manual verification. "Mostly done" is never done.
5. **RECORD** — same commit: tick the plan phase checkbox (Track A) / tick
   queue items (Track B); update `docs/PROGRESS.md` (Current state, Recent
   sessions, gotchas worth keeping); add `docs/DECISIONS.md` entries if
   applicable; `CHANGELOG.md` if user-visible. Commit forms:
   `phase N: <title>` (Track A) or `fix: <theme> — <ids>` (Track B). A
   plan-file wave carrying its own phase numbering prefixes it so
   git-log greps stay unambiguous — the 2026-12 review-remediation
   wave uses `R-phase N: <title> — <ids>`. Stage
   only files belonging to the unit. Never rewrite or delete prior-phase code
   to "make progress" without a clear reason in the commit message.
6. **HANDOFF** — a fresh agent reading this file + `docs/PROGRESS.md` + the
   active plan must be able to continue without asking anyone. If it cannot,
   fix the docs before ending the session.

**Blockers are first-class.** If blocked: document the blocker in
`docs/PROGRESS.md` (and the plan file for Track A), mark the item `blocked`,
and stop. Never improvise around a blocker.

**Autonomous execution** — an approved plan can be run end-to-end by saying
**Go**: the `prepass-orchestrator` skill drives this loop phase-by-phase by
delegating one fresh `prepass-workflow-agent` per phase (each executes steps
1–6; structured returns; push + core-CI green per phase; checkpoint guard;
stop on user input or plan completion). Track A only.

## 4. Work tracks

**Track A — roadmap phases.** Large, cross-cutting features, defined in plan
files `docs/plans/YYYY-MM-<slug>.md`: ordered phases, each with testable
acceptance criteria. Lifecycle: `draft` → **approved by the user** →
`in-progress` → `done` (then archived to `docs/history/plans/`). Only approved
plans may start; phases run strictly in order. Full ceremony (plan template,
review cadence, wave closure): `.agents/skills/prepass-roadmap`.

**Track B — fix queue.** Review findings, chores, small fixes. Items live in
`docs/PROGRESS.md` → "Fix queue" with stable IDs (review findings keep their
report's C/H/M/L IDs). Fixes commit as `fix: <theme> — <ids>`; tick the items
in the same commit. A "won't fix" decision becomes a DECISIONS.md entry —
never silence. Sizing rule: ≤3 related single-area items → queue batch;
otherwise → plan file (Track A).

**Reviews feed the loop:** a review produces ID'd findings in `docs/reviews/`,
findings enter the fix queue (or Capture), triage turns them into the next
wave.

## 5. Quality gates (run before every unit commit)

Everything is a `make <command>` target — use them, do not mix raw commands.
The full local gate is `make check` (fmt + clippy + tests + frontend tests);
`make test-judging` additionally runs the Docker-sandbox judging tests.
Which gate for which change: the `prepass-gates` skill.

- `make lint` / `make clippy` / `make fmt` — static gates (fmt + clippy, no warnings allowed)
- `make test` — full test suite (cargo test --workspace). **Always preceded by
  `make up`** — the target itself brings Postgres + Redis up and waits for them,
  so tests that need Postgres have it, locally and in CI (CI calls `make test` too)
- `make test-judging` — judging-engine integration tests (Docker sandbox; images pulled on demand)
- `make check` — fmt + clippy + `make test` + frontend tests (and `make web-check` for build)
- Frontend: `make web-check` (svelte-check + build); `make web-test` (vitest unit tests — markdown sanitization, theme logic)
- DB migrations apply cleanly on a fresh database (validated by every test's throwaway DB and `make db-migrate`)
- No secrets in the repo; `.env` is gitignored
- No hidden submission/subtask data exposed to the frontend (grep/assert endpoints if in doubt)
- Lint/format passes (rustfmt, eslint/prettier)

### 5a. Task runner discipline (make is the single entry point)

The repo has **one** canonical way to run everything. Use `make` targets, not the
raw underlying commands, so local dev, CI and the git hooks stay identical.

- `make dev` / `make dev-web` — run the app (API+worker, then the SvelteKit dev server)
- `make up` — ensure Postgres + Redis are running and healthy (creates `.env` from `.env.example` if missing); also the first step of `make test` / `make test-judging` / `make check` / `make dev` / `make db-migrate` / `make db-seed`
- `make test` / `make test-judging` / `make check` / `make build` / `make hooks` — tests, gates, builds
- `make down` — stop services (data persists in named volumes; `make clean` removes artifacts)
- Never run `cargo test --workspace`, `cargo clippy`, `pnpm check` etc. directly as the primary entry — call the make target (`make test`, `make lint`, `make web-check`) so the environment (services, `.env`, images) is prepared the same way everywhere.

**When you add a test step** (new suite, new tool, new gate), add a make target for it and wire it into `check`/CI — do not only document a bare command in docs or PROGRESS.md. If you rename or remove a target, update every place that documents it (README, docs/PROGRESS.md, AGENTS.md, CI, hooks).

## 6. Standing rules for agents

- **Never** mark a unit (plan phase or fix batch) complete unless its acceptance criteria are verified and gates pass (via `make check` or the blast-radius gate set).
- **Never** bypass a make gate in bulk; `SKIP_PRE_COMMIT=1` / `SKIP_PRE_PUSH=1` exist for emergencies only.
- **Never** commit half-finished work under a phase/fix commit. Partial progress goes in its own `wip:`-style commit or stays uncommitted.
- **Never** edit code in a review pass — the reviewer reports findings (D-007); fixes go through the implementer loop (§3).
- **Never** run untrusted submissions on the API host or outside the sandbox.
- **Never** expose hidden subtasks, expected outputs, or reference solutions to the frontend by default (the public reference-solution endpoint is a documented, pinned exception — D-001).
- **Never** bypass the rate limiter; it is checked at submission time.
- **Never** commit `.env` or secrets.
- Keep commits scoped: one unit = one commit; `wip:` commits allowed mid-unit but never presented as completion.
- If you need a new design decision, stop and document it in `docs/DECISIONS.md` — do not silently improvise.
- The frontend and API must speak only through typed JSON contracts (OpenAPI or generated types), not ad-hoc field shapes.
- Update `docs/PROGRESS.md` in the same commit as any unit completion or blocker. The tracker must agree with the active plan's checkboxes and the fix queue — if you find them drifted, fix the tracker first.

## 7. Where things live

| Need | Go to |
|---|---|
| Product spec, domain model, architecture, scoring | `docs/PLAN.md` (§1 decisions · §3 domain · §4 architecture · §5 sandbox & scoring · §6 curation · §9 v2 record) |
| Current state, queue, blockers, sessions | `docs/PROGRESS.md` (`make progress`) |
| Why something is the way it is | `docs/DECISIONS.md` |
| The active work wave (phases + acceptance criteria) | `docs/plans/` (named in PROGRESS "Current state") |
| What was done, phase by phase | `docs/history/` — `phases-v1.md`, `phases-v2.md`, `roadmap.md` (grep, never read whole) |
| Review records (ID'd findings) | `docs/reviews/` |
| Security posture, threat model, operator checklist | `docs/SECURITY.md` |
| Production deployment, backups, reverse proxy | `docs/DEPLOY.md` |
| Custom evaluator contract | `docs/EVALUATORS.md` |
| Test generators, stress testing, authoring tooling | `docs/TEST-TOOLING.md` |
| Task-specific how-to guides | `.agents/skills/` — incl. `prepass-orchestrator` ("Go" runs a whole approved plan) and `prepass-workflow-agent` (executes one phase) |
| User-visible changes | `CHANGELOG.md` |