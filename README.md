# Prepass

Web app that hosts short programming tasks. Users receive an example input set,
upload a single-file program, Prepass compiles/runs it against the hidden
subtasks, and returns an aggregate score based on output correctness, time
performance, and memory usage.

> Status: **v0.2.0** — the full roadmap (phases 0–34) is complete, including
> the phase-34 security review & final verification. A post-release code review
> is in flight (open findings: `docs/PROGRESS.md` → Fix queue). See
> `docs/PLAN.md` for the product design (§9: the v2 roadmap), `AGENTS.md` for
> the development workflow, and `CHANGELOG.md` for releases.

## Stack

| Layer | Tech |
|---|---|
| Frontend | SvelteKit (TypeScript) |
| API server | Rust + `axum` (serves the JSON API **and** the built SPA at `/`) |
| Worker | Rust (`prepass-worker`, judge sandbox adapter) |
| Queue | Redis (list-based; `prepass:judge`) |
| Storage | Postgres (metadata) + local disk for sources — **local disk now; S3-compatible driver planned** (abstraction in place: `packages/prepass-storage`, `STORAGE_DRIVER=local` only until then) |

## Frontend design system

The UI foundation (Phase 13) lives in the web app:

- **Design tokens** — `apps/web/src/app.css`: CSS custom properties for the
  palette (light + dark via `[data-theme]`), type/spacing scales, radii,
  shadows, focus ring, and transitions; `prefers-reduced-motion` is honored
  globally. Dark mode persists in `localStorage` (`prepass-theme`), follows
  `prefers-color-scheme` by default, and is applied before first paint by a
  CSP-hashed inline script in `src/app.html` (no flash). Runtime store:
  `src/lib/theme.ts`; nav toggle: `src/lib/components/ThemeToggle.svelte`.
- **Component kit** — `apps/web/src/lib/components/ui/` (Button, Input,
  Textarea, Select, Card, Badge, Tabs, Table, Modal, Alert, EmptyState,
  Skeleton, Pagination): token-driven, accessible, snippet-based.
- **Markdown** — `src/lib/components/Markdown.svelte` + `src/lib/markdown.ts`
  (marked + DOMPurify; strips scripts/event handlers/`javascript:`-style
  URLs; hardens links). Rendered on statement pages. Unit-tested
  (`make web-test`).

## Repository layout

```
apps/
  api/      # Rust + axum API server   (crate: prepass-api)
  e2e/      # Playwright browser tests (against the production stack)
  web/      # SvelteKit frontend        (package: web)
  worker/   # Judge worker              (crate: prepass-worker)
docs/       # PLAN.md (product design), PROGRESS.md (live tracker), DECISIONS.md,
            #   plans/ (approved work waves), history/ (archive), reviews/,
            #   DEPLOY.md, SECURITY.md, EVALUATORS.md, TEST-TOOLING.md
scripts/    # dev/CI helper scripts
.githooks/  # git pre-commit/pre-push hooks (make hooks)
.agents/    # project skills (Agent Skills format — DSH discovers .agents/skills/)
deploy/     # production compose profile + .env.example
docker/     # Dockerfiles + worker healthcheck (Phase 4/8)
migrations/ # Postgres migrations (Phase 1)
packages/   # shared crates — prepass-storage (storage abstraction, Phase 16)
```

## Quickstart

Prerequisites: Node.js + pnpm, Rust toolchain, Docker (with Compose).

```sh
cp .env.example .env        # dev defaults; never commit .env
make up                     # Postgres + Redis via docker compose (waits for health)
make db-migrate             # apply SQL migrations
make db-seed                # seed the dev admin user
make db-seed-content        # OPTIONAL: seed the starter content (8 statements + the
                            #   official "Starter pack" collection; idempotent by slug)
make dev                    # API + worker on the host (foreground)
make dev-web                # SvelteKit dev server (separate terminal)
```

Everything is a `make` target — `make test` / `make test-judging` / `make check`
bring up Postgres + Redis automatically (and create `.env` from `.env.example` on
first use), so the suites never silently skip for lack of services.

- API: http://127.0.0.1:8080/health
- Frontend: http://127.0.0.1:5173
- Browse statements: http://127.0.0.1:5173/statements (Curated / User-created tabs)

Authoring: sign in (or register) at `/login`, then `/statements/new` to create a
draft statement (example + ≥1 hidden subtasks) and publish it from
`/author/statements`. Public responses expose only the example subtask
(input + expected output + requirements); hidden subtasks, evaluator sources
and reference solutions never leave the server.

## Submissions & results

Submit a single source file from a published statement
(`/statements/<slug>/submit`). The API validates the upload (language
extension, size — default cap 256 KiB), enforces the per-user-hour rate limit
(`submission_per_user_hour`, default 15, admin-configurable), stores the
source, queues a judging job and returns a submission id. The worker then
compiles and scores the submission in the sandbox, updating
`queued → compiling → running → scored` (or `failed`, with a reason).

- Results page: `/submissions/<id>` — aggregate percentage, per-subtask
  verdict/time/memory/score, example preview (excluded from the aggregate),
  and the reference solution behind an explicit spoiler-warning prompt (never shown by
  default). Polls while the submission is in progress.
- History page: `/submissions` — your own submissions, newest first.

Key API endpoints:

| Endpoint | Description |
|---|---|
| `POST /api/statements/{slug}/submissions` | Multipart upload (`file` field); rate-limited |
| `GET /api/submissions` | Own history (`?statement_slug=`, `?page=`, `?per_page=`) |
| `GET /api/submissions/{id}` | Own submission detail + per-subtask results |
| `GET /api/statements/{slug}/reference-solution` | Reference solutions — published statements only, always explicit-prompt |

## Curation

User-created statements can be submitted for curation. The author (via
`/author/statements/{<slug>}/edit` → Curation panel) submits the statement;
the worker runs every reference solution against **all** subtasks (example
included) in the sandbox:

- **Auto-check passes** → the request stays `pending` for the curator.
- **Auto-check fails** → the request is rejected with the failure detail
  (per-subtask verdicts); the author may fix and resubmit.

Curators (and admins) review at `/curation` (an inbox of pending requests,
plus approve/reject for each) and see the statement text, the example and
hidden subtasks, the scorer, and the reference solutions (behind an explicit
prompt). Approving moves the statement to the **Curated** category — the
author remains the original uploader. Rejecting returns it to the author as
user-created, with the note as feedback. User-created statements always carry
the "not curator-verified" badge and a no-liability disclaimer (browse,
statement header and results page).

Key endpoints:

| Endpoint | Description |
|---|---|
| `POST /api/author/statements/{slug}/curation-requests` | Submit for curation (owner; published; user_uploaded; ref solutions required) |
| `GET /api/author/statements/{slug}/curation-requests` | Own requests for the statement (owner) |
| `GET /api/curation/requests?decision=pending|all` | Review inbox (curator/admin; default pending) |
| `GET /api/curation/requests/{id}` | Reviewer detail (curator/admin/owner) — includes hidden subtasks + reference solutions |
| `POST /api/curation/requests/{id}/approve` | Approve (curator/admin; blocked until auto-check passes) |
| `POST /api/curation/requests/{id}/reject` | Reject with required note (curator/admin) |

## Production deployment

The production profile runs the full stack on one self-hosted VM: Postgres + Redis
(named volumes) + API (serves the JSON API and the built SPA) + judge worker.
See **docs/DEPLOY.md** for the complete guide — first deploy, admin seeding,
health checks, sandbox image digest pinning, upgrades, operations.

```sh
cp deploy/.env.example deploy/.env   # set JWT_SECRET + POSTGRES_PASSWORD
make deploy-up
SEED_ADMIN_PASSWORD='<strong>' make deploy-seed        # the first admin (required)
make deploy-seed-content             # OPTIONAL: populate the site (starter content)
make smoke                           # end-to-end: register → publish → upload → scored 100%
```

The optional `deploy-seed-content` fills a fresh deploy with eight published
starter statements (every comparison mode, both I/O modes, all six languages —
each with example + hidden subtasks, a verified reference solution, tags and
a difficulty) and the official **"Starter pack"** collection. Idempotent by
slug — re-running never duplicates or overwrites. See **docs/DEPLOY.md §3**.

Operations (docs/DEPLOY.md §8–§11): `make backup DEST=./backups` (pg_dump +
sources-volume tar + manifest), `make restore DEST=./backups` (explicit
confirmation, never silent), `make verify-backup-roundtrip` (safe fidelity
proof against a throwaway database); sample reverse-proxy configs (Caddy +
nginx) in `deploy/examples/`; JWT-secret rotation procedure; resource-planning
notes. Uploaded sources live on local disk behind a storage abstraction
(`packages/prepass-storage`) — an S3-compatible driver is planned.

## End-to-end tests

Two layers verify a deployment, both against the **production stack**
(`deploy/`, project `prepass-prod`):

- `make smoke` — API-level golden path (`scripts/smoke.sh`): register →
  publish → upload → judged → 100%. Needs a running stack (`make deploy-up`).
- `make e2e` — the same golden paths **through the real browser UI**
  (Playwright/chromium, `apps/e2e`): register → author → publish → submit →
  scored 100%, the full curation path (auto-check → admin promotes a curator
  → approve → Curated badge), plus the UI verifications (custom 404, 375px
  mobile layout + nav, dark-mode persistence, modal focus trap, tab keyboard
  navigation). One command runs the whole lifecycle — throwaway `deploy/.env`
  if missing, `deploy-up`, health wait, admin seed, the suite, teardown — so
  local and CI run it identically.

```sh
make e2e                             # full lifecycle; E2E_KEEP_STACK=1 keeps the stack up
make e2e-browser                     # (pre-install the chromium browser; `make e2e` does it)
```

Every run creates its own users/statements (unique per-run identities), so
re-runs are safe. Failure artifacts: `apps/e2e/test-results/` (traces +
screenshots) and `apps/e2e/playwright-report/`. Details: **docs/DEPLOY.md
§7/§7.1**. CI runs both on `main` + manual dispatch (the `smoke` and `e2e`
jobs).

## Judging

`prepass-worker` consumes judging jobs from the Redis list (`prepass:judge`)
and executes each hidden subtask in a Docker sandbox (`--network none`,
`--read-only`, non-root `1000:1000`, CPU/PID/memory limits, swap disabled,
explicit seccomp profile, file-size/core ulimits, staging disk watchdog) with
pinned base images. It persists `judge_runs`, per-subtask `subtask_results`
and the cached aggregate in `scores`. Python is compiled in no step; C++ uses
`g++ -O2 -std=c++20`, C uses `gcc -O2 -std=c11`, Rust uses `rustc -O`
(single file, no Cargo), Java uses `javac` (javac requires the file name to
match the public class, so sources are staged as `<ClassName>.java`) and Go
uses `go build` against a staged minimal `go.mod` (stdlib-only, offline).
The per-language pipelines live in the worker's language registry
(`apps/worker/src/languages.rs`).

Each run writes stdout/stderr and (in file mode) output files under a per-run
staging directory, plus `.peakmem` from the cgroup peak-memory file (probe
chain — see docs/SECURITY.md). The scoring curve and memory gate are in
`apps/worker/src/scoring.rs`; verdicts follow docs/PLAN.md §5.

Sandbox isolation is one env var away from stronger: `SANDBOX_RUNTIME=runsc`
runs every sandbox under gVisor (user-space kernel). The worker probes the
runtime at startup and fails fast with install guidance when it is missing —
never a silent fallback. Full threat model, isolation tiers and operator
checklist: **docs/SECURITY.md**.

Testing the engine (requires Postgres + Docker with the pinned images pulled):

```sh
make test-judging   # or: PREPASS_RUN_DOCKER_TESTS=1 cargo test -p prepass-worker (after `make up`)
SANDBOX_RUNTIME=runsc make test-judging   # same suites under gVisor (CI: judging-runsc job)
```

Quick manual check:

```sh
prepass-worker --once <submission_id>   # single-submission mode
```

Note: per-subtask `time_ms` is measured IN-CONTAINER (the wrapper timestamps
around the program exec — Phase 11), so container-boot overhead is already
excluded; target thresholds should still leave headroom under gVisor (its
sentry interposes syscalls — docs/DEPLOY.md §6.1). The `io_mode = both`
statement mode is rejected at authoring time (400 — Phase 17) until the
semantics are defined; legacy rows are failed fast by the judge, never
silently scored.

`make help` lists all targets. `make test` runs the full suite
(unit + schema + API + curation + judge-integration tests, Postgres via make).
`make check` runs the full gate (fmt + clippy + `make test` + frontend tests +
frontend check). `make web-test` runs the frontend unit tests (vitest:
markdown sanitization, theme logic).
`make test-judging` adds the Docker-sandbox scoring + containment tests
(images pulled on demand). `make audit` runs the dependency vulnerability
gate (`cargo audit` + `pnpm audit`; also a CI job). `make test-schema` was
folded into `make test` — one target covers the whole suite. `make hooks`
installs git hooks that run `make lint` + frontend check on commit and
`make test` + frontend build on push (`SKIP_PRE_COMMIT=1` /
`SKIP_PRE_PUSH=1` to bypass in an emergency).

## Security

Untrusted code only ever runs inside the Docker sandbox (or gVisor when
`SANDBOX_RUNTIME=runsc`). The threat model, isolation tiers (runc vs runsc),
seccomp profile + fallback behavior, memory/OOM measurement under both
runtimes, staging disk watchdog, residual risks, disclosure policy and the
operator checklist live in **docs/SECURITY.md**. Dependency vulnerabilities
are gated by `make audit` (CI: `audit` job) and kept current by Dependabot
(`.github/dependabot.yml`).

## Development workflow

Work runs through a fixed loop — `AGENTS.md` is the operating manual: each
session completes one unit (a plan phase or a fix-queue item), hardened by an
implementer/reviewer delegation loop, recorded in the live tracker
(`docs/PROGRESS.md`, or `make progress`). Approved work waves live in
`docs/plans/`; the decision log in `docs/DECISIONS.md`; phase history in
`docs/history/`. Task-specific guides live in `.agents/skills/` (harnesses
with Agent Skills support — e.g. DSH — discover them automatically). Product
spec: `docs/PLAN.md`.
