# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
(DECISION: chosen over a plain release-notes list — the Added/Changed/Fixed
sections map cleanly onto the repo's phase structure, and the format is the
community standard for self-hosted software). This project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Version map: **0.1.0 = the original roadmap (phases 0–8)** — the MVP that
established the app; **0.2.0 = the v2 roadmap (phases 9–34**, recorded in
`docs/PLAN.md` §9**)** — reliable judging infrastructure, problem-setting,
better curation, community, competitive programming, and the security track.

## [Unreleased]

### Security

- **The worker container is no longer host-root-equivalent** (D-011 Option A;
  review finding H1): the Docker socket now lives on a new scoped
  `socket-proxy` service ONLY (haproxy ACLs — container lifecycle, image
  pull/inspect, volume inspect, info; build/commit/swarm/secrets/networks/
  plugins/system/auth/... stay denied). The worker reaches the daemon
  through it over the internal network (`DOCKER_HOST`), runs **non-root**
  (uid 1000) and carries the full hardening set (`cap_drop: ALL`,
  `no-new-privileges`, `read_only` rootfs + tmpfs `/tmp`, resource limits,
  log rotation). **Operators — upgrade note**: deployments ≤ 0.2.x must
  remove the old root-owned staging volume before upgrading
  (`docker volume rm prepass-staging` — ephemeral scratch, nothing
  persistent; the sources volume needs no action). See `docs/DEPLOY.md` §4.
- **`make e2e` no longer seeds a publicly-known admin by default** (review
  finding M4): the script fails fast — before any stack activity — unless
  `E2E_ALLOW_DEFAULT_ADMIN=1` is set (throwaway/CI stacks only) or BOTH
  `E2E_ADMIN_EMAIL` and `E2E_ADMIN_PASSWORD` are overridden with private
  values. CI's e2e job opts in (its stack is throwaway; volumes are reset
  every run). See `docs/DEPLOY.md` §7.1.
- **Backup artifacts are no longer world-readable** (review finding M5):
  `backup.sh` runs under `umask 077` and tightens the dest directory to
  `700` and every artifact to `600` — the dump holds Argon2 hashes, emails
  and handles; the sources tar holds user code. DEST must be private
  (`docs/DEPLOY.md` §8).
- **Real DB dumps no longer transit the Docker build context** (review
  finding M6): `.dockerignore` now excludes `backups/` (the default backup
  destination), env files at ANY depth (`**/.env`, `**/.env.*` — including
  the SvelteKit `apps/web/.env` convention the root-anchored lines missed),
  and the dump globs `**/*.sql.gz` / `**/*.tar.gz`.
- **CI runs least-privilege with immutable action pins** (review finding M8):
  the workflow sets a top-level `permissions: contents: read`, and every
  action is pinned to a full commit SHA (Dependabot maintains the pins) — a
  moved or compromised action tag can no longer execute with the repo token.
- **Production compose services are hardened** (review finding M9):
  postgres, redis, api, migrate, seed and seed-content now carry
  `cap_drop: ALL`, `no-new-privileges`, log rotation (10m × 3) and
  memory/CPU/pids limits; all six run a read-only rootfs. **Operators — upgrade note**: postgres and redis now
  start as their service users (required once capabilities are dropped —
  the entrypoints' gosu/setpriv paths need CAP_SETUID/CAP_SETGID);
  pre-existing volume ownership already matches, no data action needed.

### Fixed

- **Curation submissions are race-safe** (review finding M1): concurrent
  double-submissions of one statement can no longer create two pending
  requests — a new partial unique index (`WHERE decision = 'pending'`)
  makes the loser of the race get the usual 409 — and a statement can no
  longer be permanently locked out of curation by a double-click.
- **Timing-score fraud is closed** (review finding M2): a submission can no
  longer forge its measured runtime or peak memory — by pre-creating a
  read-only capture file — to score as instant or under-report memory. The
  judge now guarantees a forged capture is never read, so timing and
  time-limit verdicts always reflect the real measured run. (The hard memory
  gate was already enforced by the sandbox cgroup.)
- **Submissions are judged in the language they were written in** (review
  finding M7): editing a statement's language while its submissions sit in the
  queue no longer corrupts those results — each submission is staged, compiled,
  and run under the language recorded on the submission itself.

## [0.2.0] — 2026-12-10

The v2 roadmap (phases 9–34), organised by the six roadmap categories of
`docs/PLAN.md` §9.2. All phases have shipped (phase 34 — the security review
& final verification — closes the release).

### Added — reliable judging infrastructure (phases 9–12)

- **gVisor support** — `SANDBOX_RUNTIME=runc|runsc` (one env var away); the
  worker probes at startup and fails fast with install guidance when runsc is
  missing (never a silent fallback); CI verifies the containment suite under
  BOTH runtimes; memory/OOM scoring documented per runtime
  (`docs/SECURITY.md`).
- **Sandbox hardening** — explicit seccomp profile (graceful daemon
  fallback), staging disk watchdog (default 256 MB cap, kill on exceed),
  `--ulimit fsize` + `core=0`; the containment test suite (fork bomb → pids
  cap, memory hog → OOM, disk filler → watchdog, network probe → blocked,
  escape probes → denied, infinite loop → TLE).
- **Reliable queue** — processing-list handoff (BLMOVE/BRPOPLPUSH + LREM
  ack), startup recovery requeues while attempts remain (`JUDGE_MAX_ATTEMPTS`,
  default 3), transient-vs-permanent error classification, `WORKER_CONCURRENCY`
  with bounded spawning + graceful drain + horizontal-scaling docs; no lost
  jobs across worker crashes.
- **Accurate timing** — in-container program-time measurement (wrapper
  timestamps around the exec; container-boot overhead excluded), kill
  deadline = limit + `JUDGE_KILL_GRACE_MS`, `time_limit_exceeded`
  classification from measured time.
- **Languages: Rust, C, Go** — the data-driven language registry (image,
  extension, compile/run commands, binary name); digest-pinned images
  (`rustc -O` on `rust:1-alpine`, `gcc -O2 -std=c11` reusing the pinned gcc
  image, stdlib-only offline `go build` on pinned `golang:*-alpine`); API
  upload extensions + validation; frontend selects; per-language judging
  tests. The judge now spans Python, C++, Java, Rust, C, Go.

### Added — problem-setting toolkit (phases 20–21, 23)

- **Statement validation** — on-demand "Validate" runs every reference
  solution against ALL subtasks in the sandbox (auto-check pipeline reused);
  per-subtask reference timings recorded; a reference slower than a time
  target warns.
- **Quality lint** — server + client rule engine (limits coherence, files-mode
  shape, reference-language match, duplicate titles, md bounds); error
  findings BLOCK publish + curation submit, warnings pass.
- **Multiple reference solutions** (0..5, authoring UI) — used by validation
  and the curation auto-check.
- **File-mode authoring + display end-to-end** — per-subtask file editor
  (path+content rows, client validation mirrors the server rules), `files` in
  the I/O select, file-based input/expected rendered on statement, results and
  curation pages.
- **Test generators + stress testing** — Python generator programs (seed →
  input, expected computed by the reference solutions) run in the sandbox per
  seed; generate → review → save flow; stress-test action (solution × N
  generated cases, per-case report); authoring form helpers (bulk paste,
  templates, random cases).
- **Custom-evaluator polish** — the `{score, reason}` contract documented
  (`docs/EVALUATORS.md`) with starter templates; partial credit displayed in
  results; evaluator infrastructure failures split out as `runtime_error`
  (never disguised as wrong answers); failure modes pinned by tests.

### Added — better curation (phases 17–19, 24)

- **Revision history + diffs** — every edit snapshots the full content
  (creation baseline = revision 1); server-computed change summaries (md diff
  + subtask field-level changes); revision viewers for authors/curators;
  "changed since last review" on curation requests; requests pin the reviewed
  revision.
- **Statement integrity** — edits SUPERSEDE instead of delete (history never
  wiped); editing a curator-verified statement demotes it until re-approved;
  edits blocked while a curation request is pending.
- **Editorial review v2** — threaded reviewer comments (rate-limited,
  sanitized markdown), the editorial checklist (clarity, example quality,
  scorer correctness, test coverage, difficulty fit — rejection requires
  failed items → structured author feedback), and the quality panel (latest
  validation + lint findings + reference timings + revision diff beside the
  auto-check).

### Added — community features (phases 25–27)

- **Public profiles** (`/u/{handle}`) — handle, role badge, joined date,
  contribution history (statements + curation states, submission activity).
- **Lean reputation** — curator-accepted statement +10, first publish +1
  (deduped per statement — no farming); displayed on profiles + author links;
  audited event log.
- **Favourites + collections** — the heart toggle + "Favourites" browse
  filter; user collections (ordered, public/private) with CRUD + statement
  pages integration; admin/creator OFFICIAL collections.
- **Per-statement discussions** — two-level threaded comments (sanitized
  markdown, pagination), per-user cooldown + daily caps, report/flag flow into
  the moderator/admin queue, soft-delete by authors + moderators.

### Added — competitive programming features (phases 28–32)

- **Tags + difficulty ratings** — author-assigned tags (assign-or-create,
  tag pages `/tags/{slug}`, browse filters + badges) and the 1–5 difficulty
  rating (author-set, filterable, sortable).
- **Leaderboards** — per-statement + global boards over BEST scores
  (tie-break earliest-achieved), "your rank", public by default with the
  per-user opt-out honored (self/admin views excepted).
- **Timed practice sessions** — pick problems → start a self-paced session →
  submissions tagged → session summary (per-problem best, elapsed time,
  scores); lifecycle start/active/summary/abandon.
- **Contests** — scheduled windows (draft → published → finished/cancelled),
  ordered problem sets, visibility, submit-during-window tagging, management
  UI, public listing; **live standings** computed over the window (per-problem
  best, totals = sum of bests, earliest-achieved tie-break; LIVE until
  `ends_at`, FINAL after — the lazy auto-finish).

### Added — security track (phases 9–10, 34)

- **Session lifecycle** — `users.auth_version`: password change / admin reset
  invalidates every outstanding session; `JWT_ACCESS_TTL_SECS` default raised
  to 24 h (no more silent 15-min logouts); frontend "session expired" flow.
- **Abuse controls** — registration throttle (per-email sliding window),
  per-user rate limiter on write endpoints, admin password reset with
  one-time temp passwords.
- **Audit trail** — `audit_events` on privileged mutations (role change,
  rate-limit edit, password reset, statement close/reopen) + the admin
  "Recent activity" view.
- **CSP hardening** — the SPA's inline boot scripts hashed at startup and
  served as `script-src 'sha256-…'` (`'unsafe-inline'` dropped when a built
  SPA is configured).
- **`docs/SECURITY.md`** — threat model, isolation tiers (runc vs runsc),
  residual risks, disclosure policy, operator checklist; `make audit`
  (cargo audit + pnpm audit) as a CI gate; Dependabot.
- **Security review & final verification** (phase 34 — the release's closing
  step) — the authz matrix across every endpoint × role (table-driven, with a
  route-coverage pin against the router), hidden-data leak scans for all v2
  DTOs + the seeded surfaces (the response-body scan pattern reused), CSP hash
  verification in the production build (`make smoke`), the dependency-audit +
  gVisor CI verification, the `SECURITY.md` threat-model update (the v2
  application surfaces) + the finalized disclosure policy, **every worker-side
  output read-back path made symlink-safe and capped** (closing the Phase 9
  deferred finding — output collection, the capture readers, the evaluator
  prep, the generator + compiler captures), and the full gate run.

### Also in this release (platform & operations)

- **Design system + dark mode** (phase 13) — tokens, the UI component kit,
  the sanitized markdown renderer, the vitest gate.
- **Route migration + SPA polish** (phase 14) — every route on the component
  system, mobile nav, 375px-verified, a11y pass, refreshed landing, custom
  404/500.
- **Browser E2E harness + CI** (phase 15) — Playwright golden paths against
  the production stack (`make e2e`), extended per feature phase.
- **Operational readiness** (phase 16) — the storage abstraction
  (`packages/prepass-storage`, `STORAGE_DRIVER` fail-fast), backup/restore
  scripts + round-trip verification, sample reverse-proxy configs (Caddy +
  nginx), JWT-rotation procedure, resource-planning notes.
- **Moderation + statement lifecycle** (phase 18) — publish/unpublish, admin
  statement search/close/reopen, closed banners, owner access retained.
- **Browse search/filter/sort + account UX** (phase 22) — shareable URL
  state, profile settings, password change, owner-only source view.
- **First-run & release hygiene** (phase 33, this release) — the
  `seed-content` binary (idempotent by slug: eight starter statements across
  every comparison mode + both I/O modes + all six languages, authored by the
  seeded admin, each with example + hidden subtasks, verified reference
  solutions, tags and difficulty) + the official "Starter pack" collection;
  `make db-seed-content` / `make deploy-seed-content`; the optional
  first-run section in `docs/DEPLOY.md`; this changelog; the 0.2.0 version
  bump; `.github` issue/PR templates; the final docs pass.

## [0.1.0] — 2026-12-06

The original roadmap (phases 0–8) — the MVP that established the app.

### Added

- **Repository bootstrap & tooling** (phase 0) — the cargo + pnpm monorepo
  skeleton, `.env.example`, the dev docker-compose (Postgres + Redis), the
  root `Makefile` (the single entry point — §5a of `AGENTS.md`), CI-ready.
- **Database schema & migrations** (phase 1) — sqlx migrations for `users`,
  `statements`, `subtasks`, `submissions`, `judge_runs`, `subtask_results`,
  `curation_requests`, `scores`, `rate_limit_configs`; the dev admin seed.
- **Auth & API foundation** (phase 2) — Argon2id password hashing, HS256
  JWTs, email/password register/login/me, the role system
  (user/author/curator/moderator/admin), error types, config loading, health
  endpoints, pagination helpers.
- **Statements & subtasks** (phase 3) — statement/subtask CRUD with
  authoring-time validation (exactly one example + ≥1 hidden subtasks, memory
  ≤ harness max), the built-in comparison specs (exact, numeric tolerance,
  unordered lines, file diff) + the custom evaluator spec, browse tabs
  (Curated / User-created) with category badges; hidden subtask data never
  leaves the server.
- **Judging engine** (phase 4) — the Redis queue + pull-based workers; the
  Docker sandbox per run (pinned images, `--network none`, cpu/mem/pids
  limits, read-only rootfs, tmpfs workdir, non-root, seccomp); the
  Python/C++/Java pipelines; stdin + file-based I/O; scoring — output
  comparison, the time curve (≤ target → 1.0; target..limit → linear decay
  1.0→0.25; beyond → killed → 0.0), the memory hard gate; the aggregate over
  hidden subtasks only.
- **Submissions & results** (phase 5) — multipart source upload (rate-limited,
  15/user/hour default, admin-configurable), submission status tracking, the
  results page (per-subtask verdict/time/memory/score, aggregate, example
  preview, reference solution behind an explicit spoiler prompt), submission
  history.
- **Curation workflow** (phase 6) — submit-for-curation (statement + subtasks
  + reference solutions + evaluator); the sandbox auto-check (a broken
  reference rejects the request with detail); curator review with
  approve/reject + note; approval moves the statement to Curated; the
  "not curator-verified" badge + liability disclaimer everywhere
  user-created content appears.
- **Admin & rate limits** (phase 7) — role management, the jobs/submissions
  overview, the `RateLimitConfig` editor with the `updated_by` audit trail,
  moderator tools.
- **Hardening & deploy** (phase 8) — production Dockerfiles + the production
  compose profile, env-based config docs, health checks + graceful degradation
  (worker outages), digest-pinned sandbox images, the self-hosted deployment
  guide (`docs/DEPLOY.md`), the end-to-end smoke test, the security review
  pass.

[0.2.0]: https://github.com/noobOriginals/Prepass/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/noobOriginals/Prepass/releases/tag/v0.1.0
