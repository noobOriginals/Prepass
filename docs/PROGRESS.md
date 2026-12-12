# Prepass — progress tracker

The 30-second answer to "what's done, what's next?" — read at session start,
right after AGENTS.md. **Slim by design**: current state, capture, fix queue,
blockers, recent sessions. Per-phase operational history is archived in
`docs/history/` (append-only — grep for the phase you need, never read whole).

**Rules**

- This file = what's true NOW. Plans (what's next) live in `docs/plans/`;
  reasons in `docs/DECISIONS.md`; history in `docs/history/`.
- Update in the same commit as any work: unit completion, blocker, review
  landing, session end. A stale tracker is worse than none — fix drift first.
- Track A units are plan-file phases; Track B units are fix-queue items
  (AGENTS.md §4). Don't duplicate `docs/PLAN.md` product spec here.
- Everything runs through `make` (AGENTS.md §5) — never raw cargo/pnpm as the
  entry point. `make progress` prints this file.

## Current state

- **Release**: 0.2.0 — tags `v0.1.0` (phase 8, 2026-12-06) + `v0.2.0`
  (`ff25afe`, phase 34). v1 (phases 0–8) + the v2 roadmap (phases 9–34) are
  complete; per-phase records: `docs/history/`.
- **Open security backlog**: the 2026-12-10 deep code review
  (`docs/reviews/2026-12-full-code-review.md`) found 38 findings (C1, H1,
  M1–M9, L1–L27). M3 fixed doc-side (`cbb1933`, `.env.example` completed in
  R-phase 2); L19 + L20 recorded as accepted decisions (D-001 / D-002);
  **C1 fixed in R-phase 1, H1 in R-phase 2, M1 in R-phase 3, M2+M7 in
  R-phase 4, M4+M5 in R-phase 5, M6+M8 in R-phase 6, M9 in R-phase 7** — 25
  remain open (the two L batches), and **no finding blocks public deployment
  anymore** (the two blockers are closed). The R-phase 1 review added 3 follow-ups
  (M-NEW-1, L-NEW-2, L-NEW-4 — `docs/reviews/2026-12-r-phase-1-review.md`)
  and the post-R2 security re-review added 3 more (R2-NEW-1/2/3 —
  `docs/reviews/2026-12-post-r2-security-review.md`). All are the fix queue
  below.
- **Active track**: post-review remediation. The plan
  (`docs/plans/2026-12-review-remediation.md`) is **in-progress**
  (approved 2026-12-11, D-008): 12 phases covering all 35 open findings +
  carry-overs F1–F3. **R-phase 1 (C1) done 2026-12-11**: symlink-safe worker
  staging writes (`apps/worker/src/safepath.rs` guarded write path, per-run
  dir resets + `/work` isolation, worker-private 0700 run root; +20 pins).
  **R-phase 2 (H1) done 2026-12-11**: worker container hardening + scoped
  socket proxy (D-011 Option A) — the docker socket lives on the new
  `socket-proxy` service ONLY (digest-pinned Tecnativa base, explicit ACL
  grant/deny env, vendored haproxy template with 10m→2h wait timeouts);
  worker non-root uid/gid 1000, `read_only` + tmpfs `/tmp`, cap_drop ALL,
  no-new-privileges, resource limits; CI `compose` job gained the H1 boundary
  guard. Live demo recorded in Recent sessions below. Post-R2 security
  re-review: findings, none blocking (3 LOW queued).
  **R-phase 3 (M1) done 2026-12-11**: curation race backstop — partial unique
  index `curation_requests_one_pending_per_statement_uniq` (migration 0019;
  defensive pre-check fails loudly on legacy duplicate pendings), SQLSTATE
  23505 → the existing 409, statement `curation_status` flip guarded in the
  tx (`AND <> 'pending'` + rows_affected → rollback + 409). Race + drift +
  schema pins; `make check` ✓ (598 rust + 177 web); D-007 reviewer verdict
  GOOD (independent re-run). **R-phase 4 (M2 + M7) done 2026-12-11**:
  unforgeable timing captures + judge-by-submission-language. M2 landed as a
  two-half guarantee after the D-007 reviewer showed `rm -f` alone is defeatable
  (the program owns its run dir in production → `chmod . 0555` → both rm and
  the write fail, so a planted 444 capture survives): wrapper-side UNCONDITIONAL
  `rm -f` before each capture write + a reader-side owner-write tampering guard
  (`capture_is_trusted` — symlink OR missing owner-write → `None` → fallback),
  wrappers pin `umask 022` so fresh captures are always owner-writable. M7
  stages/compiles/runs the submission against `submission.language` (io_mode
  resolution untouched; check/generation keep `statement.language` — author-alone
  pipelines). D-007 loop: 2 implement rounds (reviewer findings R4-1..R4-4 all
  fixed), verdict GOOD; gates `make check` ✓ (605 rust + 177 web) +
  `make test-judging` ✓ (167). **R-phase 5 (M4 + M5) done 2026-12-12**:
  e2e admin opt-in + backup artifact permissions — `scripts/e2e.sh` fails
  fast (before any docker/pnpm activity, and before the teardown trap is
  armed) when either resolved admin credential is still the public repo
  default, unless `E2E_ALLOW_DEFAULT_ADMIN=1` or BOTH credentials are
  overridden; defaults moved to named constants so the guard can't drift
  fail-open; CI's `e2e` job sets the opt-in (throwaway stack); warning in
  DEPLOY.md §7.1 + `make help`. `backup.sh` runs under `umask 077` +
  explicit `chmod 700` dest / `600` artifacts; DEPLOY.md §8 notes DEST must
  be private. D-007 loop: 1 implement round, reviewer verdict GOOD (8
  fail-closed probes + both passage paths + perms demo re-run independently).
  **R-phase 6 (M6 + M8) done 2026-12-12**: build context + CI token scope —
  `.dockerignore` now excludes `backups/` (the default backup DEST), any-depth
  env files (`**/.env`/`**/.env.*` — covering the SvelteKit `apps/web/.env`
  convention the root-anchored lines missed), and the dump globs
  (`**/*.sql.gz`/`**/*.tar.gz`), so real DB dumps stop transiting the repo-root
  build context; `ci.yml` gains top-level `permissions: contents: read` + all
  24 actions SHA-pinned (checkout v4.4.0, rust-toolchain stable-tip, rust-cache
  v2.9.3, pnpm/action-setup v4.4.0, setup-node v4.4.0 — dependabot maintains
  the pins). Sentinel demo + independent pin re-resolution recorded in the
  session entry below. D-007 loop: 1 implement round, reviewer verdict GOOD.
  **R-phase 7 (M9) done 2026-12-12**: production compose hardening —
  postgres/redis/api/migrate/seed/seed-content all carry `cap_drop: [ALL]` +
  `no-new-privileges` + resource limits + log rotation + `read_only`
  rootfs; postgres/redis start as their service users (the entrypoints'
  gosu/setpriv paths need CAP_SETUID/CAP_SETGID that cap_drop removes —
  `user:` override is the required enabler; pre-existing volume ownership
  already matches, no data action for operators). postgres's socket dir
  rides a uid-70 tmpfs. D-007 loop: 1 implement round, reviewer verdict
  GOOD (independent 71/71 jq render assertions + full live demo incl.
  `smoke.sh` 100% + SIGKILL crash-recovery + independent `make check`
  re-run); 1 non-blocking CHANGELOG wording fix (R7-1) folded in.
  Next step: R-phase 8 (R4 triage — **user-collaborative phase**, not
  autonomously executable).
- **Last gate run** (R-phase 7, 2026-12-12): `make check` ✓ exit 0 (lint,
  test 605, web-test 177, svelte-check 0 errors — implementer + reviewer
  independent re-runs) + the recorded compose-hardening demos in the session
  entry below (config-only blast radius — `deploy/docker-compose.yml` +
  CHANGELOG, no worker/sandbox/API change, so `make test-judging` not
  required; `smoke.sh` re-run green locally by the reviewer).
  Last FULL run: phase 34 — e2e ✓ (23/23), smoke ✓, audit ✓ (0 vulns; the
  tracked chrono warning); e2e/smoke/audit not re-run per unit.
- **Docs & workflow restructured** 2026-12-11: three-layer doc model (AGENTS.md
  / `.agents/skills/` / `docs/`), two work tracks, implementer/reviewer
  delegation loop — decisions D-005…D-010.

## Capture (untriaged)

One-line entries (date + source). Triage into queue items or plan phases;
keep this section short.

- (empty)

## Fix queue (Track B)

| ID | Item | Source | Batch | Status |
|---|---|---|---|---|
| C1 | Sandbox symlink-following write paths → arbitrary-path, arbitrary-content write as root (worker) | review C1 | R1 | fixed — R-phase 1 (`7b091f8`) |
| H1 | Worker container is host-root-equivalent (docker socket, no compensating restrictions) | review H1 | R1 | fixed — R-phase 2 (`529335b`) |
| M1 | Concurrent curation submissions race → statement permanently locked out of curation | review M1 | R2 | fixed — R-phase 3 (`1e740cb`) |
| M2 | Submitted program can forge `.etime`/`.peakmem` → timing-score fraud / TLE bypass | review M2 | R2 | fixed — R-phase 4 (`7277026`) |
| M7 | Worker judges with the statement's current language/io_mode, not the submission's recorded one | review M7 | R2 | fixed — R-phase 4 (`7277026`) |
| M3 | Documented `openssl rand -base64 32` breaks `DATABASE_URL` ~50% of the time | review M3 | — | fixed doc-side (`cbb1933`: hex; `.env.example` completed in R-phase 2) |
| M4 | `make e2e` seeds a publicly-known ADMIN into the production stack; persists across `deploy-down` | review M4 | R3 | fixed — R-phase 5 (`aad1021`) |
| M5 | `backup.sh` writes backup artifacts world-readable (644) | review M5 | R3 | fixed — R-phase 5 (`aad1021`) |
| M6 | `.dockerignore` does not exclude `backups/` — real DB dumps enter the build context | review M6 | R3 | fixed — R-phase 6 (`6ade76c`) |
| M8 | CI: no `permissions:` block; actions tag-pinned, not SHA-pinned | review M8 | R3 | fixed — R-phase 6 (`6ade76c`) |
| M9 | Production compose services lack resource limits + container hardening | review M9 | R3 | fixed — R-phase 7 (`07d31bd`) |
| L1–L18 | Low-severity batch (timing oracle, pagination overflow, error-string leaks, Java class-extraction, …) | review L1–L18 | R4 | triage pending |
| L21–L27 | Low-severity batch part 2 (encodeURIComponent sweep, aux-fetch downgrade, `style` survives sanitize, Redis auth, `.env.example` gaps, doc nits, smoke leftovers) | review L21–L27 | R4 | triage pending |
| M-NEW-1 | Per-run disk watchdog dropped the per-job total cap — worst case runs × 256 MB (~51 GB, 100-subtask job); availability | R-phase 1 review | — | open — §6 note landed; fix = post-read-back cleanup or job-wide budget |
| L-NEW-2 | `safepath::chown_sandbox` comment claims chown doesn't follow symlinks (it does; lchown doesn't) — switch to `lchown` or correct the comment | R-phase 1 review | — | open |
| L-NEW-4 | Heartbeat write (`queue.rs`) unguarded — pre-existing, outside staging scope; low exploitability | R-phase 1 review | — | open — triage (fix vs won't-fix) |
| L-NEW-3 | PROGRESS gate-run line stale (tracker drift) | R-phase 1 review | — | fixed in R-phase 1 record |
| R2-NEW-1 | CI boundary guard pins the ACL env + socket-mount location, but not the vendored template / worker hardening set / host-equivalence escapes (current state verified clean — drift protection) | post-R2 re-review | — | open — extend the CI `compose` guard + pin the template hash |
| R2-NEW-2 | SECURITY.md §1/§7.1 describe IMAGES/VOLUMES grants ("pull/inspect", "inspect") narrower than the prefix-wide ACL actually grants (CONTAINERS ceiling already disclosed/accepted) | post-R2 re-review | — | open — one-sentence security-model precision fix |
| R2-NEW-3 | Upgrade note's `docker volume rm prepass-staging` fails verbatim on a running ≤0.2.x stack (volume in use) — the down → rm → up sequence is not spelled out | post-R2 re-review | — | open — doc sequence fix |
| R4-NEW-1 | `capture_is_trusted` accepts non-regular files — a FIFO planted as `.etime`/`.peakmem` (dir-locked run, production only) blocks `read_to_string` → judging-thread hang (availability, not forgery) | R-phase 4 review | — | open — one-liner: add `meta.is_file()` to `capture_is_trusted` (reviewer-suggested; pre-existing sliver, narrowed — not introduced — by R-phase 4) |
| L19 | Reference-solution endpoint public (UI spoiler gate is UX, not access control) | review L19 | — | by design — D-001 (SECURITY.md risk 9) |
| L20 | Access token in localStorage (XSS-impact amplifier) | review L20 | — | accepted trade-off — D-002 (SECURITY.md risk 10) |
| F1 | `PATCH /api/me` current-password throttling (needs a design decision first: failure-only counting, rate-limit key, lockout-DoS) | phase 22 carry-over | R5 | open |
| F2 | sqlx 0.9.x upgrade (clears the two documented audit ignores) | phase 9 note | R5 | open |
| F3 | Seed exists-check → insert non-atomic; apps/e2e package version 0.0.0 | phase 33 polish | R5 | open |

Batches R1–R5 refer to the review-remediation wave (plan file in-progress —
see Current state): R1 = C1+H1 (both done) · R2 = M1,M2,M7 (all done) ·
R3 = M4–M6,M8,M9 · R4 = L-triage · R5 = carry-overs. Batch "—" items come
from the R-phase 1 review (`docs/reviews/2026-12-r-phase-1-review.md`),
the post-R2 security re-review
(`docs/reviews/2026-12-post-r2-security-review.md`), and the R-phase 4 D-007
review (R4-NEW-1) and await triage. Tick items + note the fix commit in the
same commit; a "won't fix" becomes a DECISIONS.md entry, not silence.

## Blockers

- None.

## Recent sessions

Newest first, 1–3 lines each.

- 2026-12-12 — R-phase 7 (M9): production compose hardening. postgres,
  redis, api, migrate, seed + seed-content (sibling one-shot) all gained
  `cap_drop: [ALL]`, `no-new-privileges`, `deploy.resources.limits`
  (postgres 2cpu/1g/256pids · redis 1cpu/512m/128 · api 2cpu/1g/256 ·
  one-shots 1cpu/256m/128), log rotation 10m×3, and `read_only: true` —
  "where feasible" resolved to ALL six: postgres's socket dir + temp space
  ride tmpfs (`/run/postgresql:uid=70,gid=70,mode=0755` — a plain tmpfs is
  root-owned and the socket would fail), redis's WORKDIR=/data is the
  writable volume, api's only write path is the sources volume (+ an unused
  `tmpfs: [/tmp]` insurance). The two `user:` overrides are required
  enablers, not scope creep: the pinned entrypoints drop privileges via
  gosu/setpriv, which need CAP_SETUID/CAP_SETGID that cap_drop removes —
  verified against the images' entrypoint source (the root branches incl.
  their recursive `find … chown` never run at uid≠0, so no EPERM path).
  Upgrade path proven safe: old root-based runs chowned the whole volume
  trees recursively, so pre-existing pgdata/redisdata are already uid-70/999
  — no data action for operators. D-007 loop: 1 implement round; reviewer
  verdict GOOD — independent 71/71 jq render assertions (all six services +
  worker/socket-proxy byte-identical + the H1 boundary guards still pass),
  full independent live demo on fresh AND reused volumes (all healthy,
  migrate exit 0, 0 restarts / 0 OOM kills, `pg_isready` accepting,
  `redis-cli ping` PONG, docker inspect runtime enforcement),
  `./scripts/smoke.sh` green end-to-end (submission judged 100%),
  SIGKILL'd-postgres crash recovery (WAL redo → healthy), and an
  independent `make check` re-run (605 rust + 177 web, exit 0). One
  non-blocking finding R7-1 (CHANGELOG under-claimed the read_only scope —
  "postgres, redis and api" vs all six) folded into the commit per the
  reviewer's prescribed one-line fix. CI run 48903359217 on the phase push:
  **all 9 jobs green** — core (rust/test/web/judging/audit/compose) + slow
  (judging-runsc, smoke, e2e). Gotcha (not repo): the pre-prod
  volumes were gone at demo time (prior e2e teardown), so the implementer's
  demo ran on fresh volumes; the reviewer's re-run covered the
  reused-volume path. Next: R-phase 8 (R4 triage — user-collaborative).
- 2026-12-12 — R-phase 6 (M6 + M8): build context + CI token scope. M6:
  `.dockerignore` adds `backups` (the default backup DEST), `**/.env` +
  `**/.env.*` (any-depth env files — the SvelteKit `apps/web/.env` convention
  the root-anchored lines missed; `docker/api.Dockerfile` does
  `COPY apps/web apps/web`), and the dump globs `**/*.sql.gz`/`**/*.tar.gz` —
  real DB dumps stop transiting the repo-root build context. Sentinel demo
  recorded: `backups/` + `apps/web/.env` + a root-level `*.tar.gz` sentinel —
  three `COPY` probes failed with BuildKit `CopyIgnoredFile` warnings + errors
  (exit 1, under BOTH the BuildKit and legacy builders), a control probe
  (`COPY AGENTS.md`) passed, and the real `docker build -f
  docker/api.Dockerfile` with sentinels present succeeded (0 CopyIgnoredFile
  warnings; SPA + binaries intact in the image). COPY-source enumeration
  across all three Dockerfiles: no collisions. M8: `ci.yml` top-level
  `permissions: contents: read` (no job writes back to GitHub — verified
  across workflow + Makefile + scripts) + all 24 `uses:` SHA-pinned (checkout
  v4.4.0 ×9, rust-toolchain stable-tip ×5, rust-cache v2.9.3 ×4,
  pnpm/action-setup v4.4.0 ×3, setup-node v4.4.0 ×3; dependabot maintains the
  pins). rust-toolchain note: branch-tip pin with `# stable` comment — no
  vX.Y.Z tag exists for the `stable` usage. D-007 loop: 1 implement round;
  reviewer verdict GOOD — re-resolved all five pins independently via the
  GitHub API (annotated-tag derefs all match) and re-ran every M6 demo.
  Gates: `make check` ✓ exit 0 (605 rust + 177 web, svelte-check 0
  errors). CI run 48897071417 on the phase push: **all 9 jobs green** —
  core (rust/test/web/judging/audit/compose) + slow (judging-runsc, smoke,
  e2e); the SHA-pinned workflow ran end-to-end. Env gotcha (not repo): the
  DSH sandbox denied buildx's activity-file writes under `~/.docker` —
  `DOCKER_HOST=<orbstack sock>
  DOCKER_CONFIG=<tmp>` + a buildx plugin symlink worked around it without
  escalation. Next: R-phase 7 (M9).
- 2026-12-12 — R-phase 5 (M4 + M5): e2e admin opt-in + backup artifact
  permissions. M4: `scripts/e2e.sh` now fails fast — before any docker/pnpm
  activity and before the teardown trap is armed — when either resolved admin
  credential is still the public repo default, unless `E2E_ALLOW_DEFAULT_ADMIN=1`
  (throwaway/CI stacks) or BOTH `E2E_ADMIN_EMAIL`/`E2E_ADMIN_PASSWORD` are
  overridden; defaults moved to named constants so the guard can't drift
  fail-open. CI's e2e job sets the opt-in (volumes reset every run); warning
  surfaced in DEPLOY.md §7.1 + `make help`. M5: `backup.sh` runs under
  `umask 077` + explicit `chmod 700` dest / `600` artifacts (pre-existing
  loose dirs included); DEPLOY.md §8 notes DEST must be private. D-007 loop:
  1 implement round; reviewer verdict GOOD — 8 fail-closed probes (opt-in
  `0`/`true`/empty/whitespace; single-credential overrides) all refuse, both
  passage paths proceed past the guard (killed pre-deploy-up), perms demo
  re-run independently (755→700 dir, 600 artifacts). Gates: `make check` ✓
  exit 0 (605 rust + 177 web, svelte-check 0 errors) + `bash -n` ✓ both +
  §8.4 round-trip ✓ (row counts + users checksum identical, marker survived
  — the standing acceptance bar for backup-script changes). Gotcha: five
  local files had drifted to mode 0600 (umask-077 sessions on Dec 11) —
  migration 0019 + socket-proxy.Dockerfile broke the local prod image build
  (COPY preserves modes; git mode was 100644 all along, CI unaffected) —
  chmod 644 locally + image rebuilt. Next: R-phase 6 (M6+M8).
- 2026-12-11 — R-phase 4 (M2 + M7): unforgeable timing captures +
  judge-by-submission-language. M2 is a two-half guarantee: wrapper-side
  UNCONDITIONAL `rm -f` before each capture write (`.etime` at the front of
  the timing line, outside the `_t0/_t1` guard; `.peakmem` before the probe
  loop, NOT inside the cgroup-readable branch — under runsc no cgroup file is
  readable at all) + a reader-side owner-write tampering guard
  `capture_is_trusted` (symlink OR missing owner-write → `None` → fallback),
  wrappers pin `umask 022`. The D-007 reviewer caught a dir-lock bypass
  (`rm -f` alone is defeatable — the program owns its run dir in production →
  `chmod . 0555`) and a runsc `.peakmem` hole; both fixed (findings
  R4-1..R4-4, 2 implement rounds, verdict GOOD). M7: the submission path
  stages/compiles/runs against `submission.language` (io_mode resolution
  untouched; check/generation keep `statement.language` — author-alone). Pins:
  `forged_captures.rs` (3) + `submission_language.rs` (1) + 3 unit pins;
  hard-kill TLE preserved (timing.rs 3/3). Gates: `make check` ✓ (605 rust +
  177 web) + `make test-judging` ✓ (167) — reviewer re-ran both. Follow-up
  queued: R4-NEW-1 (`capture_is_trusted` `meta.is_file()` FIFO-sliver
  one-liner). Next: R5 (M4+M5).
- 2026-12-11 — R-phase 3 (M1): curation race backstop — partial unique index
  `curation_requests_one_pending_per_statement_uniq` (migration 0019;
  defensive pre-check fails loudly on legacy duplicate pendings — no
  auto-dedup; `_uniq` suffix per sibling convention, noted in the migration
  comment), SQLSTATE 23505 → the existing 409, statement flip guarded in the
  tx (`AND curation_status <> 'pending'` + rows_affected → rollback + 409).
  Pins: concurrent double-submit → strict one-201/one-409 + no zombie +
  reject→resubmit→approve end-to-end; drift guard; schema indexdef. Gates:
  `make check` ✓ (598 rust + 177 web). D-007 reviewer (fresh context): GOOD
  — all ACs demonstrated, gate independently re-run twice; non-blocking
  notes only (index-name suffix recorded here). Next: R-phase 4 (M2+M7).
- 2026-12-11 — R-phase 2 (H1): worker container hardening + scoped socket
  proxy (D-011 Option A) — `socket-proxy` service holds the socket (pinned
  Tecnativa base; explicit ACL grant/deny; vendored template 10m→2h wait
  timeouts for the 1h subtask cap); worker non-root uid/gid 1000 +
  read_only/tmpfs/cap_drop ALL/limits; CI `compose` job: H1 boundary guard.
  Recorded demo: `make deploy-up` (5/5 healthy; proxy Healthy before worker)
  → `make smoke`: submission 3d9b692d → **scored 100%, 0 wrong** (1207 ms,
  API → Redis → worker-via-proxy → sandbox → verdict); ACL probes from
  inside the worker: /_ping + /containers 200, /networks + POST /build +
  /secrets 403; no socket file in the worker; `docker inspect` confirms the
  hardening applies (uid 1000, read_only, CapDrop ALL, 1g/512pids/2cpu).
  Post-R2 security re-review (`docs/reviews/2026-12-post-r2-security-
  review.md`): findings, none blocking — 3 LOW queued (R2-NEW-1/2/3); C1+H1
  both closed. Gates: check ✓ (595 rust + 177 web), test-judging ✓ (160).
  Gotcha: on OrbStack the daemon can't see container-written volume files at
  their `_data` path → the explicit seccomp profile takes the documented
  intentional fallback on this machine (CI's Linux jobs verify the
  explicit-profile path). Next: R3 (M1). Drive-by: `.env.example` M3 drift
  (hex) + stale safepath root comments corrected.
- 2026-12-11 — Split the orchestrator skill into role-pure skills
  (D-013 refinement): `prepass-orchestrator` = whole-plan driving only; new
  `prepass-workflow-agent` = one-phase execution only (return contract lives
  there). Each opens with an identity statement; routing descriptions are
  mutually exclusive (`d7e7102`).
- 2026-12-11 — Added `prepass-orchestrator` skill (D-013): "Go" (optional
  checkpoint-after-N, default 20) drives an approved plan end-to-end — one
  fresh workflow agent per phase (D-007 loop → record → push → core-CI green;
  smoke/runsc/e2e block at wave end), structured returns, stop on user input /
  plan-complete; Track A only (`9c87070`).
- 2026-12-11 — R-phase 1 (C1): symlink-safe worker staging writes — `safepath`
  guards, per-run dir resets, per-run `/work` isolation, 0700 run root;
  SECURITY.md §1.2 write-side inventory; +20 pins (judging 160 ✓, check 595 ✓).
  Reviewer re-ran all gates — verdict GOOD; follow-ups queued: M-NEW-1
  (watchdog per-job total cap), L-NEW-2 (chown comment), L-NEW-4 (heartbeat
  write). Next: R2 (H1).
- 2026-12-11 — Review-remediation plan drafted + approved (D-008): 12 phases
  over all 35 open findings + F1–F3, red-teamed pre-approval; D-011 (socket
  proxy) + D-012 (password-change throttling) seeded; L21–L27 folded into the
  queue, count corrected 31→38 (`bb096ae`, `ab6adbd`, approved `ab49f5c`).
  Next: R-phase 1 (C1).
- 2026-12-11 — Docs & workflow restructure: three-layer doc model, two work
  tracks, implementer/reviewer delegation loop (max 3 rounds → escalate),
  history archive (`docs/history/`), DECISIONS.md, review report →
  `docs/reviews/`, five project skills in `.agents/skills/` (`db91b3f`).
- 2026-12-10 — DEPLOY.md restructured for newcomers; review-flagged doc drift
  fixed (`cbb1933`, incl. M3); SECURITY.md residual risks 9–10 recorded
  (D-001/D-002).
- 2026-12-10 — Full codebase review landed: 31 findings incl. C1/H1
  (`67983d0`); only doc drift fixed since.
- 2026-12-10 — Phase 34: security review & final verification; v2 declared
  releasable; 0.2.0 tagged (`ff25afe`).
- 2026-12-09/10 — Phases 25–33: profiles, favourites, discussions, tags,
  leaderboards, practice sessions, contests, first-run hygiene.