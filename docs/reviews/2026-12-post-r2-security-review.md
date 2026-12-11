# Prepass — post-R-phase-2 security re-review (R-phases 1–2: C1 + H1)

**Date:** 2026-12-11 (evening) · **Unit reviewed:** the full remediation state
of R-phases 1–2 = `git diff 3a90efc` (pre-remediation → HEAD) PLUS the
uncommitted working tree (R-phase 2, uncommitted by design — the workflow
agent commits after this review), i.e. the tree as it would be after R-phase 2
lands. Sources: `docs/plans/2026-12-review-remediation.md` phases 1–2,
D-011 (Option A), D-007, the original review's C1/H1 sections
(`docs/reviews/2026-12-full-code-review.md`), the phase-1 review record
(`docs/reviews/2026-12-r-phase-1-review.md`).
**Reviewer:** fresh-context security reviewer agent (`prepass-security`
ritual; reports only — never edits; this doc is the only file written).
**Trigger:** the plan's review cadence — full security re-review after phase 2
(phase-2 AC: "findings → fix queue, none blocking"). This is the last gate
before the wave's first two phases are recorded as closing the two
public-deployment blockers.

> Finding IDs below use the `R2-NEW-` prefix (same convention as the
> phase-1 review's `M-NEW-`/`L-NEW-` handles). The phase-1 follow-ups
> (M-NEW-1, L-NEW-2, L-NEW-4) are re-assessed in §5 — they are NOT re-reported
> as new.

---

## Verdict

**FINDINGS — none blocking.** Both remediation claims hold under adversarial
verification:

- **C1 is closed** (R-phase 1, committed `7b091f8`): every worker write into a
  run/staging dir goes through `safepath` (ancestor symlink walk + `O_NOFOLLOW`
  + permanent `Staging` on violation), per-run dirs are reset before staging,
  each container mounts ONLY its own per-run subdir, and the 0777 + no-sticky
  run-root pattern is gone (worker-private 0700, never mounted). The write
  primitive that amplified H1 no longer exists.
- **H1's full-API exposure is removed** (R-phase 2, working tree): the docker
  socket is mounted on `socket-proxy` ONLY (rendered-config verified), the
  worker has no socket mount, runs uid/gid 1000 non-root with the full
  hardening set, and reaches the daemon through an ACL-scoped haproxy. Live
  probes against the real stack components confirmed the ACL behaves as
  documented — including the two claims most worth attacking (EXEC-inert;
  prefix-ACL path tricks).

Three LOW findings (all non-blocking, all → fix queue): a CI regression-guard
coverage gap, a SECURITY.md granularity-precision gap, and an upgrade-note
sharp edge. The SECURITY.md/DEPLOY.md/CHANGELOG claims were checked
line-for-line against the code and the live topology — the only mismatch found
is R2-NEW-2 (doc understates IMAGES/VOLUMES ACL granularity; the CONTAINERS
granularity IS honestly disclosed). The §7.1 residual-risk revision is honest
(§6 below). No C or H findings; nothing blocks recording R-phases 1–2.

---

## 1. What was verified positively (the claims that held up)

### C1 closure (R-phase 1 — committed code, re-read in full)

| Claim | Evidence |
|---|---|
| Every staging write is guarded | `apps/worker/src/safepath.rs`: `write_file_with_mode` does (1) `safe_create_dir_all` on the parent chain — level-by-level `create_dir` with a `symlink_metadata` walk, NEVER `create_dir_all` (which follows symlinked intermediates), (2) `refuse_symlink_target` on the final component, (3) `O_CREAT\|O_WRONLY\|O_TRUNC\|O_NOFOLLOW` open (ELOOP → permanent `Staging`; other errors → transient `Resource`), (4) explicit `set_mode` (umask-independent). All staging write sites in `runner.rs`/`compile.rs`/`seccomp.rs`/`generation.rs`/`check.rs` route through it (`safe_write_file`, `safe_write_file_exec`, `safe_create_dir_all`, `prepare_run_dir`) — matches the §1.2 write-side inventory row-for-row. |
| Resets never delete through a planted link | `safe_reset_dir`: symlink at the path → `remove_file` (unlink the LINK); real dir → std `remove_dir_all` (unlinks interior symlinks as links). Pinned (`safe_reset_dir_on_a_symlinked_path_unlinks_the_link`, `safe_reset_dir_unlinks_interior_symlinks_without_following` — host targets asserted untouched). |
| Per-run isolation is structural | `runner.rs::StagingGuard`: run root created via `safe_create_worker_dir_all` + `0700`, never mounted; `compile_dirs()`/`run_dirs(pos)`/`eval_dirs(pos)`/`gen_dirs(seed)` hand out per-run `RunDirPair`s; `execute_subtask` mounts `dirs.host` (the run's OWN dir) at `/work` and the disk watchdog watches `dirs.container`; artifacts/sources cross between staging areas only via the guarded `PreparedSolution` payload. The compile container can no longer see any other run's staging. |
| TOCTOU reasoning holds | The only untrusted writer (a sandbox program) is confined to its own run dir; subtasks are sequential and `run_sandbox` removes the container before the next staging; `O_NOFOLLOW` makes the final-component race fail-closed regardless. The module-doc argument matches the code flow. |
| Author-alone vectors | Both pinned end-to-end under a real sandbox (`tests/symlink_staging.rs`: malicious reference solution via the validation pipeline; malicious generator via the generation pipeline; plus the cross-position attack from subtask *i* against *i+1*). |
| Mode scheme is self-consistent for uid-1000 workers | `prepare_run_dir`/`ensure_dir_recursive` attempt `chown(1000:1000)` on every dir creation: success → tight modes (0700 run dirs / 0755 nested), failure → documented 0777 fallback. Production worker is uid 1000/gid 1000 (verified in the built image: `uid=1000(prepass) gid=1000(prepass)`), so chown-to-self succeeds without capabilities and the TIGHT path is the production path. Host-run dev falls back coherently. |

### H1 closure (R-phase 2 — working tree)

| Claim | Evidence |
|---|---|
| Socket on `socket-proxy` ONLY | `docker compose -f deploy/docker-compose.yml config` (rendered): the only service with a `docker.sock`-source volume is `socket-proxy` — the same check CI's guard (a) runs; worker volumes are `staging` + `sources` (named) only. Dev compose (repo root) mounts no socket either. |
| Worker is non-root, no socket | Built `prepass-worker:latest`: `Config.User=prepass`, `id` → `uid=1000 gid=1000`; `/data`, `/data/staging`, `/data/sources` all `1000:1000`; docker CLI 27.5.1 present. Rendered config: `read_only: true`, `tmpfs: [/tmp]`, `cap_drop: [ALL]`, `security_opt: [no-new-privileges:true]`, cpu/mem/pids limits, log rotation, `depends_on: socket-proxy (service_healthy)`. |
| `read_only` + tmpfs feasibility | Kernel/runtime check: Docker mounts `tmpfs: [/tmp]` as `drwxrwxrwt` (1777) — verified uid-1000-writable in a live container. Heartbeat (`WORKER_HEARTBEAT_FILE=/tmp/...`) and `DOCKER_CONFIG=/tmp/.docker` + `HOME=/tmp` therefore work under `read_only: true`; healthcheck script reads only /tmp. No other worker writes outside /tmp + the two named volumes. |
| The worker's whole CLI surface fits the ACL | Worker docker-CLI usage (grep-verified): `run` (create+start, implicit pull), `wait`, `kill`, `rm -f`, `inspect`, `volume inspect`, `info` → POST/DELETE/GET under CONTAINERS + IMAGES + VOLUMES + INFO + PING/VERSION. Live end-to-end with the REAL CLI (27.5.1, version-negotiating against daemon 29.8.2/API 1.56) through a test proxy with the exact rendered compose env: `info`, `ps`, `run -d` → `wait` → `rm -f` all succeeded (LIFECYCLE-OK), plus raw-API create/start/kill/wait(137)/rm — 201/204/204/`{"StatusCode":137}`/204. |
| ACL grants/denies behave as documented | Live probes (test proxy = the built `prepass-socket-proxy:latest` + the rendered env + the real socket): allowed → `/_ping`, `/version`, `/info`, `/containers/json`, `/images/json`, `/volumes` all 200 (versioned + unversioned paths); denied → `networks`, `system/df`, `secrets`, `events`, `swarm`, `configs`, `plugins`, `nodes`, `tasks`, `distribution`, `auth` all 403, and POST `build`/`swarm/init`/`commit` all 403. The catch-all's `POST=1` correctly gates ALL non-GET methods (rm's DELETE verified 204). |
| **EXEC-inert claim (the load-bearing one)** | Verified live: `POST /containers/{id}/exec` CREATE succeeds through the CONTAINERS prefix (201, exec id returned), but `POST /exec/{id}/start` → **403** (EXEC=0), both direct AND via the `/containers/../exec/...` traversal. A created exec instance can never be started — SECURITY.md §1/§7.1's claim is true against the real daemon. |
| Prefix-ACL path tricks | `GET /v1.56/containers/../system/df` (with `--path-as-is`): the proxy matches the CONTAINERS prefix and forwards, but the daemon answers **301 → cleaned path**, and following the redirect re-enters the ACL fresh → **403** (every hop is ACL-checked; no bypass). Single-encoded `%73ystem` → url_dec'd → matches `/system` → SYSTEM=0 → 403. Double-encoded `%2573ystem` → 403. `system%2Fdf` → 403 (proxy's url_dec matches the daemon's own decoding). Case trick `/CONTAINERS/json` → proxy allows (regex `-i`), daemon 404s (case-sensitive routes) — over-permissive but harmless. `containers..%2f...` → 404. No ACL bypass found. |
| HTTP request smuggling | CL.TE and TE.CL probes (ambiguous Content-Length + Transfer-Encoding, smuggled second request targeting denied `/networks`): **rejected 400 by haproxy itself** — ambiguous requests are never forwarded, so the daemon is never desynchronized. Independently, the impact ceiling is capped anyway: a compromised worker already has everything a smuggled request could add under the accepted CONTAINERS risk (§6). |
| Vendored template = upstream + documented diff | `diff` of `docker/socket-proxy-haproxy.cfg.template` against freshly-fetched upstream master: byte-identical EXCEPT the 7-line attribution header and the two documented lines (`timeout client/server 10m → 2h`). No ACL-rule drift. The 2h timeouts cover the `docker wait` long-poll (subtask limits up to 1 h = MAX_TIME_MS + kill grace); side effects bounded: single internal client, `maxconn 3000/4000`, `timeout http-keep-alive 10s` still reaps idle conns. The `docker-events` backend's `timeout server 0` is upstream and unreachable (EVENTS=0 → `/events` 403, verified). |
| Base image + build chain | `tecnativa/docker-socket-proxy:lts@sha256:fd2294…` resolves (verified via `docker manifest inspect`) to a multi-arch OCI index; pulled and inspected: `Entrypoint=docker-entrypoint.sh`, `Cmd=haproxy -f /tmp/haproxy.cfg`, `User=root`, haproxy 3.4.9-alpine, image-default `EVENTS=1` (compose's explicit `EVENTS: "0"` correctly overrides it — the CI pin comment is accurate). The entrypoint seds `${BIND_CONFIG}` into `/tmp/haproxy.cfg` at start, so the Dockerfile's `COPY` of the vendored template over the base's IS the effective config — confirmed in the built `prepass-socket-proxy:latest` (template there carries the 2h timeouts). Healthcheck's `wget` exists (busybox 1.38 in the base). |
| Worker hardening + limits | Rendered config verified: worker `read_only/tmpfs/cap_drop/security_opt/limits/log-rotation` all present; socket-proxy likewise (cap_drop ALL, no-new-privileges, 1 cpu/256m/128 pids, log rotation) with NO published ports (reachable only from the internal network). No service has `privileged`, `pid: host`, `network_mode: host`, `cap_add`, or `devices` (rendered-config check — relevant to R2-NEW-1). |
| Volume ownership/seeding | Fresh named volumes seed from the images: worker image `chown -R 1000:1000 /data` (verified in the built image); api image has been uid 1000 since phase 8 (`docker/api.Dockerfile`: `useradd --uid 1000`, `/data/sources` chowned) — so `prepass-sources` needs no upgrade action (observed `1000:1000` with real `submissions/` content during the review, before the daemon state changed — see §7 notes). `docker volume inspect` (the staging-mountpoint resolution the worker relies on) verified working through the proxy. |
| Fail-fast on unreachable proxy | `queue.rs::probe_docker` (`docker info`) fails startup fast; compose gates the worker on `socket-proxy: service_healthy`; `restart: unless-stopped` retries. Mid-run proxy loss → docker CLI errors → transient classification → retries → submissions fail with a reason. §7.1's "proxy down = no judging, loudly" holds. |
| CI boundary guard correctness | Ran the guard's own jq logic against the real rendered config: (a) socket-mount check passes and would fail on any second service; (b) the ACL env key-set + value pin is exact (sorted-keys equality catches drift in BOTH directions — a removed or added flag fails). `docker compose config` renders cleanly (this review used it repeatedly). |
| CHANGELOG/DEPLOY upgrade note substance | The root-owned-`prepass-staging` problem is real (old worker ran as root — no `USER` in the pre-R2 worker.Dockerfile) and the volume name is correct (compose pins `name: prepass-staging`). Staging is genuinely ephemeral scratch (per-run dirs; run root removed on `StagingGuard` drop) — `docker volume rm` loses nothing persistent. (Sharp edge on the exact command sequence: R2-NEW-3.) |

---

## 2. Findings

### R2-NEW-1 — CI boundary guard pins the ACL *env* but not the ACL *rules*, the worker hardening, or host-equivalence escapes (LOW — future-drift protection)

**Where:** `.github/workflows/ci.yml` — `compose` job, "Assert the D-011 socket
boundary" step.

**What's wrong:** the guard is correct as far as it goes (verified above), but
three boundary components would drift silently:

1. **The vendored haproxy template is unpinned.** CI pins the ACL *env* (the
   `env(X)` flags), and a template edit that merely flips an allow-rule's env
   reference can't widen the boundary while the env pin holds — but removing
   the catch-all `deny unless METH_GET || env(POST)` and/or the final
   `http-request deny` (or adding a `default_backend`-reachable rule) WOULD
   widen it with no env change, and CI wouldn't notice. Reverting the 2h
   timeouts (→ upstream 10m) is a functional regression (`docker wait` long
   polls >10m break) that CI also wouldn't notice. The only standing check on
   the template is a human procedure ("re-diff on any base bump" —
   SECURITY.md §11, socket-proxy.Dockerfile header).
2. **The worker hardening set is unpinned.** A future edit dropping
   `read_only`/`cap_drop`/`no-new-privileges`/`tmpfs`/limits from the worker
   service passes every CI check (the phase-2 AC demands the hardening set;
   nothing standing enforces it).
3. **Host-equivalence escapes the socket-mount check.** Guard (a) catches
   socket *mounts*; a future `privileged: true` (or `pid: host` /
   `network_mode: host`) on any service reopens host-equivalence without
   touching a volume. None is present today (verified), so this is
   future-proofing only.

**Why not higher:** the current state is verified correct on all three axes;
the most likely drift (env ACL changes, re-adding the socket to a service) IS
caught. This is regression protection for a freshly-built boundary, not a
present hole.

**Suggested fix:** extend the same jq step (cheap, no new tooling): (i) assert
the rendered worker keeps `read_only == true`, `cap_drop == ["ALL"]`,
`security_opt` contains `no-new-privileges:true`, `tmpfs` contains `/tmp`, and
resource limits exist; (ii) assert no rendered service has `privileged == true`
/ `pid == "host"` / `network_mode == "host"` / non-empty `cap_add`; (iii) pin
the template — either a `sha256sum` assertion on
`docker/socket-proxy-haproxy.cfg.template` with the documented-diff note, or a
CI step that re-fetches upstream and diffs (excluding the header + the two
timeout lines) so a base bump or a silent edit fails loudly.

**Blocking:** no. **→ fix queue** (single batch item; all three are one jq
block + at most one hash line).

### R2-NEW-2 — SECURITY.md describes IMAGES/VOLUMES as method-scoped ("pull/inspect", "inspect") while the ACL grants whole prefixes (LOW — doc precision)

**Where:** `docs/SECURITY.md` §1 trust-boundary paragraph ("images
(pull/inspect), volumes (inspect)") and §7.1 risk 1; the matching comments in
`deploy/docker-compose.yml` (the IMAGES/VOLUMES comments describe intent only).

**What's wrong:** the doc explicitly and honestly discloses that CONTAINERS is
prefix-wide ("the proxy's granularity limit"), which invites a reader to infer
the OTHER grants are finer than they are. They are not: the ACL rules are
method-agnostic path-prefix matches, so IMAGES=1 allows ANY method under
`/images` (including image DELETE and PUSH) and VOLUMES=1 allows ANY method
under `/volumes` (including volume CREATE/DELETE) — same for CONTAINERS.
(Verified: the rules carry no method conditions; only the catch-all gates
methods, and `POST=1` lets every non-GET through to the section rules.)

**Impact:** none beyond the already-accepted CONTAINERS ceiling (a compromised
worker that can delete images/creates volumes can already create a privileged
container — strictly worse). The finding is that THIS doc is the security
model: a granularity disclosure that covers one of three prefix-wide grants
misrepresents the boundary's shape.

**Suggested fix:** one sentence in §1 + §7.1 extending the prefix-wide note to
all three ("CONTAINERS, IMAGES and VOLUMES are all prefix-wide, method-agnostic
— the proxy's granularity limit; the worker only ever USES the lifecycle/pull/
inspect subset"), mirroring the compose comment's honesty. Optionally mirror in
the compose comments.

**Blocking:** no. **→ fix queue** (docs-only).

### R2-NEW-3 — Upgrade note's `docker volume rm prepass-staging` fails verbatim on a live stack (LOW — operational doc sharp edge)

**Where:** `docs/DEPLOY.md` §4 upgrade note + §9 pointer; `CHANGELOG.md`
[Unreleased] upgrade note.

**What's wrong:** the most common upgrade scenario is a RUNNING ≤ 0.2.x stack
(the note targets exactly that migration). `docker volume rm prepass-staging`
on a running stack fails — "volume is in use" — because the old worker/api
still hold the volume. The note (§4) says only "remove it before the first
`make deploy-up` of this version" and (§9) "one `docker volume rm`, then the
commands above" — neither mentions stopping the stack first. The failure is
loud and recoverable (not silent), but an operator following the docs verbatim
hits a dead end at the one step that matters.

**Suggested fix:** make the sequence explicit in §4/§9/CHANGELOG:
`make deploy-down` → `docker volume rm prepass-staging` → `make deploy-up`
(and note the sources volume still needs nothing).

**Blocking:** no. **→ fix queue** (docs-only).

---

## 3. What a compromised uid-1000 worker can STILL do (post-R2, honest inventory)

For the record (feeds the §7.1 re-assessment in §6):

- **Via the proxy:** the full container lifecycle — create/start/kill/rm/
  inspect/wait/attach/logs/cp (CONTAINERS prefix-wide), image pull/delete
  (IMAGES prefix-wide), volume create/delete/inspect (VOLUMES prefix-wide),
  info. A privileged container mounting `/` = host compromise. **This is the
  accepted, documented, inherent ceiling** (socket-driven judges; D-011).
- **Direct (unchanged by R-phase 2, inherent to the role):** read/write the
  `staging` + `sources` named volumes (all users' submitted source + staged
  inputs/outputs/captures); reach Postgres + Redis with its own credentials on
  the shared `internal` network (single-segment network — a segmentation pass
  is a future design item, not this wave's scope; unchanged from pre-R2).
- **Cannot:** reach the host filesystem outside the two volumes (read_only
  rootfs, tmpfs /tmp, no host mounts, no socket); reach the daemon except
  through the ACL (no direct socket path); escalate in-container (non-root,
  cap_drop ALL, no-new-privileges); start an exec instance (verified 403);
  touch any denied API section (build/commit/swarm/secrets/networks/plugins/
  system/auth/... — verified 403, traversal-inclusive).

---

## 4. SECURITY.md / DEPLOY.md / CHANGELOG claim audit (line-for-line)

Checked every R-phase 1–2 doc change against code + live behavior:

- §1 trust boundary ("worker does not hold the socket", "non-root uid 1000 +
  full hardening set", "build/commit/swarm/... stay denied") — **true**
  (rendered config + image inspection + live 403 probes). Only imprecision:
  R2-NEW-2 (IMAGES/VOLUMES granularity).
- §1 "EXEC=0 keeps exec inert: a created exec can never be started" —
  **true, verified live** (create 201, start 403, traversal-inclusive).
- §1.2 write-side inventory + TOCTOU reasoning — **matches the code** (the
  phase-1 review's completeness enumeration re-spot-checked: every mutating
  call in the worker routes through safepath or is out-of-staging by
  construction).
- §2 filesystem row (per-run bind mount, run root never mounted) — **true**
  (`build_run_args` mounts `params.staging_dir` = the run's own dir;
  `StagingGuard` root never appears in any `-v`).
- §6 watchdog + M-NEW-1 worst-case note — **true and honest** (per-run cap;
  per-job total unbounded; note says "known, queued as M-NEW-1" — accurate).
- §7.1 revised risk 1 — **honest** (§6 below re-assesses it).
- §11 operator checklist socket-proxy item — **true** (no published ports —
  rendered `ports: null`; re-diff procedure documented; note the standing
  enforcement of the re-diff is manual — R2-NEW-1(iii) would make it CI-
  enforceable).
- DEPLOY.md §1/§2/§4/§5/§9 + CHANGELOG — topology description **true**;
  upgrade-note substance **true** (volume name correct — compose pins
  `name: prepass-staging`; staging ephemeral; sources no-action correct given
  api uid 1000 since phase 8); sharp edge → R2-NEW-3.
- Compose inline comments (the "audit-critical" env block, the EXEC note, the
  read_only-deliberate note on socket-proxy, the gid-1000 chown rationale) —
  all **accurate** against the code/kernel behavior verified here (tmpfs 1777;
  chown-to-self unprivileged; haproxy root-in-container necessity).

---

## 5. Phase-1 follow-ups — current state (re-assessed, not re-reported)

| ID | Status now | Assessment |
|---|---|---|
| **M-NEW-1** (per-job disk cap) | **Still valid — open, queued.** | R-phase 2 did not touch it: the watchdog still polls each run's own dir (`apply_hardening(..., &dirs.container)`), finished run dirs still persist until `StagingGuard` drop, no job-wide total exists. SECURITY.md §6 carries the worst-case note ("known, queued as M-NEW-1") — accurate. The uid-1000/read_only worker changes nothing here (staging is a named volume). Availability vector stands; fix = post-read-back cleanup or job-wide budget. |
| **L-NEW-2** (chown comment) | **Still valid — open, queued.** | R-phase 2 edited `safepath.rs` module docs (uid-1000 wording) but NOT the `chown_sandbox` doc comment (now `safepath.rs:111-113`): it still claims "`chown(2)` does NOT follow symlinks (the link itself is retargeted)" — backwards (chown follows/retargets the target; `lchown` doesn't), and the code still calls `libc::chown`, not `lchown`. No current failure mode (both call sites chown freshly created real dirs; the guards make symlinked points impossible under the threat model) — severity unchanged at L. The R-phase 2 gid-1000 work makes the comment's *surrounding* reasoning more load-bearing, which is exactly why the wrong safety argument should be fixed (switch to `lchown` or correct the comment). |
| **L-NEW-4** (heartbeat write) | **Still valid — open, queued (triage unchanged).** | `queue.rs:1110` is still an unguarded `std::fs::write`. Production exposure actually SHRANK in R-phase 2: the heartbeat now lives on the worker container's private tmpfs `/tmp` (1777, sticky — verified), the worker is non-root + read_only, so planting a link there requires already being inside the container. The host-run dev path (multi-user host `/tmp/prepass-worker-heartbeat`) is unchanged — the original finding's scenario still stands there. Triage (fix-now vs won't-fix) remains with the user; cheap fix either way (`O_NOFOLLOW`/guarded write). |

---

## 6. Residual-risk re-assessment (SECURITY.md §7, post-D-011)

**Is risk 1's revision honest? Yes.** It claims: full-API exposure removed
(verified — socket on proxy only, worker non-root, no socket); what remains is
the container lifecycle via prefix-wide CONTAINERS incl. the privileged-
container host compromise (verified live — and known/accepted as inherent to
socket-driven judges, per D-011 + the task brief); EXEC inert (verified); the
proxy as a new failure mode + attack surface with the stated mitigations (all
verified: ACL-scoped, no published ports, hardened, template re-diff note).
The "fail-fasts / loudly" claim holds (startup probe + depends_on healthy +
restart policy + per-job failure with reason).

**What is genuinely left (honest list, for the record):**

1. CONTAINERS/IMAGES/VOLUMES prefix-wide → a compromised worker can create a
   privileged container mounting `/` → host root. **Accepted, inherent,
   documented** (D-011; escalation path = dedicated judge host, Option B).
   D-001/D-002 items untouched (not re-litigated).
2. The proxy is a new availability single-point (worker fail-fasts; compose
   gates on its health) and a new attack surface bounded by the ACL env + the
   vendored template. Both documented; template enforcement is manual today
   (R2-NEW-1 would make it standing).
3. The proxy container runs haproxy as root (upstream design — it must read
   the socket); mitigations cap_drop ALL + no-new-privileges + minimal alpine
   base; a proxy compromise yields daemon access WITHIN the ACL scope, i.e. no
   ceiling beyond risk 1. Documented in the compose comment.
4. Worker holds DB + Redis credentials on a single shared `internal` network
   (unchanged from pre-R2; inherent to its role; segmentation is a future
   design item — out of this wave's scope).
5. Everything §7 already listed (runc 0-days, seccomp fallback, watchdog
   burst, timing side channels, exit-137 heuristic, gVisor gaps, supply
   chain) — unchanged by R-phases 1–2.

**Nothing in the re-assessment changes the accepted-risk set; nothing new
rises above L.**

---

## 7. Notes for the workflow agent (observations — you own the tracker/commits)

1. **M3 queue-row nuance:** PROGRESS says "M3 fixed doc-side (`cbb1933`:
   hex)", but `cbb1933` touched only DEPLOY.md — the `deploy/.env.example`
   hex guidance is in THIS uncommitted tree (verified: `cbb1933` is not in
   `git log -- deploy/.env.example`). The change is an improvement (completes
   M3), but it is technically outside the plan's R-phase 2 scope (the plan
   lists M3 as already-fixed/out-of-scope). Decide at RECORD time: fold it in
   with a note in the commit message, or split it into its own `docs:`/`fix:`
   commit — and correct the queue row's attribution either way.
2. **Concurrent daemon activity during this review:** the dev machine's Docker
   state moved while the review ran — `prepass-staging`/`prepass-sources`
   volumes were observed `1000:1000` (staging empty, sources with
   `submissions/`) at ~19:08, then REMOVED by ~19:10 (no containers running at
   review end; only the legacy `prepass_pgdata`/`prepass_redisdata` remain).
   Presumably concurrent workflow activity — but re-verify the stack state
   before running the phase-2 AC (`make deploy-up` + one real submission to a
   terminal verdict), and note the fresh-volumes path will exercise the
   uid-1000 seeding this review verified statically.
3. **Scope of this review vs the diff:** `git diff 3a90efc` also contains
   docs-only commits between the phases (skill splits, tracker hash records) —
   reviewed as out of security scope; everything in the R-phase 1 commit and
   the R-phase 2 working tree was reviewed.
4. **Gates not re-run here (by instruction — yours to run):** `make check`,
   `make test-judging`, the `deploy-up` + real-submission AC, and the
   standing CI. This review's verification was read-only + ephemeral test
   containers (all torn down: `r2-proxy`, `r2-acl-test` network, test
   containers removed).
5. **Could NOT verify from here:** behavior on the actual production target
   (Linux host, stock Docker ≥ 24 — all live tests ran on OrbStack/macOS; the
   ACL logic is haproxy-side and daemon-agnostic, tmpfs 1777 is kernel-side —
   both portable, but the AC's Linux bring-up is the real proof); the digest's
   provenance as an official Tecnativa build (the digest resolves to the
   expected multi-arch base — haproxy 3.4.9-alpine + entrypoint + template —
   but unsigned); the phase-2 commit itself (doesn't exist yet).

---

## Appendix — verification evidence (commands + results, 2026-12-11)

- Template diff: `diff <(curl upstream master haproxy.cfg.template)
  docker/socket-proxy-haproxy.cfg.template` → only the 7-line header +
  `timeout client/server 10m→2h`.
- Digest: `docker manifest inspect tecnativa/docker-socket-proxy:lts@sha256:fd2294…`
  → OCI index (multi-arch); pulled + `docker image inspect` →
  Entrypoint=`docker-entrypoint.sh`, Cmd=`haproxy -f /tmp/haproxy.cfg`,
  User=root, EVENTS=1 default (compose overrides to 0), haproxy 3.4.9.
- Built images: `prepass-worker:latest` → User=prepass, uid/gid 1000, /data
  1000:1000; `prepass-socket-proxy:latest` → vendored template present (2h
  timeouts at lines 28–29).
- Rendered config (`docker compose -f deploy/docker-compose.yml config
  --format json`): socket only on socket-proxy; worker read_only/tmpfs/
  cap_drop/security_opt/limits/depends_on(healthy) present; no ports on the
  proxy; no privileged/pid-host/network-host/cap_add/devices anywhere.
- Live ACL suite (test proxy with the rendered env + real socket, daemon
  29.8.2 / API 1.56): allowed 200s (ping/version/info/containers/images/
  volumes, versioned+unversioned); denied 403s (networks/system/df/secrets/
  events/swarm/configs/plugins/nodes/tasks/distribution/auth + POST build/
  swarm-init/commit); full lifecycle via raw API (create 201 → start 204 →
  kill 204 → wait 137 → rm 204) AND via the real CLI 27.5.1 (`info`, `ps`,
  `run -d`/`wait`/`rm -f` — LIFECYCLE-OK); exec create 201 vs exec start 403
  (direct + traversal); traversal `/containers/../system/df` → 301 →
  redirect-follow 403; encoding/case tricks all neutral (403/404, no bypass);
  CL.TE + TE.CL smuggling probes → 400 at haproxy.
- tmpfs: `docker run --tmpfs /tmp --user 1000:1000 …` → `drwxrwxrwt`,
  uid-1000-writable (the `read_only` + heartbeat + DOCKER_CONFIG path works).
- Code re-read: `safepath.rs` (full), `runner.rs` StagingGuard/execute_subtask/
  apply_hardening, `docker.rs` build_run_args/watchdog, `seccomp.rs`,
  `compile.rs`/`generation.rs`/`check.rs` diffs, `queue.rs` probe/heartbeat,
  `staging.rs`, healthcheck script, `api.Dockerfile`, both Dockerfiles,
  compose (full), CI compose job, SECURITY.md (full), DEPLOY.md/CHANGELOG
  diffs, PROGRESS fix queue.