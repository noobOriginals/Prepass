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
| Sandbox | Docker containers per run (pinned base images per language, `--network none`, CPU/memory/pids limits, read-only rootfs, tmpfs workdir, non-root user, seccomp; optional gVisor `runsc` runtime via `SANDBOX_RUNTIME` — phase 9) |
| Storage | Postgres (metadata) + local disk or S3-compatible object storage (sources/bundles) |
| Deploy | Docker Compose for dev; self-hosted VM for production; cloud-deployable |

Languages supported by the judge: **Python, C++, Java** (Rust, C, Go land in phase 12).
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
│   ├── e2e/                  # Playwright browser E2E suite (phase 15)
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

- [x] **Phase 7 — Admin & rate limits**
  - Goal: admin tooling.
  - Deliverables: admin API/UI to manage curators (role changes), view jobs/submissions (status, throughput), edit `RateLimitConfig` (submission_per_user_hour, default 15, admin-configurable) with audit trail (`updated_by`); moderator tools as specified.
  - Acceptance: admin can change rate limit and see it enforced; role changes take effect on next request; admin sees live job/submission counts.

- [x] **Phase 8 — Hardening & deploy**
  - Goal: production-ready self-hosted deployment.
  - Deliverables: production Dockerfile(s), docker-compose production profile, env-based config docs, health checks, sandbox base images pinned, README with self-hosted deployment steps, graceful degradation for worker outages, security review pass (untrusted code confinement, auth session handling, upload validation).
  - Acceptance: fresh VM can be deployed from docs; `docker compose up` works with no host-bound paths; end-to-end smoke test (register → create statement → upload → results) passes in CI or locally.

### v2 roadmap (phases 9–34)

The v2 roadmap is recorded in `docs/PLAN.md` §9 (approved 2026-12-08): five
roadmap categories — reliable judging infrastructure, problem-setting toolkit,
better curation, community features, competitive programming features — plus a
first-class security track. Work the phases below **strictly in order**, one
phase per commit, each reviewed before the next starts.

- [x] **Phase 9 — Sandbox hardening, gVisor support & containment**
  - Goal: production-grade isolation for untrusted code, proven by attack tests.
  - Deliverables: `SANDBOX_RUNTIME=runc|runsc` (default `runc`; worker probes at startup and fails fast with install guidance when runsc is missing — never a silent fallback); gVisor verification for peak-memory/OOM scoring (documented fallback if cgroup files differ under runsc); explicit seccomp profile with graceful daemon fallback; staging disk watchdog (default 256 MB cap, kill on exceed); `--ulimit fsize` + `core=0`; containment test suite (fork bomb → pids cap, memory hog → OOM, disk filler → watchdog, network probe → blocked, escape probes → denied, infinite loop → TLE) run under runc and runsc; CI job installing gVisor; `docs/SECURITY.md` (threat model, isolation tiers, residual risks, disclosure policy, operator checklist); `make audit` (cargo deny/audit + pnpm audit) in CI; Dependabot config.
  - Acceptance: containment tests green under runc **and** runsc (CI-verified); runtime switch works end-to-end with fail-fast on missing runsc; memory/OOM scoring correct on both runtimes; audit gate green.

- [x] **Phase 10 — Sessions, throttles & admin security tooling**
  - Goal: robust session lifecycle and abuse controls for a public-ready app.
  - Deliverables: `users.auth_version` + `password_changed_at`; JWT carries the version; middleware rejects stale tokens (password change / admin reset invalidates all outstanding sessions); `JWT_ACCESS_TTL_SECS` default raised to 86400 (fixes silent 15-min logouts); frontend 401 → `/login?next=` with "session expired" notice; registration throttle (per-email sliding window) + generalized per-user rate limiter (backed by `rate_limit_configs` keys) on write endpoints (statement create, curation submit); `audit_events` table wired into privileged mutations (role change, rate-limit edit, password reset) + admin "Recent activity" view; admin password reset (`POST /api/admin/users/{id}/reset-password`, admin-only, ≥8 chars, bumps auth_version, audit event, UI modal with one-time temp password); CSP hardening — hash the SPA inline boot script at startup and serve `script-src 'sha256-…'` (fallback + warning if not possible).
  - Acceptance: stale tokens rejected after password change/reset; registration throttled; audit events recorded + visible; admin reset works end-to-end; CSP serves hashed boot script in dev+prod; integration tests green.

- [x] **Phase 11 — Reliable queue, retries, worker scale & accurate timing**
  - Goal: no lost jobs, fair timing, tunable throughput (roadmap 1).
  - Deliverables: processing-list queue (`prepass:judge` → `prepass:judge:processing` via BLMOVE/BRPOPLPUSH + LREM ack; startup recovery requeues while `attempt < max` default 3, else fails with reason; payloads carry `attempt`); transient vs permanent `JudgeError` classification (transient requeue-then-fail; curation checks exhausted → request rejected with "auto-check could not complete"); `WORKER_CONCURRENCY` (default 1) with bounded spawning + graceful drain + horizontal-scaling docs; kill deadline = `time_limit_ms + JUDGE_KILL_GRACE_MS` (default 1000, env) + `time_limit_exceeded` classification when container time > limit even if not killed; processing depth in admin stats; stale PROGRESS timing note refreshed; runsc timing note in DEPLOY.md.
  - Acceptance: integration test kills a worker mid-job → new worker recovers/requeues it; retries fail-with-reason; concurrency >1 runs jobs in parallel without cross-talk; timing tests (sleep exactly at limit → not killed; beyond → TLE 0).

- [x] **Phase 12 — Languages: Rust, C, Go**
  - Goal: extend the judge beyond Python/C++/Java (roadmap 1).
  - Deliverables: additive migration extending the `language` enum (`rust`, `c`, `go`); data-driven language registry in the worker (image, extension, compile cmd, run cmd, binary name); pipelines + digest-pinned images (Rust `rustc -O` on `rust:1-alpine`; C `gcc -O2 -std=c11` reusing the pinned `gcc:14` image; Go staged minimal `go.mod` + `go build` on pinned `golang:*-alpine`); pins propagated to worker defaults, Makefile, compose, `.env.example`s, DEPLOY.md pin table; API upload extension map (`.rs`, `.c`, `.go`) + validation + DTOs; frontend language select + submit extension check; curation auto-check parity; per-language judging tests (trivial → 100%, compile failure → `compile_error`).
  - Acceptance: all three languages score 100% in `make test-judging`; authorable + submittable end-to-end; docs updated.

- [x] **Phase 13 — Design system, dark mode & rich-text foundations**
  - Goal: consistent UI foundation for all upcoming features.
  - Deliverables: design tokens in `app.css` (palette, type scale, spacing, shadows, focus-visible, reduced-motion) + dark mode (`[data-theme]`, nav toggle, localStorage + `prefers-color-scheme`, no-flash inline script); UI component library in `src/lib/components/ui/` (Button, Input, Textarea, Select, Card, Badge, Tabs, Table, Modal, Alert, EmptyState, Skeleton, Pagination); markdown renderer + sanitizer as shared infrastructure (`Markdown.svelte` + `#lib/markdown.ts`; marked + DOMPurify; strips scripts/event handlers/`javascript:` URLs; links `rel="noopener noreferrer"`); statement page renders markdown; vitest gate (`make web-test`) wired into `check`/pre-push/CI with sanitization unit tests.
  - Acceptance: `make web-check` + `make web-test` green; dark mode persists without flash; sanitizer tests prove script/event/`javascript:` stripping.

- [x] **Phase 14 — Route migration & SPA polish**
  - Goal: every route on the design system; polished first impression.
  - Deliverables: migrate all existing routes (~15) to the component system; mobile nav collapse; responsive tables/forms verified at 375px; a11y pass (labels, focus order, contrast); landing refresh (hero, how-it-works browse→upload→scored, feature grid, CTAs); about page aligned; `+error.svelte` (404/500 with home CTA) rendered for unknown routes via the SPA fallback.
  - Acceptance: all routes migrated; 375px usable; custom 404; gates green.

- [x] **Phase 15 — E2E harness & CI**
  - Goal: browser-level regression protection for golden paths.
  - Deliverables: `apps/e2e` Playwright package — golden path (register → author via UI → publish → submit → results 100%) + curation path (author submits → admin promotes curator → approve → Curated badge); admin seeded via `make deploy-seed`; `make e2e`; CI job mirroring the smoke job (production stack, main branch + manual dispatch). Every later user-visible phase extends these specs.
  - Acceptance: `make e2e` green locally and in CI.

- [x] **Phase 16 — Operational readiness**
  - Goal: storage abstraction, backups, deploy hardening.
  - Deliverables: `packages/prepass-storage` crate (`trait Storage { write_key, read_key }` + `LocalDriver`); API + worker depend on it; `STORAGE_DRIVER` accepts only `local` (fail-fast, "S3 planned" message); README/DEPLOY/PLAN storage claims corrected; `scripts/backup.sh` (pg_dump + storage-volume tar → DEST) + `scripts/restore.sh` (explicit confirmation) + `make backup`/`make restore` + DEPLOY.md backup/restore section (cron example; Redis queue state ephemeral); round-trip verified; sample reverse-proxy configs (Caddy + nginx) with TLS + security headers; JWT-secret rotation procedure; resource-planning notes (concurrency × per-run limits).
  - Acceptance: refactor behavior-identical (existing tests green); backup/restore round-trip verified; docs merged.

- [x] **Phase 17 — Statement integrity & edit policy**
  - Goal: edits never destroy history or void curation.
  - Deliverables: additive migration (`subtasks.is_current` + backfill, drop old position unique, partial unique index `WHERE is_current`; `statements.closed_by/closed_at/closed_reason`); supersede-instead-of-delete on edit (fixes the `ON DELETE CASCADE` history wipe); all subtask reads filter `is_current` (API list/detail/author view; worker `load_submission` + `check.rs`); 409 while `curation_status='pending'`; editing a `curated`+`approved` statement demotes it to `user_uploaded`/`none` (badge/tab/disclaimer follow); `io_mode='both'` rejected at authoring (400); delete requires draft **and** zero submissions; frontend edit-policy notices; submissions tests moved to a dedicated test queue.
  - Acceptance: tests prove edit-preservation (submit → judge → edit → old results intact with positions; new submissions judge new subtasks), demote-on-edit, pending lock, both-400, delete rule.

- [x] **Phase 18 — Moderation & statement lifecycle**
  - Goal: full lifecycle (draft → published → closed) with takedown tools.
  - Deliverables: `POST /api/author/statements/{slug}/unpublish` (owner; published→draft, curation untouched); admin + moderator `GET /api/admin/statements?q=&status=` (paginated), `POST …/close` (reason; sets close fields; audit event), `POST …/reopen` (clears; audit event); approving a request on an unpublished statement → clear 409 + curator banner; frontend author-list status chips + unpublish, admin "Statements" tab (search/close/reopen), results-page closed banner (owner access retained).
  - Acceptance: authz tests green (moderator close OK, plain user 403); closed statements vanish from browse and reject new submissions while owners keep results access.

- [x] **Phase 19 — Revision history & diffs**
  - Goal: every edit recorded and reviewable (roadmap 3).
  - Deliverables: `statement_revisions` table (statement_id, revision_no, author_id, snapshot jsonb — title/md/language/io_mode/reference_solutions + subtasks array, created_at); snapshot written on every edit; `curation_requests.revision_no` pins a request to the reviewed version; revision list/detail API (author/curator) with server-computed change summary (md diff + subtask field-level changes); UI revision viewers for authors/curators + "changed since last review" indicator on curation requests.
  - Acceptance: every edit creates a revision; authors/curators browse + diff; curation pinned to a revision; tests green.

- [x] **Phase 20 — Statement validation, quality lint & reference solutions**
  - Goal: authors validate statements before curation (roadmap 2).
  - Deliverables: on-demand validation — "Validate" action enqueues a `validate_statement_id` job reusing the auto-check pipeline (reference solutions vs ALL subtasks, no curation request); result stored in `statement_validations` (status/passed/detail/per-subtask reference timings) + author polling UI; warning when a reference exceeds a subtask time target; quality lint (server + client: limits coherence, files-mode shape, reference-language match, duplicate-title detection, md bounds) surfaced before publish/curation; multiple reference solutions UI (0..5: language + source, prefilled on edit) used by validation/auto-check.
  - Acceptance: validate runs end-to-end and surfaces per-subtask reference timings; lint blocks bad shapes; multi-solution authoring works; tests (API + worker) green.

- [x] **Phase 21 — File-mode authoring & display**
  - Goal: file-based I/O fully usable in the UI.
  - Deliverables: StatementForm per-subtask file editor (path+content rows, add/remove; client validation mirrors server rules — relative paths, no traversal, ≤16 files, ≤64 KiB/file, ≤256 KiB total; base64 on submit); `files` enabled in the I/O select; comparison select restricted to `file_diff`/`custom_evaluator` in files mode; public example DTO extended; statement page, results page, and curation review render file-based input/expected (path + content blocks).
  - Acceptance: author creates a file-mode statement end-to-end; it judges correctly; display pages render files; tests green.

- [x] **Phase 22 — Browse search, filter & account UX**
  - Goal: discoverability + account self-service.
  - Deliverables: `GET /api/statements` gains `q` (title ILIKE, escaped), `language` (enum-validated), `sort` (newest|oldest|title whitelist); UI controls with shareable URL state; `/account` settings page (profile info, change handle, change password via `PATCH /api/me` — now bumps `auth_version`); owner-only `GET /api/submissions/{id}/source` + collapsible "Your submitted code" card on results (clear 404 if missing).
  - Acceptance: search/filter/sort URL-shareable; password change invalidates old sessions; source view owner-only; tests green.

- [x] **Phase 23 — Test generators, stress testing & special-judge polish**
  - Goal: CP-grade problem-setting tooling (roadmap 2).
  - Deliverables: `statements.generator_source` (+ args) — Python program reading a seed from argv, printing subtask input; "Generate tests" runs the generator per seed **in the sandbox** and computes expected outputs via each reference solution, returning candidate subtasks into the authoring form (author reviews/edits; saved via existing PUT — no new subtask schema); lightweight form helpers (bulk paste, templates, random-case builder); stress-test action (chosen solution × N generated cases, per-case pass/fail report); custom-evaluator templates + contract docs + partial-credit display in results + evaluator failure-mode tests.
  - Acceptance: generate → review → save flow works; stress test reports per-case results; templates documented; generator runs sandboxed + capped + tested.

- [x] **Phase 24 — Curation v2: editorial review & comments**
  - Goal: structured, communicative curation (roadmap 3).
  - Deliverables: `curation_comments` (request_id, author, body markdown, soft-delete) + API + threaded UI on the review page and the author's curation panel (in-app badge — no email); rate-limited via the phase-10 limiter; markdown via the sanitized renderer; editorial checklist stored on requests (clarity, example quality, scorer correctness, test coverage, difficulty fit) with rejection requiring failed items → structured author feedback; quality panel showing latest validation + lint findings + reference timings + revision diff alongside the auto-check.
  - Acceptance: comment thread works both sides with rate limits + sanitization; checklist enforces structured rejections; quality panel renders; E2E curation spec extended; tests green.

- [x] **Phase 25 — Profiles, contribution history & reputation**
  - Goal: visible contributor identity (roadmap 4).
  - Deliverables: public profiles `/u/{handle}` (handle, role badge, joined date, contribution history — statements authored w/ curation states, submission activity); lean reputation — `users.reputation` + `reputation_events` log; awards: curator-accepted statement +10, first publish of a user-created statement +1 (dedup per statement — no farming); displayed on profiles + author links.
  - Acceptance: profiles render publicly (no private data); awards fire on curation/publish with audit log; tests green.

- [x] **Phase 26 — Favourites & collections**
  - Goal: problem organisation (roadmap 4).
  - Deliverables: `favorites` (user, statement) + toggle API + heart on statement pages + "Favourites" browse filter; `collections` (owner, title, description, visibility public/private) + `collection_items` (ordered) + CRUD API + `/collections` + `/collections/{slug}` pages + "Add to collection" on statement pages; admin/creator official collections.
  - Acceptance: favourite round-trip + filter works; collections CRUD + visibility enforced; tests green.

- [x] **Phase 27 — Discussions & community moderation**
  - Goal: per-statement discussion with abuse controls (roadmap 4).
  - Deliverables: `discussion_comments` (statement, user, parent → two-level threading, markdown body ≤10k, soft-delete) + API + UI (sanitized markdown, pagination); per-user rate limits (cooldown + daily cap via the phase-10 limiter); report/flag flow (`comment_reports`) → moderator/admin queue (reuses the phase-18 admin surface); soft-delete by comment author + moderators/admins.
  - Acceptance: threads post/reply/render safely; rate limits enforced; reports reach the moderator queue; deletion respects soft-delete; E2E extended; tests green.

- [x] **Phase 28 — Tags & difficulty ratings**
  - Goal: problem metadata (roadmap 5).
  - Deliverables: `tags` + `statement_tags` (authors assign/create; curators may adjust on approval); browse filters + tag pages (`/tags/{slug}`) + statement badges; `statements.difficulty` (1–5, nullable, author-set) + authoring select + browse filter/sort + badges.
  - Acceptance: tagging + difficulty authorable, filterable, displayed; tests green.

- [x] **Phase 29 — Leaderboards**
  - Goal: competitive rankings (roadmap 5).
  - Deliverables: `scores` migration tracking **best** + latest per (user, statement) (`GREATEST` in `upsert_score`); `users.leaderboard_opt_out` (default false) + profile setting; per-statement leaderboard API (top N by best, tie-break earliest-achieved, "your rank" row) + global leaderboard (sum of per-statement bests — formula documented); UI leaderboard cards on statement pages + `/leaderboards` page; public by default, opt-out honored (except self/admin views).
  - Acceptance: best-score tracking verified; opt-out excluded from public boards; rank rendering correct; tests green.

- [x] **Phase 30 — Timed practice sessions**
  - Goal: self-paced timed practice (roadmap 5).
  - Deliverables: `practice_sessions` (user, time budget, status) + `practice_session_items`; flow: pick problems (browse/collection) → start session → statement pages offer "solve in this session" → submissions tagged `practice_session_id` → session summary (per-problem best during session, elapsed time, scores); lifecycle start/active/summary/abandon; self-paced (no synchronized start).
  - Acceptance: session lifecycle works; submissions tagged; summary accurate; tests green.

- [x] **Phase 31 — Contests: model, management & participation**
  - Goal: scheduled contests (roadmap 5, final category).
  - Deliverables: `contests` (slug, title, description_md, starts_at/ends_at UTC, status draft→published→finished/cancelled, creator, visibility) + `contest_problems` (ordered); submissions tagged `contest_id` when inside the window; management UI (creator/admin: create, schedule, add/remove problems, publish, finish/cancel); contest pages (problem list, window status, submit-during-window flow); public contest listing.
  - Acceptance: contest lifecycle + participation tagging work; visibility enforced; tests + E2E green.

- [x] **Phase 32 — Contests: standings & rules**
  - Goal: contest rankings.
  - Deliverables: standings engine — per-problem best submission inside the window (aggregate pct); user total = sum of per-problem bests; tie-break earliest-achieved; live standings until `ends_at`, final after; auto-finish transition (worker or lazy compute — decided at implementation, documented).
  - Acceptance: standings correct under seeded submissions (incl. out-of-window exclusions); final/live states; tests green.

- [x] **Phase 33 — First-run & release hygiene**
  - Goal: a fresh deploy feels complete.
  - Deliverables: `seed-content` binary (idempotent by slug) — statements covering stdin/exact, numeric tolerance, unordered lines, files mode, custom evaluator, plus the new languages where sensible; each with example + hidden subtasks + reference solutions + tags/difficulty; authored by the seeded admin; official "Starter pack" collection; `make db-seed-content` + `make deploy-seed-content`; DEPLOY.md optional first-run section; `CHANGELOG.md` (0.1.0 = phases 0–8; 0.2.0 = v2 roadmap); version bump api/worker/web → 0.2.0; `.github` issue/PR templates; final docs pass.
  - Acceptance: fresh deploy + seed shows a populated, working site; versioning/changelog/templates in place; gates green.

- [x] **Phase 34 — Security review & final verification**
  - Goal: prove the security posture before release.
  - Deliverables: authz matrix tests across every endpoint × role (incl. admin statements, comments, reports, collections, contests, leaderboards); hidden-data leak scans for all new DTOs (response-body scan pattern reused); CSP hash verification in the production build; dependency audits + gVisor CI verification green; `SECURITY.md` threat-model update + disclosure policy final; full gate run (`make check && make test-judging && make web-test && make e2e && make smoke && make audit`).
  - Acceptance: all gates green; security review checklist signed off in PROGRESS.md.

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
- Frontend: `make web-check` (svelte-check + build); `make web-test` (vitest unit tests — markdown sanitization, theme logic)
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
