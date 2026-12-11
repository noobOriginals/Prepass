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
| Host filesystem outside the run's staging dir | Read-only rootfs + per-run bind mount (R-phase 1: each container mounts its OWN staging subdir at `/work` — the shared run root is worker-private 0700 and never mounted) + non-root uid; every worker read-back AND every worker write into staging is **symlink-safe** (§1.2 — Phase 34 read side + R-phase 1 write side) |
| Host network / internal services (Postgres, Redis, queue) | `--network none` per container |
| Other submissions in flight | Per-run staging dirs (per container run since R-phase 1 — one run can never touch another's staging), per-run containers, unique names |
| Hidden subtask data / expected outputs | Never staged into the sandbox beyond the inputs the run needs; never served to the frontend (API-level guarantees — the Phase 34 leak scans §1.1 prove them across every v2 surface) |
| Worker availability (queue liveness, disk, memory) | Time limit kill, pids cap, memory limit + swap off, staging disk watchdog (§6), compile/evaluator time budgets |
| Supply chain (dependencies, base images) | Digest-pinned sandbox images, `make audit` gate, Dependabot (§8) |

**Attacker capabilities assumed:** the attacker submits arbitrary code, can
run it concurrently with many submissions, can make it consume CPU/memory/disk
as fast as possible, can attempt kernel exploitation, network egress, and
escape from the container. The attacker does **not** assume root on the host.

**Trust boundary:** the Docker host (and the Docker daemon itself) — now
fronted by a scoped proxy. The worker does **not** hold the Docker socket:
since D-011 (Option A) the socket lives on the `socket-proxy` service
(`tecnativa/docker-socket-proxy` — haproxy path-prefix ACLs) and the worker
talks to it over the internal compose network (`DOCKER_HOST`). The worker
runs non-root (uid 1000) with the full hardening set (cap_drop ALL,
no-new-privileges, read-only rootfs + tmpfs /tmp, resource limits). The
proxy ACLs the API to the sections the worker needs — container lifecycle,
images (pull/inspect), volumes (inspect), info; build, commit, swarm,
secrets, networks, plugins, system, auth and the rest stay denied.

What remains is honest: a compromised worker can still drive the FULL
container lifecycle through the proxy (e.g. create a privileged container
mounting `/`) — CONTAINERS is prefix-wide, the proxy's granularity limit
(`EXEC=0` keeps exec inert: a created exec can never be started). That is
inherent to ANY socket-driven judge; the escalation path if the topology
outgrows a single VM is a dedicated docker host for judges (D-011 Option B).
The compensating controls: the symlink-safe staging writes (C1, R-phase 1 —
no arbitrary-write primitive left to amplify), the non-root + cap-drop +
no-new-privileges + read_only worker, and the seccomp/runtime tiers for the
sandboxes themselves. Residual-risk entry: §7.1.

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

### 1.2 Worker-side staging is symlink-safe on BOTH sides (Phase 34 read-back + R-phase 1 writes)

The staging dir is a **host** path, and a sandbox program (or an author-supplied
generator / reference solution) can leave a symlink in it whose *absolute*
target resolves against the **host** filesystem once the worker touches it.
The class has two sides and the inventory must cover both: Phase 34 closed
the **read-back** side — review finding C1 correctly noted that Phase 34's
inventory claimed completeness while covering only the reads; the **write**
side is inventoried below and was closed by R-phase 1.

**Read-back (Phase 34).** The container is gone by read-back (`run_sandbox`
removes it before every capture read), so every host-side read-back path is
guarded. The complete read-side inventory:

| Path | Guard | Behaviour on a symlink |
|---|---|---|
| `collect_files` / `visit` (files-mode output collection) | decides on the **directory entry's own file type** (which does not follow symlinks, unlike `path.is_dir()`/`path.is_file()`) | a symlinked file is skipped, a symlinked directory is never recursed into — the comparison sees them as missing (a sane `wrong_answer`) |
| `read_capped` (the stdout/stderr capture reader — scoring, diff summaries, the evaluator's stdout/stderr tails) | `symlink_metadata` check before opening | **refused** with a permanent `Staging` error (tampering — retrying cannot fix it); the read is also **capped** |
| `copy_captures_for_evaluator` (the stdin-mode evaluator prep — copies the run's captures into the evaluator's staging) | routes both reads through `read_capped` (Phase 34 review finding 1 — the raw read this replaced followed symlinks **and was uncapped**) | the symlinked capture is **not copied** (lenient skip) — the evaluator grades what is there; the host target is never read |
| `.peakmem` / `.etime` capture readers (`docker.rs`) | `capture_is_trusted` — one `symlink_metadata` lstat: symlink **or** missing owner-write (`mode & 0o200 == 0`; M2/R4-3 — the guard against a dir-locked planted capture that survives the wrapper's `rm -f`) is untrusted | treated as **absent** (the documented OOM / wall-time fallbacks still apply) |
| `read_bounded_text` (the generator's stdout capture — `generation.rs`) | `symlink_metadata` check (Phase 34 review finding 2 — the raw `File::open` this replaced followed symlinks) | **fails the seed** with a clear `Staging` reason (the content would otherwise flow into the candidate subtask inputs) |
| the generator's *stderr* capture | already routed through `read_text_file` → `read_capped` | refused (as above) |
| `.compiler_stderr` (`compile.rs`) | `symlink_metadata` check (Phase 34 review finding 3 — defense-in-depth; not exploitable today, no code execution in the compile phase) | treated as **absent** (the empty tail), matching the read's lenient semantics |
| `collect_artifacts` (the compiled-artifact walk — compile dir → payload, R-phase 1) | the entry's own file type, as `collect_files` (R-phase 1 addition — the compile dir is a staging area the artifact copy crosses) | a symlinked artifact is **skipped**, never read through |
| `dir_size_bytes` (the staging disk-watchdog walk — `docker.rs`) | lstat-based since Phase 9 (`symlink_metadata` per entry — it never follows a link, so a symlink loop cannot hang the walk) | a symlinked entry contributes **nothing** (its target is never stat'd or followed); a size monitor, not a content read-back — listed so the inventory is literally complete. Pinned by `dir_size_counts_files_and_ignores_symlink_loops` + `dir_size_missing_dir_is_zero` |

The container is gone by read-back, so nothing can write between the check and
the read — there is no TOCTOU window on the read side.

**Writes (R-phase 1, review finding C1).** The inverse class: the old layout
bind-mounted the whole per-submission run root — `0777`, **no sticky bit** —
rw at `/work` for *every* container, and the seccomp profile allows
`mkdir`/`symlink`/`rename`/`unlink`/`link`. A submitted program could rename
the tree aside and plant symlinks at **later** subtask positions; the worker's
subsequent `std::fs::write` followed them — an arbitrary-path,
arbitrary-content write as the worker's uid (root in production before D-011;
uid 1000 since), and the worker execs `docker` right after staging (the H1
amplifier — phase 2). R-phase 1 closes the write side with three mechanisms,
each pinned:

1. **Guarded write path** (`apps/worker/src/safepath.rs`) — every worker write
   into a run/staging dir verifies the target and each parent component are not
   symlinks (`symlink_metadata` walk; missing parents are created level-by-level
   with a guarded `create_dir` — never `create_dir_all`, which follows a
   symlinked intermediate dir) and opens with `O_NOFOLLOW`. A violation fails
   the run as a permanent `JudgeError::Staging` (tampering — the retry
   classification is unchanged).
2. **Reset before staging** — each per-run dir is reset (`remove_dir_all` +
   fresh create) before it is staged into. The reset never deletes through a
   planted link: a symlink at the path is unlinked as a link, and std's
   `remove_dir_all` unlinks interior symlinks as links (both behaviours verified
   empirically on macOS and Linux, and pinned).
3. **Per-run isolation + run-root mode** — each container run (compile, every
   subtask run, every evaluator run, every generator run) gets its **own**
   staging subdir (`compile/`, `run-<pos>/`, `eval-<pos>/`, `gen-<seed>/`)
   mounted at `/work` for that run alone; the run root is worker-owned `0700`
   and **never mounted**. Per-run dir mode scheme: `chown(1000:1000)` + `0700`
   when the worker can chown — in production it can: the worker container runs
   as uid 1000 / gid 1000 (D-011) and a chown to its own uid/gid on a dir it
   owns succeeds without capabilities, so the TIGHT mode is the production path;
   otherwise the documented fallback — `0777` on the per-run dir only
   (host-run dev: the worker is the host user and `chown` fails). The fallback
   is safe because of mechanisms 1 + 3: the sandbox can only ever write inside
   its own run dir, and no worker write follows a symlink. The `0777` +
   no-sticky-bit pattern on the run root is **gone**.

**The write-side inventory** — every worker write into a run/staging dir, its
guard, and its pin:

| Site | Guard | Behaviour on a symlink | Pin |
|---|---|---|---|
| Run-root creation (`StagingGuard::new`) | guarded worker-private create + `0700` (never mounted) | a symlinked component is refused; the root is not world-writable, so no sandbox can plant anything here at all | `staging_guard_run_root_is_worker_private` |
| Per-run dir init — compile/run/eval/gen (`safepath::prepare_run_dir`) | reset + guarded create + the mode scheme | a symlink at the path is unlinked (never followed); a symlinked parent component is refused (`Staging`) | `prepare_run_dir_is_sandbox_writable_and_resets_leftovers`, `safe_reset_dir_on_a_symlinked_path_unlinks_the_link`, `safe_reset_dir_unlinks_interior_symlinks_without_following` |
| Solution source + extra files (`prepare_and_compile` → the compile dir) | `safe_write_file` | refused (`Staging`); the link target is untouched | `safe_write_file_refuses_symlinked_target`, `safe_write_file_refuses_symlinked_parent` |
| Compiled-artifact collection (`collect_artifacts` — compile dir → payload) | the entry's own file type; symlinks skipped; copy caps | skipped, never read through | `collect_artifacts_skips_symlinks` |
| Payload handover (`stage_solution_payload` → every run dir — source + artifacts cross the staging areas here) | `safe_write_file` / `safe_write_file_exec` (0755 artifacts) | refused (`Staging`); target untouched | `stage_solution_payload_refuses_symlinked_destinations` |
| Subtask input staging (`stage_inputs` — `input.txt` and the `input/<path>` tree + parent creation) | `safe_write_file` (guarded parent creation) | refused (`Staging`); target untouched | `stage_inputs_refuses_symlinked_input_txt`, `stage_inputs_files_mode_refuses_symlinked_inputs` |
| Files-mode output dir + evaluator submission/expected trees | `safe_create_dir_all` | symlinked components refused | (as the `stage_inputs` / `stage_expected_outputs` pins) |
| Evaluator staging (`copy_captures_for_evaluator`, `copy_produced_files`, `stage_expected_outputs`, `evaluator.py`) | `safe_write_file` | refused (`Staging`); target untouched | `copy_captures_for_evaluator_refuses_symlinked_destinations`, `copy_produced_files_refuses_symlinked_destinations`, `stage_expected_outputs_refuses_symlinked_destinations` |
| Seccomp profile re-write (`seccomp::ensure_profile` — before every container spawn) | `safe_write_file`; the run root is worker-private and never mounted, so no sandbox can write here at all | refused (`Staging`) | `ensure_profile_refuses_symlinked_profile_file` |
| Generator staging (`generator.py` / `args.json` copies into each `gen-<seed>` dir — `generation.rs`) | `safe_write_file` + `prepare_run_dir` | refused (`Staging`) | `author_alone_malicious_generator_cannot_corrupt_staging` (end-to-end) |

**TOCTOU (check-then-open) on the write side — why the window is safe.**
Between the ancestor walk and the `O_NOFOLLOW` open, an attacker would have to
swap a path component. The only untrusted writer is a sandbox container's
program, and since R-phase 1 each container mounts **only its own** staging dir
at `/work`: a running container can write nowhere else — not the run root, not
another position's run dir. Subtasks run sequentially and `run_sandbox` removes
the container before the worker stages the next run, so while the worker
guarded-writes into run dir *i+1* no sandbox process of this job is alive, and
other jobs' containers are mounted on their own run dirs. The remaining writer
of a run dir is the worker itself, single-threaded per job. `O_NOFOLLOW`
additionally makes the final component's race fail-closed (ELOOP) regardless.
A hostile process outside the threat model (another uid with write access to
the staging volume) is out of scope — the staging volume is worker-owned and
no sandbox container can reach it (§1 threat model).

Pinned by the worker unit tests (`runner::tests::collect_files_skips_symlinks`,
`read_capped_refuses_symlinks`,
`peak_and_etime_readers_ignore_symlinked_captures`,
`evaluator_prep_does_not_follow_symlinked_captures`,
`generation::tests::read_bounded_text_refuses_symlinks`,
`collect_artifacts_skips_symlinks`, `staging_guard_run_root_is_worker_private`,
`stage_inputs_refuses_symlinked_input_txt`,
`stage_inputs_files_mode_refuses_symlinked_inputs`,
`stage_solution_payload_refuses_symlinked_destinations`,
`copy_captures_for_evaluator_refuses_symlinked_destinations`,
`copy_produced_files_refuses_symlinked_destinations`,
`stage_expected_outputs_refuses_symlinked_destinations`,
`seccomp::tests::ensure_profile_refuses_symlinked_profile_file`,
`safepath::tests::*`) and the end-to-end suite
(`tests/symlink_staging.rs`: the cross-position attack from subtask *i*
cannot corrupt subtask *i+1*, and the author-alone vectors — malicious
reference solution via the validation pipeline, malicious generator via the
generation pipeline — hold under a real sandbox).

## 2. Defense in depth (every sandbox container)

Each container invocation (compile, run, and evaluator alike — all go through
`run_sandbox`) is spawned with:

| Layer | Setting | Notes |
|---|---|---|
| Network | `--network none` | No interfaces; TCP/DNS probes fail (`ENETUNREACH`). |
| Filesystem | `--read-only` rootfs; single bind mount `<staging>/<run-dir>:/work:rw` — the run's **own** staging subdir (R-phase 1 per-run isolation; the shared run root is worker-private `0700` and never mounted); `--tmpfs /tmp` (24 MB) | Everything writable lives under `/work` (this run's staging dir — never another run's, never the run root) or the tiny tmpfs. |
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
the staging volume's mountpoint resolved via `docker volume inspect`). R-phase
1: the write is guarded (`safepath` — §1.2) and lands in the worker-private
run root (`0700`, never mounted), which no sandbox can write to at all — the
pre-fix re-write into the 0777 run root before every spawn was itself a C1
write primitive.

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
- Mechanism: while a container runs, the worker polls the **worker-side** view
  of the container's OWN staging dir every 200 ms (recursive size, symlinks
  never followed — a symlink loop cannot hang the walk). On exceed it kills
  the container and the run is **failed** (never scored) with a detail naming
  the cap and the observed usage.
- R-phase 1 refinement: since each container mounts only its own staging dir
  (per-run isolation), the watchdog polls exactly that dir — the cap is now
  precisely per container run (before, the shared run root accumulated across
  phases). Finished run dirs persist until the job ends (the run root is
  removed on `StagingGuard` drop); each was capped while it ran.
- **Worst case (known, queued as M-NEW-1):** the cap is per-run, not per-job —
  a job's total staging usage is bounded by (number of container runs) × cap,
  not by the cap alone (a 100-subtask submission ≈ 51 GB theoretical worst
  case). The pre-fix shared root bounded the job total at the cap. Follow-up:
  bound the total (remove finished run dirs after read-back, or a job-wide
  budget) — `docs/PROGRESS.md` fix queue.
- Coverage: compile, run, evaluator, and generator phases — all go through
  `run_sandbox`, which owns the watchdog.
- The poll targets the worker-visible staging view, so it works for both a
  host-run worker and a containerized worker (whose docker-visible host path
  is not otherwise reachable from inside).

**Best-effort semantics:** between two polls a fast writer can overshoot the
cap by up to one interval of writes (bounded, not unbounded). The cap limits
host-disk consumption per run; it is not a precise quota.

## 7. Residual risks

Honest list — what this design does **not** protect against:

1. **Docker API exposure — container-lifecycle level** (revised by D-011;
   was: "Docker socket = host root"). The full-API exposure is **removed**:
   the worker no longer mounts `/var/run/docker.sock` — the scoped
   `socket-proxy` denies build/commit/swarm/secrets/networks/plugins/system/
   auth/etc. What remains, honestly: a compromised worker can still drive
   the full **container lifecycle** (CONTAINERS=1 is prefix-wide —
   create/start/kill/rm/inspect/wait/attach/logs/cp; a privileged container
   mounting `/` is a host compromise) — inherent to any socket-driven judge;
   a dedicated docker host for judges (D-011 Option B) is the escalation
   path. Plus a new component: the proxy is a new failure mode (availability
   — the worker fail-fasts on an unreachable proxy) and a new attack surface
   (mitigated: ACL-scoped, no published ports, hardened, vendored template
   re-diffed on any base bump). Still holds from the old risk: the worker
   runs no untrusted code in its own process (and fail-fasts at startup when
   the Docker API is unreachable — proxy down = no judging, loudly); keep
   the host patched.
   Cross-reference: D-011, `docs/plans/2026-12-review-remediation.md`
   phase 2.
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
- [ ] The `socket-proxy` is never exposed beyond the internal compose network
      (no published `2375`), and the vendored haproxy template
      (`docker/socket-proxy-haproxy.cfg.template`) is re-diffed against
      upstream on any base-image bump (§7.1, D-011).
- [ ] Containment suite green in CI under **both** runtimes
      (`judging` + `judging-runsc` jobs) before any release.
- [ ] Postgres/Redis not exposed beyond loopback/private network (they sit on
      the same host as the worker — §7.1).