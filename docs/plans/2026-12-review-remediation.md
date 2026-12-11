# Plan: Review remediation — waves R1–R5 (2026-12)

Status: draft
Source: `docs/reviews/2026-12-full-code-review.md` (38 findings; 35 open after
M3's doc fix and D-001/D-002) + fix-queue carry-overs F1–F3. The R1–R5
batching was approved in principle 2026-12-11 (PROGRESS fix queue).
Goal: close every open review finding and carry-over so the project is safe to
deploy publicly. The two findings that block public deployment (C1, H1) come
first; the rest follow in severity order.
Scope: **in** — the 35 open queue items (C1, H1, M1–M2, M4–M9, L1–L18,
L21–L27) and F1–F3. **out** — new features; product changes beyond F1's
throttling policy; re-litigating D-001/D-002; M3 (already fixed, `cbb1933`).
Decisions needed: **D-011** (H1 — Docker-socket strategy) and **D-012** (F1 —
current-password throttling policy). Drafts in the appendix; the user picks at
approval; entries seed into `docs/DECISIONS.md` with the approval.
Review cadence: per-phase reviewer in the standing D-007 loop; plus a full
security re-review (`prepass-security` ritual) after phase 2 and at wave end.

Conventions for every phase:

- **Commit form**: `R-phase N: <title> — <finding ids>` (N = this plan's phase
  number; the `R-` prefix keeps this wave's commits distinguishable from the
  archived v1/v2 `phase N:` commits in git log — sanctioned in AGENTS.md §3).
  Example: `R-phase 1: symlink-safe staging writes — C1`.
- **Same commit**: tick the phase checkbox here, tick the queue rows in
  PROGRESS, update PROGRESS (Current state / Recent sessions). A small `docs:`
  commit recording the hash follows, per repo convention.
- **Recorded manual verifications** (script demos, live-stack checks) are
  pasted into the phase's PROGRESS entry — AGENTS.md §3 step 4 ("demonstrated").
- Phases run strictly in order; one phase = one session = one commit unless
  the phase text pre-authorizes a split.

## Phase 1 — C1: symlink-safe worker staging writes (R1)

- [ ] Goal: no worker write into a run/staging dir can follow a planted
  symlink (report §C1: arbitrary-path, arbitrary-content write as root — the
  full compromise chain runs through it).
- [ ] Deliverables:
  - A symlink-safe write path used by **every** worker write into run/staging
    dirs: verify the target and each parent component are not symlinks
    (`symlink_metadata` walk) and open with `O_NOFOLLOW` (or `openat2` +
    `RESOLVE_NO_SYMLINKS` where available); on violation fail the run as
    `JudgeError::Staging`. Sites: subtask input staging (stdin **and** files
    mode), evaluator staging (`evaluator.py`, expected outputs, copied
    captures), seccomp profile re-write, capture copy — mirrors the Phase 34
    read guards.
  - Each subtask/eval dir is reset before staging (`remove_dir_all` + fresh
    `create_dir_all`).
  - Structural isolation: each container run gets its OWN staging subdir
    mounted at `/work`, so one run can never touch a future run's staging.
  - Run-root mode: the `0777` + no-sticky-bit pattern is removed. **Pinned
    constraint** (from the review's fix list — not a user decision): the run
    root is worker-owned and not world-writable; sandbox uid 1000 remains
    writable **only inside its own per-run staging subdir** (which is
    uid-1000-owned/writable). Exact mode is an implementation detail under
    these constraints; justify it in a code comment.
- [ ] Acceptance criteria:
  - Pin tests (judging suite) plant symlinks at **each** staging write site
    and assert: no write follows the link, the run fails with a staging
    error, the link target is untouched.
  - Cross-position test: a symlink planted during subtask *i* for position
    *i+1* does not corrupt subtask *i+1*'s staging; it still runs correctly.
  - Author-alone path: at least one pipeline that reuses `execute_subtask`
    without a submission (curation auto-check, validation, or generation) is
    pinned to confirm the write guards hold — the review notes an author alone
    can trigger C1 via a malicious reference solution or generator.
  - `make test-judging` green (140 existing + new pins); `make check` green.
  - `docs/SECURITY.md` §1.2 inventory extended with the write-side guards
    (the review noted the inventory claimed completeness while covering only
    read-back paths).
- [ ] Sizing: pre-authorized split if it exceeds one session — `wip:` commits
  for 1a (write guards + dir resets), then 1b (per-run isolation + run-root
  mode); one commit if it fits.
- [ ] Gates: `make check`, `make test-judging`.

## Phase 2 — H1: worker container hardening + socket scoping (R1, D-011)

- [ ] Goal: the worker container stops being host-root-equivalent (report §H1
  — the docker-socket amplifier that turns C1 into host compromise).
- [ ] Deliverables: **the worker service receives the full M9 hardening set
  regardless of the D-011 choice** (`cap_drop: [ALL]`,
  `no-new-privileges:true`, memory/pids limits, `logging: max-size` rotation,
  `read_only` where feasible) — the most security-sensitive container must
  never be weaker than the rest. On top of that, per the D-011 choice:
  - **Option A (socket proxy):** `tecnativa/docker-socket-proxy` service in
    `deploy/docker-compose.yml` scoped to exactly the endpoints the worker
    needs (container create/start/kill/rm/inspect/wait, image pull/inspect,
    volume inspect); worker reaches the Docker API through it; **no
    `/var/run/docker.sock` mount on the worker**; worker runs non-root.
  - **Option C (harden-only):** keep the raw socket; worker non-root mapped to
    the socket gid where feasible; the irreducible socket exposure stays
    documented as accepted residual risk.
  - Either way: `docs/SECURITY.md` §7.1 and `docs/DEPLOY.md` updated to the
    final topology.
- [ ] Acceptance criteria:
  - D-011 seeded into DECISIONS.md with the chosen option stated as the
    Decision.
  - `docker compose -f deploy/docker-compose.yml config` renders with the
    chosen topology + the worker's hardening present (one-off recorded demo;
    the standing render gate is CI's existing `compose` job — no new make
    target).
  - Engine-level: `make test-judging` green.
  - Topology-level end-to-end: bring the production stack up (`make deploy-up`
    — `deploy/.env` exists on the dev machine), drive **one real submission to
    a terminal verdict** through the API (recorded commands + output in the
    phase's PROGRESS entry).
  - Security re-review (`prepass-security` ritual) of phases 1–2: findings →
    fix queue, none blocking.
- [ ] Gates: `make check`, `make test-judging`.

## Phase 3 — M1: curation race backstop (R2)

- [ ] Goal: concurrent curation submissions can no longer permanently lock a
  statement out of curation (report §M1).
- [ ] Deliverables: migration creating partial unique index
  `curation_requests_one_pending_per_statement ON curation_requests
  (statement_id) WHERE decision='pending'`; SQLSTATE 23505 → the existing
  409; the statement `curation_status` flip guarded inside the tx
  (`AND curation_status <> 'pending'` + `rows_affected()` check).
- [ ] Acceptance criteria:
  - Concurrency test: two simultaneous curation submissions for one statement
    → exactly one succeeds, the other 409s; no zombie pending request; after
    a decision, approve/reject still works and resubmission is possible (no
    permanent lockout).
  - The new migration applies cleanly on a fresh database.
  - `make check` green.
- [ ] Gates: `make check`.

## Phase 4 — M2 + M7: unforgeable timing captures; judge by submission language (R2)

- [ ] Goal: submitted programs cannot forge `.etime`/`.peakmem` (report §M2,
  timing-score fraud / TLE bypass), and queued submissions are judged with the
  language **recorded on the submission**, not the statement's current editable
  value (report §M7, silent result corruption).
- [ ] Deliverables:
  - M2: the wrapper's capture writes guarantee a forged value is **never
    read**: `rm -f` the capture immediately before the write, or use a
    per-run nonce capture name. Note: `set -o noclobber` alone is NOT
    sufficient — a pre-created read-only `.etime` survives the failed
    redirect and stays readable. A missing/failed capture yields `None` →
    wall-time fallback, which never favors the program.
  - M7: the runner stages/compiles/runs against `submission.language` instead
    of `statement.language`. **io_mode stays resolved per-subtask/statement as
    today** (`st.io_mode.unwrap_or(statement.io_mode)`) — the worker's
    `SubmissionRecord` carries no io_mode and the review's M7 fix is
    language-only; do not invent an io_mode field on submissions.
- [ ] Acceptance criteria:
  - M2 pin test (judging suite): a program that pre-creates a read-only
    `.etime` (value `0`, mode 444) is still scored with the wall-time
    fallback (the forged value is never read); a hard-kill program still
    classifies as TLE (existing behavior preserved).
  - M7 test: a statement whose language is edited while a submission is
    queued → the judge uses the submission's recorded language (staged
    filename + compile toolchain match the source).
  - `make test-judging` green; `make check` green.
- [ ] Gates: `make check`, `make test-judging`.

## Phase 5 — M4 + M5: e2e admin opt-in; backup artifact permissions (R3)

- [ ] Goal: `make e2e` no longer plants a publicly-known admin into the
  production stack by default (report §M4); `backup.sh` no longer writes DB
  dumps world-readable (report §M5).
- [ ] Deliverables:
  - M4: a guard at the **top** of `scripts/e2e.sh` (before deploy-up/deploy-
    seed): refuse to run with the default admin credentials unless
    `E2E_ALLOW_DEFAULT_ADMIN=1` is set — fail fast with a clear message.
    **Update CI**: the `e2e` job in `.github/workflows/ci.yml` sets
    `E2E_ALLOW_DEFAULT_ADMIN: 1` (the CI stack is throwaway; verified: the job
    runs `make e2e` on pushes to main and sets no admin env — without this the
    guard would turn CI red on the first push). Warning surfaced in
    `docs/DEPLOY.md` §7.1 and the `make e2e` help text. Post-run cleanup of
    the e2e admin is optional within the phase (if done, extend the ACs).
  - M5: `scripts/backup.sh` runs under `umask 077` (or explicit `chmod`):
    dest dir `700`, every artifact `600`; DEPLOY.md notes DEST must be
    private.
- [ ] Acceptance criteria:
  - M4: running `./scripts/e2e.sh` without the opt-in exits non-zero with a
    clear message **before** stack bring-up/seed (recorded output); with the
    opt-in it proceeds past the guard. CI's `e2e` job stays green with the env
    addition.
  - M5: `make backup DEST=<tmpdir>` → `stat` shows dir `700`, artifacts `600`
    (recorded output).
  - `bash -n` clean on both scripts; `make check` green.
- [ ] Gates: `make check` + the recorded script demonstrations above.

## Phase 6 — M6 + M8: build context + CI token scope (R3)

- [ ] Goal: real DB dumps stop transiting the Docker build context (M6); CI
  runs with a least-privilege token and immutable action pins (M8).
- [ ] Deliverables:
  - M6: `.dockerignore` adds `backups`, `**/.env`, `**/.env.*` (and the dump
    globs `**/*.sql.gz`, `**/*.tar.gz`); the SvelteKit-conventional
    `apps/web/.env` case is covered.
  - M8: `.github/workflows/ci.yml` gains top-level `permissions:
    contents: read`; every `uses:` pinned to a full commit SHA with a
    `# vX.Y.Z` comment.
- [ ] Acceptance criteria:
  - M6 sentinel demonstration: a file inside `backups/` does not enter the
    build context (recorded `docker build`), and `docker/api.Dockerfile` still
    builds — output recorded in the phase's PROGRESS entry.
  - M8 grep-checkable: top-level `permissions:` present; zero mutable-tag
    `uses:` lines in the workflow.
  - CI green on the push of the phase commit (run recorded in PROGRESS).
- [ ] Gates: `make check`.

## Phase 7 — M9: production compose hardening (R3)

- [ ] Goal: the remaining production compose services get resource limits and
  container hardening (report §M9 — a buggy/compromised api or worker can
  otherwise exhaust the sandbox host).
- [ ] Deliverables: postgres, redis, api, migrate, seed (the **worker** is
  already hardened in phase 2 and is deliberately excluded here) get memory +
  pids/cpus limits, `cap_drop: [ALL]`, `no-new-privileges`, log rotation
  (`max-size`), and `read_only` where feasible.
- [ ] Acceptance criteria:
  - `docker compose -f deploy/docker-compose.yml config` renders with the
    hardening keys present on every service (recorded; standing gate: CI's
    `compose` job).
  - The production stack still comes up: `make deploy-up` + healthy services
    (recorded).
  - `make check` green.
- [ ] Gates: `make check`.

## Phase 8 — R4 triage: dispositions for L1–L18, L21–L27 (R4)

- [ ] **User-collaborative phase** — requires the user in the loop; not
  autonomously executable.
- [ ] Goal: every remaining low-severity finding gets an explicit disposition
  instead of drifting (queue rows currently "triage pending").
- [ ] Deliverables: with the user, triage all 25 open L findings →
  **fix-now** (scoped into phase 9), **won't-fix** (→ DECISIONS.md entry +
  queue status), or **defer** (→ queue with reason + revisit trigger). The
  review's priority list (L1 login timing, L3 pagination cap, L4 error
  strings, L15 Java class extraction, L8 container names) is explicitly
  confirmed in or out of phase 9. L9's "documented best-effort" posture and
  L23's optional `style` strip are candidates for won't-fix/defer.
- [ ] Acceptance criteria:
  - Every L row in the PROGRESS queue has a disposition; none left "triage
    pending".
  - Won't-fix items have DECISIONS.md entries (D-010: never silence).
  - Phase 9's scope list is written into this plan file.
- [ ] Gates: none (docs only).

## Phase 9 — R4 fixes: the triaged low-severity batch (R4)

- [ ] Goal: land the fix-now set from phase 8, sized to one session.
- [ ] Deliverables: the triaged fixes (scope = phase 8's list, written into
  this file). If the set does not fit one session, split 9a/9b (two commits,
  same gates). Anything that still does not fit stays in the queue with a
  note — never silently dropped.
- [ ] Acceptance criteria:
  - Every fix has a test or a recorded verification; queue rows ticked with
    the commit.
- [ ] Gates: `make check` (+ `make web-check` if frontend items are in scope;
  + `make test-judging` if worker items are in scope). Note: `make check`
  already includes `web-test`.

## Phase 10 — F1: current-password throttling on sensitive profile changes (R5, D-012)

- [ ] Goal: a stolen access token can no longer brute-force the current
  password through `PATCH /api/me` (queue item F1; needs D-012).
- [ ] Deliverables: implementation per D-012 (drafted in the appendix):
  failure-only counting, per-user key on the existing limiter
  infrastructure, seeded `rate_limit_configs` budget, no hard lockout, 429
  response the frontend does NOT treat as session expiry (Phase 22's
  400-vs-401 lesson extends to 429). **Limiter extension is in scope**: the
  existing per-user limiter uses a fixed 1-hour window and records every
  attempt; D-012 needs a per-check window (the `check_with_window` shape) and
  a clear-on-success path — a small extension to `throttle.rs`/`rate_limit.rs`
  is part of this phase, not an improvisation.
- [ ] Acceptance criteria:
  - Tests: repeated wrong `current_password` → throttled per policy; after the
    window, a correct password succeeds; the success path resets the counter.
  - If the frontend changes: 429 ≠ session-drop is covered by `web-test`
    (included in `make check`).
  - `make check` green.
- [ ] Gates: `make check`.

## Phase 11 — F2: sqlx 0.9.x upgrade (R5)

- [ ] Goal: clear the two documented audit ignores (RUSTSEC-2026-0459,
  RUSTSEC-2023-0071 — sqlx optional backends, code not in any build artifact).
- [ ] Deliverables: upgrade sqlx to 0.9.x; fix compile breaks across
  `apps/api`/`apps/worker`; remove the two ignores from the audit config.
- [ ] Acceptance criteria:
  - `make audit` passes with zero sqlx ignores (the tracked `chrono`
    unmaintained warning remains, as today).
  - `make test` green (575+ tests); `make check` green.
- [ ] Sizing: if the upgrade sprawls beyond one session, split with `wip:`
  commits inside the phase — still one unit.
- [ ] Gates: `make check`, `make audit`.

## Phase 12 — F3: seed atomicity + e2e package version (R5)

- [ ] Goal: the two phase-33 polish leftovers (queue F3).
- [ ] Deliverables: the seed binary's exists-check → insert becomes atomic
  (upsert / `ON CONFLICT`); `apps/e2e/package.json` version set to the current
  release version (`0.2.0` at plan time; cosmetic — the package is `private`).
- [ ] Acceptance criteria:
  - Two concurrent `db-seed` runs produce exactly one admin row and no
    unique-violation failure (test or recorded demonstration).
  - `make check` green.
- [ ] Gates: `make check`.

## Wave end

- [ ] All phases ticked → this plan `Status: done`.
- [ ] Final security re-review (`prepass-security` ritual) confirms every
  queue item closed or decided; PROGRESS "Current state" updated.
- [ ] Archive this file to `docs/history/plans/`.
- [ ] `CHANGELOG.md` + release decision (0.2.x patch vs 0.3.0 — ask the user;
  C1/H1 closure makes the project deployable, which is user-visible) per
  release policy.

## Risks & notes

- **Phase 1 is the highest-risk change** in the wave: per-run staging
  isolation alters the `/work` mount layout. Run `make test-judging` early
  and often — the 140 existing judging/containment tests are the regression
  net. The 1a/1b split is pre-authorized if it exceeds one session.
- **Phase 2 option A** adds a component to the production stack (a new
  failure mode); option C leaves a documented residual risk. The D-011 choice
  decides; both are acceptable, silence is not.
- **Phase 4 changes scoring behavior** on the fallback path (forged captures
  → wall-time). Watch the score-distribution tests; the fallback must never
  favor the program.
- **Phase 11 may sprawl** (sqlx major touches many call sites). `wip:`-split
  allowance is pre-authorized in the phase.
- **Phase 9's scope is unknown until phase 8.** The 9a/9b split rule is in the
  phase; items never get dropped silently.
- Decisions D-011/D-012 are drafted in the appendix below — implementation
  reads decisions, never invents them (AGENTS.md §6).

---

## Appendix — decisions to seed on approval

### D-011 (draft) — Worker Docker-socket strategy (closes H1)

**Options pending user pick; the seeded DECISIONS.md entry states the chosen
option as the Decision (ADR-lite: Context → Decision → Consequences).**

**Context**: the worker container mounts `/var/run/docker.sock` → full Docker
API (review H1: host-root-equivalent, the amplifier that turns C1 into host
compromise). The worker needs only a slice: container create/start/kill/rm/
inspect/wait, image pull/inspect, volume inspect (seccomp host-path
resolution, `apps/worker/src/staging.rs`). SECURITY.md §7.1 documents the
socket as irreducible in the current topology.

**Options**:
- **A — socket proxy** (recommended): `tecnativa/docker-socket-proxy` scoped
  to the needed endpoints; worker talks to the proxy; no socket mount; worker
  non-root. Narrowest API surface; one more production component.
- **C — harden-only**: keep the raw socket; worker gets `cap_drop: [ALL]`,
  `no-new-privileges`, resource limits, non-root + socket gid where feasible;
  residual risk documented. The review's stated minimum. Meets the C1+H1
  "block public deployment" bar only together with phase 1.
- (B — dedicated docker host/VM for judges: strongest, but an operational
  topology change beyond this wave; noted as a future option, not decided.)

**Consequences**: A removes the full-API exposure even if another worker RCE
appears; C keeps the stack simpler but leaves "any worker compromise → full
Docker API → host root" as accepted risk. Phase 2 implements the choice;
SECURITY.md §7.1 records whichever lands. The worker's M9 hardening set
applies in both cases.

### D-012 (draft) — Current-password throttling on `PATCH /api/me` (closes F1)

**Context**: changing the password (and other sensitive profile changes)
proves possession of the current password with no throttle → a stolen access
token enables online brute-force. Queue F1 names the decision points:
failure-only counting, rate-limit key, lockout-DoS. Existing infrastructure:
in-memory sliding-window throttles (`apps/api/src/auth/throttle.rs`) and the
per-user write limiter keyed `(user_id, action)` with admin-editable budgets
in `rate_limit_configs` (`apps/api/src/rate_limit.rs`) — currently a fixed
1-hour window that records every attempt, so the extension below is required.

**Decision (proposed)**:
- **Failure-only counting**: only wrong-`current_password` verifications
  consume budget; a success resets the user's failure counter (matches the
  threat model — spraying wrong passwords, not right ones).
- **Per-user key** via the existing `(user_id, action)` limiter shape, new
  action key (e.g. `password_change_proof`) with a seeded
  `rate_limit_configs` budget (proposed: 5 failures / 15 min, admin-tunable).
  No IP-based key: the codebase deliberately does not trust
  `X-Forwarded-For` (throttle.rs header), and an IP key would let an attacker
  burn a victim's budget from the victim's network.
- **No hard lockout**: when the budget is exhausted, return 429 with
  `Retry-After` until the window slides — an attacker burning a stolen-token
  victim's budget degrades to a temporary denial for that victim, which
  bounded windows contain; a permanent lockout would be a worse DoS.
- **Response code**: 429 (established by the submission rate limiter), and
  the frontend must not treat it as session expiry (Phase 22's 400-vs-401
  lesson, extended).
- **Limiter extension** (in scope for phase 10, pinned here): a per-check
  window on the existing primitive (the `check_with_window` shape) and a
  clear-on-success path for the failure counter.

**Consequences**: brute-force through a stolen token costs argon2id-verified
attempts at ≤5/15min/user; legitimate users are affected only after 5 wrong
passwords (typo-tolerant); operators can tune the budget without a deploy.