# Plan: Review remediation — waves R1–R5 (2026-12)

Status: in-progress (approved 2026-12-11, by the user; R-phases 1–6 done 2026-12-12)
Source: `docs/reviews/2026-12-full-code-review.md` (38 findings; 35 open after
M3's doc fix and D-001/D-002) + fix-queue carry-overs F1–F3. The R1–R5
batching was approved in principle 2026-12-11 (PROGRESS fix queue).
Goal: close every open review finding and carry-over so the project is safe to
deploy publicly. The two findings that block public deployment (C1, H1) come
first; the rest follow in severity order.
Scope: **in** — the 35 open queue items (C1, H1, M1–M2, M4–M9, L1–L18,
L21–L27) and F1–F3. **out** — new features; product changes beyond F1's
throttling policy; re-litigating D-001/D-002; M3 (already fixed, `cbb1933`).
Decisions: **D-011** (H1 — Docker-socket strategy) and **D-012** (F1 —
current-password throttling policy) were drafted in the appendix, picked by
the user at approval, and seeded into `docs/DECISIONS.md`: D-011 = Option A
(scoped socket proxy); D-012 = confirmed as proposed.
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

- [x] Goal: no worker write into a run/staging dir can follow a planted
  symlink (report §C1: arbitrary-path, arbitrary-content write as root — the
  full compromise chain runs through it).
- [x] Deliverables:
  - [x] A symlink-safe write path used by **every** worker write into
    run/staging dirs: verify the target and each parent component are not
    symlinks (`symlink_metadata` walk) and open with `O_NOFOLLOW` (or
    `openat2` + `RESOLVE_NO_SYMLINKS` where available); on violation fail the
    run as `JudgeError::Staging`. Sites: subtask input staging (stdin **and**
    files mode), evaluator staging (`evaluator.py`, expected outputs, copied
    captures), seccomp profile re-write, capture copy — mirrors the Phase 34
    read guards. (Landed as `apps/worker/src/safepath.rs`; the TOCTOU
    reasoning is documented in the module docs + SECURITY.md §1.2.)
  - [x] Each subtask/eval dir is reset before staging (`remove_dir_all` +
    fresh `create_dir_all`). (Symlink-safe reset — `safepath::safe_reset_dir`
    — never deletes through a planted link; verified empirically.)
  - [x] Structural isolation: each container run gets its OWN staging subdir
    mounted at `/work`, so one run can never touch a future run's staging.
    (Layout: `compile/`, `run-<pos>/`, `eval-<pos>/`, `gen-<seed>/` under the
    run root; compiled artifacts + sources cross between staging areas only
    through guarded worker reads+writes — the `PreparedSolution` payload.)
  - [x] Run-root mode: the `0777` + no-sticky-bit pattern is removed. **Pinned
    constraint** (from the review's fix list — not a user decision): the run
    root is worker-owned and not world-writable; sandbox uid 1000 remains
    writable **only inside its own per-run staging subdir** (which is
    uid-1000-owned/writable). Exact mode is an implementation detail under
    these constraints; justify it in a code comment. (Run root 0700
    worker-private, never mounted; per-run dirs chown(1000:1000)+0700 when the
    worker can chown, documented 0777 fallback on host-run dev — justified in
    `safepath.rs` module docs + SECURITY.md §1.2.)
- [x] Acceptance criteria:
  - [x] Pin tests (judging suite) plant symlinks at **each** staging write site
    and assert: no write follows the link, the run fails with a staging
    error, the link target is untouched. (17 unit pins — `safepath::tests`,
    `runner::tests`, `seccomp::tests`.)
  - [x] Cross-position test: a symlink planted during subtask *i* for position
    *i+1* does not corrupt subtask *i+1*'s staging; it still runs correctly.
    (`tests/symlink_staging.rs::cross_position_symlink_attack_cannot_corrupt_later_subtasks`
    — real sandbox, end-to-end.)
  - [x] Author-alone path: at least one pipeline that reuses `execute_subtask`
    without a submission (curation auto-check, validation, or generation) is
    pinned to confirm the write guards hold — the review notes an author alone
    can trigger C1 via a malicious reference solution or generator. (Both
    vectors pinned: `author_alone_malicious_reference_solution_cannot_corrupt_staging`
    — validation pipeline; `author_alone_malicious_generator_cannot_corrupt_staging`
    — generation pipeline.)
  - [x] `make test-judging` green (140 existing + new pins); `make check`
    green. (test-judging: 160 passed / 0 failed; check: 595 rust + 177 web
    passed / 0 failed — 2026-12-11.)
  - [x] `docs/SECURITY.md` §1.2 inventory extended with the write-side guards
    (the review noted the inventory claimed completeness while covering only
    read-back paths). (§1.2 restructured: read-side inventory kept + corrected
    completeness claim + write-side inventory table + TOCTOU reasoning; §1
    assets table, §2 filesystem row, §4.1, §6 watchdog updated to match.)
- [x] Sizing: pre-authorized split if it exceeds one session — `wip:` commits
  for 1a (write guards + dir resets), then 1b (per-run isolation + run-root
  mode); one commit if it fits. (Fit one session — no split needed.)
- [x] Gates: `make check`, `make test-judging`.

## Phase 2 — H1: worker container hardening + socket scoping (R1, D-011)

- [x] Goal: the worker container stops being host-root-equivalent (report §H1
  — the docker-socket amplifier that turns C1 into host compromise).
- [x] Deliverables: **the worker service receives the full M9 hardening set
  regardless of the D-011 choice** (`cap_drop: [ALL]`,
  `no-new-privileges:true`, memory/pids limits, `logging: max-size` rotation,
  `read_only` where feasible) — the most security-sensitive container must
  never be weaker than the rest. On top of that, per the D-011 choice:
  - **Option A (socket proxy):** `tecnativa/docker-socket-proxy` service in
    `deploy/docker-compose.yml` scoped to exactly the endpoints the worker
    needs (container create/start/kill/rm/inspect/wait, image pull/inspect,
    volume inspect); worker reaches the Docker API through it; **no
    `/var/run/docker.sock` mount on the worker**; worker runs non-root.
    (Landed as the `socket-proxy` service: digest-pinned Tecnativa base; ACL
    env explicit grants AND denies — POST/CONTAINERS/IMAGES/VOLUMES/INFO/
    PING/VERSION = 1, everything else = 0 incl. EVENTS (the image defaults it
    to 1); haproxy template vendored with the 10m→2h client/server timeouts —
    the worker's `docker wait` long-poll spans subtask limits up to 1h
    (`MAX_TIME_MS`) and at 10m the proxy would sever it, making the worker
    misclassify a running container. Worker: `DOCKER_HOST=tcp://socket-proxy:
    2375`, uid **and gid** 1000 (chown-to-own-uid/gid succeeds unprivileged —
    keeps R-phase 1's TIGHT staging modes the production path; a gid-999
    worker would EPERM on the group change and silently drop every per-run dir
    to 0777), `read_only` + tmpfs `/tmp`, 2 CPU/1g/512 pids, log rotation.
    Granularity note, honestly: the proxy ACLs are section-prefix-wide —
    CONTAINERS=1 grants the full container lifecycle (incl. attach/logs/cp/
    exec-create); that ceiling + the compensating controls are SECURITY.md
    §7.1's revised residual. The dangerous non-container surfaces (build/
    commit/swarm/secrets/networks/plugins/system/auth/…) stay denied; EXEC=0
    keeps exec-create inert (never startable).)
  - **Option C (harden-only):** keep the raw socket; worker non-root mapped to
    the socket gid where feasible; the irreducible socket exposure stays
    documented as accepted residual risk. (Not chosen — D-011 = Option A.)
  - Either way: `docs/SECURITY.md` §7.1 and `docs/DEPLOY.md` updated to the
    final topology. (SECURITY.md: trust boundary + §1.2 mode line + §7 risk 1
    + operator checklist; DEPLOY.md: §1/§2/§3/§4/§5/§12 + the ≤0.2.x upgrade
    note (root-owned staging volume); CHANGELOG Unreleased/Security.)
- [x] Acceptance criteria:
  - D-011 seeded into DECISIONS.md with the chosen option stated as the
    Decision. (Seeded at approval — verified.)
  - `docker compose -f deploy/docker-compose.yml config` renders with the
    chosen topology + the worker's hardening present (one-off recorded demo;
    the standing render gate is CI's existing `compose` job — no new make
    target). (Renders clean with the real .env AND the CI placeholder env;
    recorded demo 2026-12-11: stack up 5/5 healthy, socket-proxy Healthy
    BEFORE the worker starts (depends_on gating works); `docker inspect`
    proves the hardening applies for real — uid 1000, read_only, CapDrop ALL,
    no-new-privileges, 1g/512pids/2cpu, tmpfs /tmp, NO socket mount on the
    worker; proxy: socket only, internal-network-only, no published ports. The
    standing `compose` job additionally gained the H1 boundary guard:
    docker.sock on socket-proxy only + the exact ACL grant/deny set pinned.)
  - Engine-level: `make test-judging` green. (160 passed / 0 failed —
    2026-12-11.)
  - Topology-level end-to-end: bring the production stack up (`make deploy-up`
    — `deploy/.env` exists on the dev machine), drive **one real submission to
    a terminal verdict** through the API (recorded commands + output in the
    phase's PROGRESS entry). (`make deploy-up` + `make smoke`, 2026-12-11:
    submission 3d9b692d → **scored, 100%, 0 wrong** — API → Redis → worker
    (via proxy) → sandbox → verdict, 1207 ms; ACL probes from inside the
    worker: /_ping + /containers 200, /networks + POST /build + /secrets 403,
    no socket file in the worker. Recorded in PROGRESS → Recent sessions.
    OrbStack gotcha: the daemon can't see container-written volume files at
    their `_data` path, so the explicit seccomp profile takes the documented
    intentional fallback on this machine (the judging suite has always run
    so here; CI's Linux jobs verify the explicit-profile path).)
  - Security re-review (`prepass-security` ritual) of phases 1–2: findings →
    fix queue, none blocking. (`docs/reviews/2026-12-post-r2-security-
    review.md` — verdict FINDINGS, none blocking: 3 LOW (R2-NEW-1/2/3) → fix
    queue; C1+H1 closure positively verified, incl. ACL traversal/encoding/
    smuggling/EXEC probes against the real stack components.)
- [x] Gates: `make check`, `make test-judging`. (`make check`: 595 rust + 177
  web, 0 warnings; `make test-judging`: 160 — 2026-12-11.)

## Phase 3 — M1: curation race backstop (R2)

- [x] Goal: concurrent curation submissions can no longer permanently lock a
  statement out of curation (report §M1). (Landed: index backstop + 23505 →
  the existing 409 + guarded flip; the double-click race now 409s the loser
  instead of committing a second pending request.)
- [x] Deliverables: migration creating partial unique index
  `curation_requests_one_pending_per_statement ON curation_requests
  (statement_id) WHERE decision='pending'`; SQLSTATE 23505 → the existing
  409; the statement `curation_status` flip guarded inside the tx
  (`AND curation_status <> 'pending'` + `rows_affected()` check). (Migration
  `0019_curation_pending_uniq.sql`: the partial unique index — named
  `curation_requests_one_pending_per_statement_uniq`, the `_uniq` suffix per
  the sibling-index convention (0009/0010/0012), rationale in the migration
  comment — plus a defensive pre-check that fails loudly with an actionable
  message on legacy duplicate pendings (no auto-dedup: deciding which row
  wins is an editorial call, not a migration's). Handler
  `submit_curation_request`: 23505 → the SAME 409 message the pre-check
  returns (validation.rs pattern); flip guarded in the tx → 0 rows = rollback
  + 409 "this statement is already awaiting curation" (drift fails safe).
  Enqueue/rollback path + rate limiter untouched.)
- [x] Acceptance criteria:
  - Concurrency test: two simultaneous curation submissions for one statement
    → exactly one succeeds, the other 409s; no zombie pending request; after
    a decision, approve/reject still works and resubmission is possible (no
    permanent lockout). (`submit_concurrent_race_yields_exactly_one_pending_request`
    — strict one-201/one-409 (loser message pinned), exactly one pending row,
    then reject → resubmit 201 → approve 200 end-to-end; drift pin
    `submit_409_when_statement_pending_without_request`; schema pin
    `migration_0019_pending_curation_requests_are_unique_per_statement` incl.
    indexdef.)
  - The new migration applies cleanly on a fresh database. (Every TestDb in
    the 598-test suite migrates a fresh DB with 0019 included; independent
    probe DB verified the clean apply + the defensive path firing on seeded
    duplicates.)
  - `make check` green. (598 rust + 177 web, 0 warnings — 2026-12-11; the
    D-007 reviewer re-ran it independently, twice.)
- [x] Gates: `make check`. (check ✓ — fmt + clippy clean, 598 rust / 177 web
  tests, svelte-check 0 errors. D-007 reviewer (fresh context): verdict GOOD,
  all ACs demonstrated, no blocking findings.)

## Phase 4 — M2 + M7: unforgeable timing captures; judge by submission language (R2)

- [x] Goal: submitted programs cannot forge `.etime`/`.peakmem` (report §M2,
  timing-score fraud / TLE bypass), and queued submissions are judged with the
  language **recorded on the submission**, not the statement's current editable
  value (report §M7, silent result corruption). (Landed as a two-half M2 fix —
  wrapper-side unconditional `rm -f` + a reader-side owner-write tampering
  guard — after the D-007 reviewer showed `rm -f` alone is defeatable; M7 via
  `submission.language` in the submission path.)
- [x] Deliverables:
  - M2: the wrapper's capture writes guarantee a forged value is **never
    read**: `rm -f` the capture immediately before the write, or use a
    per-run nonce capture name. Note: `set -o noclobber` alone is NOT
    sufficient — a pre-created read-only `.etime` survives the failed
    redirect and stays readable. A missing/failed capture yields `None` →
    wall-time fallback, which never favors the program. (Landed the `rm -f`
    option, made UNCONDITIONAL by the reviewer: `rm -f ./.etime` leads the
    timing line (outside the `_t0/_t1` guard) and `rm -f ./.peakmem` precedes
    the probe loop (NOT inside the cgroup-readable branch — under runsc no
    cgroup file is readable, SECURITY.md §5). The reviewer also caught that
    `rm -f` alone is defeatable — the program owns its run dir in production
    and can `chmod . 0555`, failing both rm and the write so a planted 444
    capture survives — closed by a reader-side guard `capture_is_trusted`
    (docker.rs), Phase 34 symlink-guard style: symlink OR missing owner-write
    (`mode & 0o200 == 0`) → `None` → fallback. Wrappers pin `umask 022` so
    fresh captures are always owner-writable (the guard never rejects a real
    measurement).)
  - M7: the runner stages/compiles/runs against `submission.language` instead
    of `statement.language`. **io_mode stays resolved per-subtask/statement as
    today** (`st.io_mode.unwrap_or(statement.io_mode)`) — the worker's
    `SubmissionRecord` carries no io_mode and the review's M7 fix is
    language-only; do not invent an io_mode field on submissions. (Landed: the
    submission path's two sites — `prepare_and_compile` + `run_subtask` — take
    `submission.language`; io_mode resolution byte-identical; `check.rs` /
    `generation.rs` keep `statement.language` — author-alone pipelines where
    it is correct; no io_mode field added.)
- [x] Acceptance criteria:
  - M2 pin test (judging suite): a program that pre-creates a read-only
    `.etime` (value `0`, mode 444) is still scored with the wall-time
    fallback (the forged value is never read); a hard-kill program still
    classifies as TLE (existing behavior preserved). (`tests/forged_captures.rs`:
    `forged_readonly_etime_cannot_bypass_tle` — sleeps past the limit AND
    forges 444 `.etime`=0 → still `time_limit_exceeded`/score 0, where pre-fix
    the forged 0 scored ~100; `forged_readonly_etime_is_never_read_for_a_fast_program`
    — recorded `time_ms` is the real run, never 0;
    `forged_readonly_peakmem_is_never_read` — a KB-scale plant is never read.
    Unit pins: `timing_snippet_replaces_precreated_readonly_etime` (incl. the
    guard-skip case), `peak_and_etime_readers_reject_non_owner_writable_captures`,
    `run_wrapper_removes_precreated_captures_before_writing`. Hard-kill TLE
    preserved — timing.rs 3/3.)
  - M7 test: a statement whose language is edited while a submission is
    queued → the judge uses the submission's recorded language (staged
    filename + compile toolchain match the source).
    (`tests/submission_language.rs::statement_language_edited_while_queued_is_not_used_for_judging`
    — a python submission whose statement is edited to cpp while queued is
    scored `correct` under python; pre-fix it would stage as `solution.cpp`
    and fail g++.)
  - `make test-judging` green; `make check` green. (check ✓ 605 rust + 177 web,
    0 warnings; test-judging ✓ 167 — 2026-12-11; both re-run independently by
    the D-007 reviewer.)
- [x] Gates: `make check`, `make test-judging`. (Both ✓ above. The reviewer
  also reasoned the peakmem pin passes under runsc — CI's `judging-runsc` job
  is the final arbiter on push. Non-blocking follow-up queued: a `meta.is_file()`
  tightening in `capture_is_trusted` closes a pre-existing FIFO-hang sliver.)

## Phase 5 — M4 + M5: e2e admin opt-in; backup artifact permissions (R3)

- [x] Goal: `make e2e` no longer plants a publicly-known admin into the
  production stack by default (report §M4); `backup.sh` no longer writes DB
  dumps world-readable (report §M5).
- [x] Deliverables:
  - M4: a guard at the **top** of `scripts/e2e.sh` (before deploy-up/deploy-
    seed): refuse to run with the default admin credentials unless
    `E2E_ALLOW_DEFAULT_ADMIN=1` is set — fail fast with a clear message.
    **Update CI**: the `e2e` job in `.github/workflows/ci.yml` sets
    `E2E_ALLOW_DEFAULT_ADMIN: 1` (the CI stack is throwaway; verified: the job
    runs `make e2e` on pushes to main and sets no admin env — without this the
    guard would turn CI red on the first push). Warning surfaced in
    `docs/DEPLOY.md` §7.1 and the `make e2e` help text. Post-run cleanup of
    the e2e admin is optional within the phase (if done, extend the ACs).
    (Landed: the guard sits after the credential resolution + `fail()` and —
    critically — BEFORE `trap teardown EXIT`, so a refusal never tears down a
    stack it never started. It refuses when EITHER resolved credential is at
    its public default — a strict superset of the literal reading: without the
    opt-in, BOTH must be overridden with private values. The defaults live in
    named `DEFAULT_ADMIN_EMAIL`/`DEFAULT_ADMIN_PASSWORD` constants so the
    guard can never drift fail-open; the fail message lists both escape hatches
    + the persistence risk. Post-run admin cleanup: skipped — explicitly
    optional; the override/reset-volumes guidance stays in DEPLOY.md §7.1.)
  - M5: `scripts/backup.sh` runs under `umask 077` (or explicit `chmod`):
    dest dir `700`, every artifact `600`; DEPLOY.md notes DEST must be
    private. (Landed: `umask 077` right after `set -euo pipefail` — before ANY
    file/dir creation — plus explicit `chmod 700 "$DEST"` after mkdir and
    `chmod 600` after each artifact's non-empty check (dump/sources/manifest),
    so pre-existing loose dirs/files end up tight too; header comment +
    DEPLOY.md §8 note.)
- [x] Acceptance criteria:
  - M4: running `./scripts/e2e.sh` without the opt-in exits non-zero with a
    clear message **before** stack bring-up/seed (recorded output); with the
    opt-in it proceeds past the guard. CI's `e2e` job stays green with the env
    addition. (Recorded 2026-12-11/12: refusal exits 1 with the actionable
    message, zero docker/pnpm activity, trap not yet armed; `E2E_ALLOW_DEFAULT_ADMIN=1`
    AND the both-overridden path both proceed past the guard into the normal
    flow (killed before deploy-up — CI's e2e job is the full-suite arbiter);
    fail-closed probes: opt-in `=0`/`=true`/empty/whitespace-padded and
    single-credential overrides all refuse. CI: env added to the `e2e` job —
    the job runs on this push.)
  - M5: `make backup DEST=<tmpdir>` → `stat` shows dir `700`, artifacts `600`
    (recorded output). (Recorded 2026-12-11: a pre-created 755 dest comes out
    700 and all three artifacts 600; `make backup` exit 0, manifest + sha256s
    intact; re-run independently by the D-007 reviewer.)
  - `bash -n` clean on both scripts; `make check` green. (`bash -n` ✓ both;
    `make check` ✓ exit 0 — 605 rust + 177 web, svelte-check 0 errors.)
- [x] Gates: `make check` + the recorded script demonstrations above. (Both ✓;
    demos recorded in the phase's PROGRESS entry. §8.4 round-trip run as the
    standing acceptance bar for backup-script changes — result in the PROGRESS
    entry.)

## Phase 6 — M6 + M8: build context + CI token scope (R3)

- [x] Goal: real DB dumps stop transiting the Docker build context (M6); CI
  runs with a least-privilege token and immutable action pins (M8). (Landed:
  `.dockerignore` backup + any-depth env + dump globs; `ci.yml` top-level
  `contents: read` + all 24 actions SHA-pinned.)
- [x] Deliverables:
  - M6: `.dockerignore` adds `backups`, `**/.env`, `**/.env.*` (and the dump
    globs `**/*.sql.gz`, `**/*.tar.gz`); the SvelteKit-conventional
    `apps/web/.env` case is covered. (Landed: all five patterns added — the
    `**/` env variants join the pre-existing root-anchored `.env`/`.env.*`/
    `deploy/.env` lines, so `apps/web/.env` is excluded at ANY depth; a
    "Backup artifacts" block covers the default `./backups` DEST plus the two
    dump globs as belt-and-braces. COPY-source enumeration across all three
    Dockerfiles: no collision with the new patterns — the only directory-wide
    COPY is `apps/web` (the M6 latent variant itself), and the real api build
    emitted 0 `CopyIgnoredFile` warnings. Benign side effect:
    `deploy/.env.example` is now also excluded — nothing COPYs `deploy/`, and
    the compose/smoke/e2e jobs read `deploy/.env` as a host file on the
    runner, which `.dockerignore` cannot affect.)
  - M8: `.github/workflows/ci.yml` gains top-level `permissions:
    contents: read`; every `uses:` pinned to a full commit SHA with a
    `# vX.Y.Z` comment. (Landed: top-level `permissions: contents: read` —
    every job only checks out code and builds; nothing writes back to GitHub
    (verified: no `gh api`/`GITHUB_TOKEN`/push usage in the workflow,
    Makefile, or scripts). All 24 `uses:` lines SHA-pinned with version
    comments: checkout v4.4.0 ×9, rust-toolchain stable-tip ×5, rust-cache
    v2.9.3 ×4, pnpm/action-setup v4.4.0 ×3, setup-node v4.4.0 ×3 — resolved
    via the GitHub API (annotated tags dereferenced to commits) and
    independently re-resolved by the D-007 reviewer: all match. Deviation
    note: `dtolnay/rust-toolchain@stable` has no vX.Y.Z tag for the branch
    usage, so its pin is the `stable` branch tip with a `# stable` comment —
    same immutability intent; dependabot's github-actions ecosystem (already
    configured) maintains the SHA pins.)
- [x] Acceptance criteria:
  - M6 sentinel demonstration: a file inside `backups/` does not enter the
    build context (recorded `docker build`), and `docker/api.Dockerfile` still
    builds — output recorded in the phase's PROGRESS entry. (Recorded
    2026-12-12 in the phase's PROGRESS entry: `backups/` + `apps/web/.env` +
    a root-level `*.tar.gz` sentinel — three `COPY` probes all failed with
    BuildKit `CopyIgnoredFile` warnings + errors (exit 1, verified under BOTH
    the BuildKit and legacy builders), a control probe (`COPY AGENTS.md`)
    passed, and the real `docker build -f docker/api.Dockerfile .` with the
    sentinels present succeeded — 0 `CopyIgnoredFile` warnings, image content
    intact. The D-007 reviewer re-ran every probe + the build independently.)
  - M8 grep-checkable: top-level `permissions:` present; zero mutable-tag
    `uses:` lines in the workflow. (`permissions: contents: read` top-level;
    `grep -nE "uses:.*@(v[0-9]|stable|main|master)"` → empty; 24/24 `uses:`
    lines match `@<40-hex-sha> # <version>`; YAML parses with all 9 jobs
    intact and no job-level `permissions:` overrides.)
  - CI green on the push of the phase commit (run recorded in PROGRESS). (Run
    48897071417 on the phase push `3c07375`: **all 9 jobs green** — core
    (rust/test/web/judging/audit/compose) + slow (judging-runsc, smoke, e2e);
    the SHA-pinned workflow ran end-to-end. Recorded in the PROGRESS session
    entry.)
- [x] Gates: `make check`. (✓ exit 0 — 605 rust + 177 web,
  svelte-check 0 errors — 2026-12-12. Config-only blast radius
  (`.dockerignore` + `ci.yml`): no worker/sandbox change, so
  `make test-judging` not required; CI's `compose`/`smoke`/`e2e` jobs are
  the standing arbiters for the build/compose surface.)

## Phase 7 — M9: production compose hardening (R3)

- [x] Goal: the remaining production compose services get resource limits and
  container hardening (report §M9 — a buggy/compromised api or worker can
  otherwise exhaust the sandbox host). (Landed: postgres, redis, api,
  migrate, seed, seed-content — the last as seed's sibling one-shot — all
  hardened; worker/socket-proxy untouched, already done in R-phases 1–2.)
- [x] Deliverables: postgres, redis, api, migrate, seed (the **worker** is
  already hardened in phase 2 and is deliberately excluded here) get memory +
  pids/cpus limits, `cap_drop: [ALL]`, `no-new-privileges`, log rotation
  (`max-size`), and `read_only` where feasible. (Landed on all six services:
  `deploy.resources.limits` — postgres 2cpu/1g/256pids, redis 1cpu/512m/128,
  api 2cpu/1g/256, one-shots 1cpu/256m/128 — `cap_drop: [ALL]`,
  `no-new-privileges:true`, logging 10m×3, and `read_only: true` on ALL six
  ("where feasible" resolved: every service can run read-only — postgres's
  socket dir + temp space go on tmpfs). Two `user:` overrides are REQUIRED
  enablers, not scope creep: the pinned postgres/redis entrypoints drop
  privileges via gosu/setpriv, which need CAP_SETUID/CAP_SETGID that
  cap_drop removes — so they now start directly as their service users
  (`user: postgres` uid 70, `user: redis` uid 999/1000; verified against the
  images' entrypoint source: the root branches — incl. their recursive
  `find … chown` — never run at uid≠0, so no EPERM path). postgres tmpfs:
  `/tmp` + `/run/postgresql:uid=70,gid=70,mode=0755` (a plain tmpfs is
  root-owned and the socket would fail); redis needs none (WORKDIR=/data is
  the writable volume); api carries an unused `tmpfs: [/tmp]` as insurance
  (its only write path is the sources volume; image already `USER app`).
  Upgrade path proven safe: old root-based runs chowned the whole volume
  trees recursively, so pre-existing pgdata/redisdata are already
  uid-70/999 — no data action for operators.)
- [x] Acceptance criteria:
  - [x] `docker compose -f deploy/docker-compose.yml config` renders with the
    hardening keys present on every service (recorded; standing gate: CI's
    `compose` job). (Renders clean with the real .env; reviewer's independent
    jq suite: 71/71 assertions across all six services + worker/socket-proxy
    unchanged + the H1 boundary guards still pass. seed/seed-content verified
    via `--profile tools config`.)
  - [x] The production stack still comes up: `make deploy-up` + healthy
    services (recorded). (Two independent demos 2026-12-12: fresh volumes and
    reused volumes — all services Up (healthy), migrate Exited (0),
    `RestartCount=0`/`OOMKilled=false` everywhere, `pg_isready` accepting,
    `redis-cli ping` PONG, `docker inspect` confirms runtime enforcement
    (User/CapDrop/ReadonlyRootfs/NanoCpus/Memory/PidsLimit/tmpfs per
    service). Beyond the AC: `./scripts/smoke.sh` green end-to-end against
    the hardened stack (submission judged 100%) and a SIGKILL'd postgres
    crash-recovery run (WAL recovery → healthy) — recorded in the PROGRESS
    session entry.)
  - [x] `make check` green. (exit 0 — 605 rust + 177 web, svelte-check 0
    errors; run by the implementer AND independently re-run by the D-007
    reviewer — 2026-12-12.)
- [x] Gates: `make check`. (✓ above. Config-only blast radius: no
  worker/sandbox/API code change, so `make test-judging` not required; CI's
  `compose`/`smoke`/`e2e` jobs are the standing arbiters for the compose
  surface — smoke re-run locally green by the reviewer.)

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
- Decisions D-011/D-012 are seeded into `docs/DECISIONS.md` (see the
  appendix pointer below) — implementation reads decisions, never
  invents them (AGENTS.md §6).

---

## Appendix — decisions

Seeded into `docs/DECISIONS.md` on approval (2026-12-11):

- **D-011** — Worker Docker-socket exposure: scoped socket proxy (Option A);
  worker non-root, no socket mount, full hardening set.
- **D-012** — Current-password throttling: failure-only counting, per-user
  key, 5-failures/15-min budget, 429 + `Retry-After`, no hard lockout.

Read the DECISIONS.md entries for the full context — implementation reads
decisions, never invents them.
