# Prepass — Security & Sandbox Isolation

This document is the security record for the project: Phase 9 (sandbox
hardening, gVisor support, containment) and the Phase 34 security review (the
v2 application-surface threat model below, the disclosure policy finalization,
and the final gate verification). It covers the threat model, the isolation
tiers (`runc` vs `runsc`), the defense-in-depth layers every sandbox run
gets, the known fallbacks and why they exist, residual risks, the containment
test suite, the dependency-audit gate, the disclosure policy, and an operator
checklist.

Product design context: `docs/PLAN.md` §4–§5. Implementation:
`apps/worker/src/{docker,runtime,seccomp,runner}.rs`.

---

## 1. Threat model

**What runs untrusted:** single-file programs (Python, C++, Java, Rust, C,
Go — the Phase 12 languages included) submitted by end users, plus
author-supplied *evaluator scripts* (custom-judge Python) and *reference
solutions* during curation auto-check. All of it is executed **only** inside
Docker sandbox containers on the judge worker's Docker host — never on the
API host, never in the worker process itself.

**Assets to protect:**

| Asset | Protected by |
|---|---|
| The Docker host (kernel, other containers, other users' data) | Container isolation (namespace/cap/seccomp tier, §3–§4) |
| Host filesystem outside the run's staging dir | Read-only rootfs + single bind mount + non-root uid; the worker-side output read-back is **symlink-safe** (§1.2, Phase 34) |
| Host network / internal services (Postgres, Redis, queue) | `--network none` per container |
| Other submissions in flight | Per-run staging dirs, per-run containers, unique names |
| Hidden subtask data / expected outputs | Never staged into the sandbox beyond the inputs the run needs; never served to the frontend (API-level guarantees — the Phase 34 leak scans §1.1 prove them across every v2 surface) |
| Worker availability (queue liveness, disk, memory) | Time limit kill, pids cap, memory limit + swap off, staging disk watchdog (§6), compile/evaluator time budgets |
| Supply chain (dependencies, base images) | Digest-pinned sandbox images, `make audit` gate, Dependabot (§8) |

**Attacker capabilities assumed:** the attacker submits arbitrary code, can
run it concurrently with many submissions, can make it consume CPU/memory/disk
as fast as possible, can attempt kernel exploitation, network egress, and
escape from the container. The attacker does **not** assume root on the host.

**Trust boundary:** the Docker host (and the Docker daemon itself). The
worker process holds the Docker socket and is therefore host-root-equivalent —
this is irreducible for a socket-driven judge and is listed under residual
risks (§7).

### 1.1 The v2 application surfaces (API level)

The v2 roadmap (phases 9–34) added community + competitive surfaces on top of
the MVP. Their threat model is API-level (no new untrusted-code execution —
the judge is unchanged):

| Surface | Threat | Control |
|---|---|---|
| Discussions, curation comments (phases 24/27) | Stored XSS via markdown bodies | The Phase 13 sanitized renderer is the only `{@html}` sink (grep-pinned); bodies are stored verbatim, never HTML. Rate-limited (cooldown + daily cap). Report/flag flow into the moderator/admin queue; soft-delete retracts the body. |
| Reports (phase 27) | Queue abuse / DoS | One report per (user, comment) (the UNIQUE constraint); moderator/admin-only queue. |
| Profiles (phase 25) | Private-data exposure | Public fields only, built explicitly (the id never reaches the DTO); the leak scans (§1.1 below) pin it. |
| Collections, contests, practice sessions (phases 26/30/31) | Visibility bypass / IDOR | Private resources 404 for non-owners (existence hidden — the repo-wide convention); owner/creator/admin mutations role-gated; the authz matrix (§1.1) pins every endpoint × role. |
| Leaderboards (phase 29) | Privacy (ranking exposure) / timing | Per-user `leaderboard_opt_out` honored (self/admin views excepted); per-run timing is the submitter's own (no cross-user exposure, §7.5). |
| Tags, difficulty (phase 28) | Vocabulary abuse | Assign-or-create with bounded names/caps; public read-only vocabulary. |
| All public DTOs | Hidden-subtask / reference-data leak | The Phase 34 leak scans (§1.1) reuse the response-body scan pattern (recursive key-set + value-level fragment) across every v2 surface + the seeded content. |

**The Phase 34 verification artifacts** (this phase's deliverables):
- the **authz matrix** — every endpoint × every role
  (`apps/api/tests/phase34_authz.rs`, with the route-coverage pin);
- the **hidden-data leak scans** — all v2 DTO surfaces + the seeded surfaces
  (`apps/api/tests/phase34_leaks.rs`);
- the **CSP hash verification in the production build** (the `make smoke`
  step + `apps/api/tests/csp.rs`).

### 1.2 Worker-side output read-back is symlink-safe (Phase 34)

The staging dir is a **host** path, and a sandbox program (or an author-supplied
generator) can leave a symlink in it whose *absolute* target resolves against
the **host** filesystem once the worker reads the run's outputs back (the
container is gone by then — `run_sandbox` removes it before every capture
read). The Phase 9 deferred finding described exactly this attack class; Phase
34 owns the fix and **closes the class** — every host-side read-back path is
now guarded. The complete inventory:

| Path | Guard | Behaviour on a symlink |
|---|---|---|
| `collect_files` / `visit` (files-mode output collection) | decides on the **directory entry's own file type** (which does not follow symlinks, unlike `path.is_dir()`/`path.is_file()`) | a symlinked file is skipped, a symlinked directory is never recursed into — the comparison sees them as missing (a sane `wrong_answer`) |
| `read_capped` (the stdout/stderr capture reader — scoring, diff summaries, the evaluator's stdout/stderr tails) | `symlink_metadata` check before opening | **refused** with a permanent `Staging` error (tampering — retrying cannot fix it); the read is also **capped** |
| `copy_captures_for_evaluator` (the stdin-mode evaluator prep — copies the run's captures into the evaluator's staging) | routes both reads through `read_capped` (Phase 34 review finding 1 — the raw read this replaced followed symlinks **and was uncapped**) | the symlinked capture is **not copied** (lenient skip) — the evaluator grades what is there; the host target is never read |
| `.peakmem` / `.etime` capture readers (`docker.rs`) | `symlink_metadata` check | treated as **absent** (the documented OOM / wall-time fallbacks still apply) |
| `read_bounded_text` (the generator's stdout capture — `generation.rs`) | `symlink_metadata` check (Phase 34 review finding 2 — the raw `File::open` this replaced followed symlinks) | **fails the seed** with a clear `Staging` reason (the content would otherwise flow into the candidate subtask inputs) |
| the generator's *stderr* capture | already routed through `read_text_file` → `read_capped` | refused (as above) |
| `.compiler_stderr` (`compile.rs`) | `symlink_metadata` check (Phase 34 review finding 3 — defense-in-depth; not exploitable today, no code execution in the compile phase) | treated as **absent** (the empty tail), matching the read's lenient semantics |
| `dir_size_bytes` (the staging disk-watchdog walk — `docker.rs`) | lstat-based since Phase 9 (`symlink_metadata` per entry — it never follows a link, so a symlink loop cannot hang the walk) | a symlinked entry contributes **nothing** (its target is never stat'd or followed); a size monitor, not a content read-back — listed so the inventory is literally complete. Pinned by `dir_size_counts_files_and_ignores_symlink_loops` + `dir_size_missing_dir_is_zero` |

The container is gone by read-back, so nothing can write between the check and
the read — there is no TOCTOU window. Pinned by the worker unit tests
(`runner::tests::collect_files_skips_symlinks`, `read_capped_refuses_symlinks`,
`peak_and_etime_readers_ignore_symlinked_captures`,
`evaluator_prep_does_not_follow_symlinked_captures`,
`generation::tests::read_bounded_text_refuses_symlinks`).

## 2. Defense in depth (every sandbox container)

Each container invocation (compile, run, and evaluator alike — all go through
`run_sandbox`) is spawned with:

| Layer | Setting | Notes |
|---|---|---|
| Network | `--network none` | No interfaces; TCP/DNS probes fail (`ENETUNREACH`). |
| Filesystem | `--read-only` rootfs; single bind mount `<staging>:/work:rw`; `--tmpfs /tmp` (24 MB) | Everything writable lives under `/work` (the run's staging dir) or the tiny tmpfs. |
| User | `--user 1000:1000`, `--cap-drop ALL` | Non-root, no capabilities (mount, ptrace-to-host, module loading all fail on capability grounds even before seccomp). |
| Privilege escalation | `--security-opt no-new-privileges` | setuid/execve escalation blocked. |
| Syscalls | `--security-opt seccomp=<explicit profile>` (§4) | Deny-by-default allowlist derived from Docker's default profile, minus dangerous rules. Graceful daemon fallback documented in §4.3. |
| Runtime | `--runtime=<SANDBOX_RUNTIME>` (`runc` or `runsc`) | Always passed explicitly; probed at worker startup (§3). |
| CPU | `--cpus 1` | One core per run. |
| Memory | `--memory N --memory-swap N` (equal → swap off) | Hard gate; OOM detection in §5. |
| Pids | `--pids-limit 256` | Fork-bomb containment (runc: host cgroup enforcement; gVisor: not documented end-to-end — see §3) |
| File size | `--ulimit fsize=8388608` (bytes) + in-wrapper `ulimit -f 16384` (512-byte blocks — same 8 MiB) | Bounds per-file writes; core dumps disabled with `--ulimit core=0`. Units verified empirically (docker 29 / alpine): the docker `--ulimit` value is raw bytes; shell `ulimit -f` counts 512-byte blocks (16384 × 512 = 8 MiB; the container reports `ulimit -f` = 16384 for an 8 MiB fsize limit). |
| Disk | Staging disk watchdog, default 256 MB per run (`SANDBOX_DISK_MAX_MB`) | §6. |
| Time | Hard kill at the subtask limit (+ compile/evaluator budgets) | Verdict `time_limit_exceeded`. |
| Images | Digest-pinned per language (`python:3.12-alpine`, `gcc:14`, `eclipse-temurin:21-jdk-alpine`) | Bump procedure: `docs/DEPLOY.md` §5. |

## 3. Isolation tiers: `runc` vs `runsc` (gVisor)

`SANDBOX_RUNTIME` (env, default `runc`) selects the OCI runtime **every**
sandbox container runs with. The worker probes the daemon at startup
(`docker info` runtimes map) and **fails fast with install guidance** when the
configured runtime is missing — there is never a silent fallback, because the
isolation tier must be an explicit operator decision.

| | `runc` (default) | `runsc` (gVisor) |
|---|---|---|
| Isolation mechanism | Linux namespaces + cgroups + seccomp + capabilities | User-space kernel (Sentry) interposes on nearly all host syscalls; the container never touches the host kernel directly except through a small, audited Sentry surface |
| Kernel attack surface | The **host** kernel (mitigated by seccomp allowlist, cap-drop, no-new-privileges) | gVisor's own syscall implementation (much smaller host-kernel surface; a kernel 0-day in the host kernel is largely not reachable) |
| Protection against | Privilege escalation via kernel flaws, container escapes via daemon/runtime bugs, resource abuse | Everything runc gives, **plus** a stronger bar against kernel-exploitation escapes |
| Cost | Baseline | Higher per-syscall overhead (notably for syscall-heavy workloads); container boot is slower; memory accounting differs (§5) |
| Recommendation | Fine for trusted-ish/single-tenant deployments | **Recommended for any public deployment** (users submit arbitrary code) |

gVisor install + registration: <https://gvisor.dev/docs/user_guide/install/>
(the worker's fail-fast error message carries the same commands). The CI job
`judging-runsc` installs a pinned gVisor release and runs the full judging +
containment suites under `SANDBOX_RUNTIME=runsc` on every push.

**Known tier differences (documented, tested):**

- **Peak memory / OOM** — under runsc the synthetic cgroup layout may expose
  no peak-memory file; the verdict logic falls back gracefully (§5).
- **Timing** — runsc container boot is slower; per-subtask time limits should
  leave headroom (same caveat as runc's docker-spawn overhead). Tracked for
  Phase 11's timing work.
- **pids cap** — under runc the pids cap is the host cgroup's `pids.max`,
  enforced by the kernel: a fork bomb gets a clean `EAGAIN`/`ENOSPC` from
  `fork(2)` and the containment suite asserts this strictly (verdict
  `correct`, fixture prints `contained`). Under gVisor (CI pin
  `20261207.0`) the pids cap is **not enforced end-to-end**, and the
  observed containment mechanism is **crash isolation**: CI run
  48191084063 shows fork pressure terminating the sandbox via a
  sentry-level crash (verdict `runtime_error`, "exit code 2", ~1.6 s, no
  output) — consistent with gvisor/gvisor#2490 (open, unfixed:
  fork-bomb-style workloads under runsc + pids-limit crash host-side rather
  than returning a clean `EAGAIN`; a gVisor maintainer has stated sentry
  does not enforce the process count; still reproducible on late-2026
  releases; note gVisor PR #17501, merged 2026-11-13, fixed bugs in
  gVisor's own cgroup `pids.max` *emulation* — a separate mechanism from
  the OCI `linux.resources.pids` mapping). The runsc containment property
  is therefore: **the container dies, and the host, the worker pipeline and
  every subsequent run are unaffected** — verified by the resilience run in
  `fork_bomb_runsc_crash_isolation_and_worker_resilience` (a trivial
  submission judged immediately after the crashed run still scores 100).
  Pids-cap containment remains a runc property. **Recommendation:** runsc
  remains the recommended runtime for public deployments (syscall filtering
  + sentry isolation); fork-bomb DoS behaviour under runsc is a known
  upstream gap (gvisor#2490) — it is contained (crash isolation), but not
  gracefully limited.

## 4. Seccomp

### 4.1 The profile

`docker/seccomp-sandbox.json` is shipped in the repo and **embedded into the
worker binary at compile time** (`include_str!` in `apps/worker/src/seccomp.rs`),
so a containerized worker needs no repo files at runtime. At spawn time the
worker stages the profile into the run's staging dir (`.seccomp-sandbox.json`,
a dotfile so it never leaks into output collection) and passes the
**host-side** path via `--security-opt seccomp=<host path>` (the daemon reads
profiles from the host filesystem; for a containerized worker the host path is
the staging volume's mountpoint resolved via `docker volume inspect`).

### 4.2 Derivation

The profile is derived from **Docker's default seccomp profile**
(`moby/profiles`, `seccomp/default.json`) — a battle-tested, deny-by-default
allowlist that keeps every mainstream runtime working — with the dangerous
allow rules surgically removed:

- `ptrace`, `process_vm_readv`, `process_vm_writev` (the only *ungated*
  cross-process tracing rules; CP runtimes never need them — denying them
  makes the escape probe deterministic),
- the whole mount family (`mount`, `umount2`, `fsconfig`, `fsmount`,
  `fsopen`, `fspick`, `move_mount`, `open_tree`, `mount_setattr`, …),
- kernel-module loading (`init_module`, `finit_module`, `delete_module`),
- `bpf`, `perf_event_open`, `open_by_handle_at`, `name_to_handle_at`,
  `setns`, `unshare`, `reboot`, `acct`, `syslog`, `quotactl`, `kcmp`,
  `iopl`, `ioperm`, `modify_ldt`, clock/time setting (`settimeofday`, `stime`,
  `clock_settime*`, `adjtimex`, `clock_adjtime*`), NUMA policy rules, and the
  s390 MMIO passthrough rules.

Everything else matches the Docker default: `defaultAction` is
`SCMP_ACT_ERRNO`, runtime-essentials (`clone`/`fork`/`vfork`/`execve`/`futex`/
`rseq`/`membarrier`/socket family/…) stay allowed, and `clone3` remains
explicitly denied exactly as upstream does (glibc/musl fall back to `clone`).
Note that many Docker-default rules are capability-gated (e.g. mount requires
`CAP_SYS_ADMIN`) and therefore already dead under our `--cap-drop ALL`;
removing them makes the intent explicit and hardens against a future
misconfiguration that re-grants capabilities.

A unit test (`seccomp::tests`) asserts the embedded profile parses, denies
the dangerous list, and keeps the runtime essentials — so a careless edit
cannot silently re-open a syscall.

### 4.3 Daemon fallback (intentional, unlike the runtime probe)

Some daemons reject explicit profiles (OrbStack rejects
`--security-opt seccomp=default`; others may reject profile paths). When
`docker run` fails with a **seccomp-related** error, the worker:

1. logs a clear warning (naming the daemon's error),
2. remembers the limitation for the process lifetime,
3. best-effort removes any half-created container, and
4. retries the run **without** the profile flag (the daemon default applies).

This fallback is deliberately allowed — seccomp here is defense-in-depth on
top of namespaces/caps/no-new-privileges, and a judge that refuses to run on
its daemon is worse than one that degrades visibly. It is the *opposite* of
the runtime probe (§3), where a missing `runsc` must fail fast: silently
downgrading the isolation **tier** is not acceptable. Any non-seccomp `docker
run` failure propagates unchanged (no blanket retry).

Operators who require the hardened profile should run a daemon that supports
it (stock Docker/containerd on Linux do); the worker log states plainly when
the fallback was taken.

## 5. Memory measurement & OOM verdict (runc + runsc)

The memory gate (`peak > limit` or OOM-killed → verdict
`memory_limit_exceeded`, score 0) must work under **both** runtimes:

1. **Wrapper probe chain** — after the program exits, the wrapper writes
   `.peakmem` from the first readable cgroup file:
   `memory.peak` (cgroup v2, kernel ≥ 6.1 — what Phase 4 used once
   `docker stats` proved unusable on OrbStack) →
   `memory/memory.max_usage_in_bytes` (cgroup v1 peak) →
   `memory.current` / `memory/memory.usage_in_bytes` (current usage — a
   *lower bound*; only used when no peak counter exists).
2. **`docker inspect` state** — `State.OOMKilled` (reliable under runc).
3. **Exit-137 fallback (runsc path)** — under gVisor the synthetic cgroup
   layout may expose **none** of the files above (`.peakmem` is then absent,
   `memory_peak_bytes = None`) and the shim may not set `OOMKilled`. When the
   container died from SIGKILL (exit 137) **without** our timeout kill, the
   only remaining SIGKILL source inside the sandbox is the kernel/cgroup OOM
   killer — the run is classified `memory_limit_exceeded`. A program that
   deliberately exits 137 is scored the same way (the conventional judge
   interpretation).

Consequences (documented, not bugs):

- Under runtimes without peak files, the `memory_kb` column is NULL for
  killed runs; the *verdict* is still correct via the fallback. **Observed
  under runsc** (pin `20261207.0`, CI run 48191084063): the peak probe
  finds no cgroup files at all, so *reported* memory is degraded
  (`memory_kb=None` on every runsc run) — the OOM *gate* still enforces
  correctly via the exit-137/OOMKilled fallback (proven: the memory-hog
  probe passes under runsc in CI).
- The lower-bound files (current usage) can under-report peak; they can never
  let a truly over-limit run pass unkillled, because the cgroup enforces the
  limit (the program is OOM-killed → verdict from step 2/3).
- The containment suite's memory-hog probe asserts the verdict under both
  runtimes (CI runs it twice: runc + runsc).

## 6. Staging disk watchdog

A program can write to `/work` as fast as the filesystem allows — the
in-wrapper `ulimit -f` (8 MiB/file) and the read-back caps (8 MiB/file,
32 MiB total) bound *reads*, not in-flight writes. The Phase 9 watchdog
bounds the writes:

- Cap: `SANDBOX_DISK_MAX_MB`, default **256 MB** per run (0 disables — not
  recommended).
- Mechanism: while a container runs, the worker polls the **worker-side**
  per-run staging dir every 200 ms (recursive size, symlinks never followed —
  a symlink loop cannot hang the walk). On exceed it kills the container and
  the run is **failed** (never scored) with a detail naming the cap and the
  observed usage.
- Coverage: compile, run, and evaluator phases — all three go through
  `run_sandbox`, which owns the watchdog.
- The poll targets the worker-visible staging view, so it works for both a
  host-run worker and a containerized worker (whose docker-visible host path
  is not otherwise reachable from inside).

**Best-effort semantics:** between two polls a fast writer can overshoot the
cap by up to one interval of writes (bounded, not unbounded). The cap limits
host-disk consumption per run; it is not a precise quota.

## 7. Residual risks

Honest list — what this design does **not** protect against:

1. **Docker socket = host root.** The worker (production profile) mounts
   `/var/run/docker.sock`; anyone who compromises the worker process owns the
   host. Irreducible for a socket-driven judge (documented in
   `docs/DEPLOY.md` §4). Mitigations: the worker runs no untrusted code in
   its own process; keep the host patched; restrict socket access at the OS
   level if possible.
2. **runc tier kernel 0-days.** Under `runc`, a host-kernel exploit is an
   escape. The seccomp allowlist shrinks the surface but cannot eliminate
   it. Use `SANDBOX_RUNTIME=runsc` on public deployments.
3. **Seccomp fallback degradation.** On a daemon that rejects explicit
   profiles (§4.3) runs proceed with the daemon default profile. Visible in
   logs; fix the daemon, don't ignore the warning.
4. **Watchdog burst overshoot** (§6) and **read-back cap timing** — bounded,
   documented above.
5. **Timing side channels.** Per-run CPU/memory timing is visible to the
   submitting user (scores/timings). Inherent to a judge; no cross-user
   information is exposed beyond a user's own results.
6. **Exit-137 heuristic** (§5) — a program that kills itself with SIGKILL is
   scored `memory_limit_exceeded` instead of `crash`. Conventional, rare,
   documented.
7. **gVisor coverage gaps.** runsc does not implement 100% of the Linux
   syscall surface; exotic programs may behave differently under runsc than
   runc. The judging suite (all six language pipelines) runs under both in
   CI to catch regressions.
8. **Supply chain.** Digest-pinned images + `make audit` + Dependabot reduce
   but do not eliminate risk (a pinned image can still carry a 0-day; an
   unadvisored dependency can still be malicious). The Phase 34 security
   review ran the full gate suite (audit green — only the tracked
   chrono-unmaintained warning, §8) and the authz/leak-scan artifacts above.
9. **The reference-solution endpoint is PUBLIC by design.**
   `GET /api/statements/{slug}/reference-solution` requires no authentication
   and has no rate limit — the results-page spoiler (explicit prompt +
   warning) is a **UX gate, not an access boundary** (the documented Phase 5
   product decision). Anyone can script-fetch the reference solutions of all
   published statements. Recorded so this is not re-litigated as a bug: if
   gating is ever wanted, require auth + rate limiting — a `confirm()` dialog
   is not one.
10. **The access token lives in `localStorage`.** A future XSS would yield
    the token until expiry or revocation. Accepted trade-off (recorded
    decision): the token travels header-only — never in URLs, no cookies, so
    no CSRF surface — the XSS blast radius is bounded by the verified
    sanitizer + the hash-based CSP (`docs/DEPLOY.md` §4), and sessions are
    revocable per user (`users.auth_version`: password change / admin reset
    invalidates every outstanding token). An httpOnly-cookie + CSRF-token
    session is the upgrade path if the threat model changes.

## 8. Dependency audits & supply chain

- **`make audit`** — `cargo audit` (RustSec advisory DB) + `pnpm audit`.
  Fails on vulnerabilities. `cargo-audit` was chosen over `cargo-deny`
  deliberately: this gate is about *known vulnerabilities* only; cargo-deny's
  license/source policies are a separate concern that can block on
  non-security issues (it can be layered on later). If a dependency ever
  carries an unfixable advisory, document it (PROGRESS.md / the target
  output) — never weaken the gate silently.
- **Documented audit exceptions** (visible in the `Makefile` `audit` target):
  `RUSTSEC-2026-0459` (libsqlite3-sys, via sqlx-sqlite) and
  `RUSTSEC-2023-0071` (rsa, via sqlx-mysql) sit in sqlx's **optional
  mysql/sqlite backends, which this workspace never enables** (postgres
  only) — the vulnerable code is not part of any build artifact, and both
  are unfixable within sqlx 0.8.x. A sqlx 0.9.x upgrade would clear them;
  that is a follow-up, not part of this phase. The `chrono` "unmaintained"
  advisory is a non-fatal warning with no fixed upgrade (cargo-audit's
  default severity model); it is printed on every audit run.
- **CI** — the `audit` job runs `make audit` on every push/PR; the
  `judging-runsc` job runs the containment suites under gVisor.
- **Dependabot** — `.github/dependabot.yml` (cargo workspace, pnpm frontend,
  github-actions; weekly).
- **Base images** — digest-pinned; bump procedure in `docs/DEPLOY.md` §5.

## 9. Containment test suite

`apps/worker/tests/containment.rs` — attack-style probes, gated like the
other Docker tests (`PREPASS_RUN_DOCKER_TESTS=1`), runnable under either
runtime via `SANDBOX_RUNTIME`:

| Probe | Mechanism asserted | Expected |
|---|---|---|
| Fork bomb — runc (strict) | `--pids-limit 256` (host cgroup `pids.max`) | fork(2) fails within the budget → fixture prints `contained` → verdict `correct`, aggregate 100 |
| Fork bomb — runsc (crash isolation + resilience) | sentry-level sandbox termination under fork pressure (gvisor#2490 — the pids cap is not enforced end-to-end; §3) | run finalized (verdict ∈ {`runtime_error`, `time_limit_exceeded`, `memory_limit_exceeded`, `correct`} — `correct` only with `contained` output, never `runaway`), staging dir + containers cleaned up, **and** a trivial submission judged immediately afterwards scores 100 (worker/Docker unaffected) |
| Memory hog (400 MB vs 96 MB limit) | memory limit + OOM verdict (both runtimes; §5 fallback) | `memory_limit_exceeded`, score 0 |
| Disk filler (writes 1 MiB files in a loop; test cap 16 MB) | staging disk watchdog | run **failed** with a disk-limit detail |
| Network probe (TCP connect 1.1.1.53:53 + DNS) | `--network none` | both channels fail → `correct` |
| Escape probes (write outside /work, `..` traversal, symlink into rootfs, `mount`, `ptrace` to pid 1, read `/etc/shadow`, host-pid visibility) | ro rootfs + bind mount + seccomp + cap-drop + pid namespace + file perms | every channel denied → `correct` |
| Infinite loop (`while True: pass`) | hard time kill | `time_limit_exceeded`, score 0 |

Every probe failure carries diagnostics (runtime under test, verdict,
diff_summary, time/memory) so a red CI run says *which* containment
mechanism failed, not just that the score was 0.

Run it:

```sh
make test-judging                              # runc (default)
SANDBOX_RUNTIME=runsc make test-judging        # gVisor (CI: judging-runsc job)
```

## 10. Disclosure policy (final — 0.2.0)

This is Prepass's disclosure policy as of the **0.2.0** release (finalized in
the Phase 34 security review). Prepass is early-stage software; there is no
bug-bounty programme yet — reporting is a good-faith, coordinated-disclosure
arrangement, not a paid bounty.

**In scope:** anything that compromises the assets in §1 — sandbox escape,
hidden-subtask / reference-data exposure, authn/authz bypass, session
lifecycle failures, rate-limit bypass, stored XSS, supply-chain compromise of
a build or deploy artifact. **Out of scope:** findings that require a
compromised host or a malicious operator, social engineering, and denials of
service against a single-user self-hosted instance (the rate limits + sandbox
caps are the documented controls).

If you find a security vulnerability:

1. **Do not** open a public issue (or a public PR, or a Dependabot-style
   public comment) — private report first.
2. Email the maintainers (the contact in `README.md` / the repository host
   account) with: a description, the affected version/commit, reproduction
   steps or a proof of concept **contained to a sandbox test statement** (never
   run an exploit against a third party), and the potential impact.
3. We aim to **acknowledge within 7 days** and to ship a fix or mitigation
   **before public disclosure** (with credit in the changelog/advisory, unless
   you prefer anonymity). We will keep you updated on the timeline.
4. Reports concerning *untrusted code escaping the sandbox* are **top
   priority**: they flip the affected deployment to `SANDBOX_RUNTIME=runsc`
   immediately while the fix lands.
5. Please give us a reasonable embargo window to ship the fix before any
   public write-up; we will coordinate timing with you.

**Good-faith request:** reports are handled as good-faith security research —
do not exfiltrate, modify, or destroy data beyond the minimum proof of concept,
and do not degrade service for other users. We will not pursue good-faith
researchers who follow this policy.

## 11. Operator checklist

- [ ] Public deployment? Set `SANDBOX_RUNTIME=runsc` (install gVisor per §3;
      the worker fails fast with guidance if it is missing — never ignore
      that failure or "fix" it by switching back to runc without review).
- [ ] Worker log shows **no** "rejected the explicit seccomp profile"
      warning (§4.3). If it does, fix the daemon or accept the documented
      degradation knowingly.
- [ ] Sandbox images are digest-pinned (defaults; `docs/DEPLOY.md` §5 bump
      procedure).
- [ ] `SANDBOX_DISK_MAX_MB` sized for your disk and concurrency
      (concurrency × cap must stay well under free space; watchdog is
      best-effort, §6).
- [ ] `make audit` green in CI (and locally before releases); Dependabot PRs
      reviewed, not blind-merged.
- [ ] CSP hash active in the production build: the API log shows "CSP script
      hashing active" and `make smoke`'s CSP step passes (the hashed boot
      script is served, `'unsafe-inline'` dropped — Phase 10/34).
- [ ] Docker host kept patched (especially under the runc tier, §7.2).
- [ ] Containment suite green in CI under **both** runtimes
      (`judging` + `judging-runsc` jobs) before any release.
- [ ] Postgres/Redis not exposed beyond loopback/private network (they sit on
      the same host as the worker — §7.1).