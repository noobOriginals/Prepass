# Prepass — Self-hosted deployment

This guide covers deploying Prepass to a fresh self-hosted VM (single-node,
Docker Compose). It is written for a single Docker host — the sandbox does not
support remote daemons.

**New here?** [§3 First deployment](#3-first-deployment) walks you through a
complete first deploy end to end in seven steps: configure → start → verify →
first admin → optional starter content → smoke test. Everything from §4 on is
reference material and day-2 operations — consult it when you need it, not
before.

## Contents

1. [What you get](#1-what-you-get)
2. [Prerequisites](#2-prerequisites)
3. [First deployment](#3-first-deployment) — **start here**
4. [Configuration](#4-configuration)
5. [Sandbox image pinning](#5-sandbox-image-pinning)
6. [Health checks & graceful degradation](#6-health-checks--graceful-degradation)
7. [Verifying the deployment](#7-verifying-the-deployment)
8. [Backups & restore](#8-backups--restore)
9. [Going public: reverse proxy](#9-going-public-reverse-proxy)
10. [Rotating the JWT secret](#10-rotating-the-jwt-secret)
11. [Resource planning](#11-resource-planning)
12. [Upgrade & rollback](#12-upgrade--rollback)
13. [Operations cheat sheet](#13-operations-cheat-sheet)

## 1. What you get

| Service | Role |
|---|---|
| `postgres` | Metadata store (users, statements, submissions, results). Named volume. |
| `redis` | Judging queue (list). Named volume. |
| `api` | Rust+axum API — serves the JSON API **and** the built SvelteKit SPA at `/`. Published on `${WEB_PORT:-8080}` on `127.0.0.1` (loopback) by default. |
| `socket-proxy` | Scoped Docker API proxy (haproxy ACLs, `tecnativa/docker-socket-proxy`) — the ONE container holding `/var/run/docker.sock`; the worker's only path to the daemon (D-011). Internal network only, never published. |
| `worker` | Rust judge worker — claims jobs from the queue with `BLMOVE` (into a processing list), runs each subtask in a pinned sandbox container. Reaches the Docker daemon through the scoped `socket-proxy` (`DOCKER_HOST`) — no socket mount of its own; runs non-root (uid 1000), hardened. |
| `migrate` | One-shot SQL migrations (runs automatically before `api`/`worker` start). |

The frontend is **not** served by a separate container — the API serves the
built SPA, so the public origin is the API itself (one port, no gateway).

## 2. Prerequisites

- Linux host with Docker (≥ 24) and Docker Compose v2.
- The host's Docker socket (standard: `/var/run/docker.sock`) — mounted into
  the `socket-proxy` service ONLY; the worker never sees it (D-011). Keep the
  socket's default owner-only access.
- ~2 GB free disk for sandbox images (python / gcc / temurin / rust / golang) plus your data.
- 4 GB+ RAM recommended (sandbox limits are per-run, not host-sized).
- **x86_64 host**: the worker image ships a static **x86_64** Docker CLI. On
  arm64 (e.g. Apple Silicon VMs) download the matching CLI tgz or install it
  from the daemon's package manager (the note in `docker/worker.Dockerfile`
  marks the spot); the sandbox images themselves are multi-arch.

## 3. First deployment

The straight path, in order: **configure → start → verify → first admin →
(optional) starter content → smoke test.** On a fresh VM this takes about
15–30 minutes; most of it is the first image build.

The whole path in five commands — every one is explained in the steps below,
so don't run them blind (step 2 in particular):

```sh
git clone https://github.com/noobOriginals/Prepass.git && cd Prepass
cp deploy/.env.example deploy/.env
$EDITOR deploy/.env                                        # the two required secrets — step 2
make deploy-up                                             # build + start the whole stack
SEED_ADMIN_PASSWORD='<strong-password>' make deploy-seed   # the first admin
```

### Step 1 — Get the code

```sh
git clone https://github.com/noobOriginals/Prepass.git && cd Prepass
```

### Step 2 — Create the configuration

```sh
cp deploy/.env.example deploy/.env
$EDITOR deploy/.env
```

Two variables are **required**; everything else in the file has a working
default (the full reference is §4):

```sh
POSTGRES_PASSWORD=<generated>   # generate: openssl rand -hex 32
JWT_SECRET=<generated>          # generate: openssl rand -base64 48
```

- Use **hex** for `POSTGRES_PASSWORD`, not base64: compose interpolates it
  raw into the database connection string (no URL-encoding anywhere), and a
  base64 secret contains `/` roughly half the time — which breaks the
  connection string. That single character choice is ~50% of all first-deploy
  failures (§4 has the detail).
- `deploy/.env` is gitignored — never commit it. On a multi-user host keep it
  owner-only: `chmod 600 deploy/.env`.

### Step 3 — Start the stack

```sh
make deploy-up
```

What this does, in order: builds the production images (api = frontend
build + Rust binaries; worker = Rust binary + static docker CLI; socket-proxy
= the pinned Tecnativa base + the vendored ACL template), applies all
SQL migrations (the one-shot `migrate` service), then starts `postgres`,
`redis`, `api` and `worker`. The first build takes a few minutes; later runs
reuse cached layers. If anything looks wrong, the logs are the first stop:
`make deploy-logs`. (To re-run the migrations manually later:
`make deploy-migrate`.)

No-make equivalent: `docker compose -f deploy/docker-compose.yml up -d --build`.

### Step 4 — Verify it is up

```sh
docker compose -f deploy/docker-compose.yml ps
curl -fsS http://127.0.0.1:8080/health/ready
```

`ps` should show `postgres` and `redis` healthy, `migrate` exited (0 — it
already ran), `api` healthy (it may say "starting" for up to ~30 s after a
fresh start) and `worker` running. The `curl` must return:

```json
{"status":"ok","checks":{"database":"ok","redis":"ok"}}
```

Then open the app. The API serves the web UI at `/` — but only on the VM's
loopback interface, by design:

- **On the VM itself:** open <http://127.0.0.1:8080/>.
- **From your own machine:** tunnel it — `ssh -L 8080:127.0.0.1:8080 <user>@<vm>`
  — then open <http://127.0.0.1:8080/>.

To make the site reachable from the internet (TLS, a real domain) put a
reverse proxy in front — §9. Do **not** expose the API directly without one.

### Step 5 — Create the first admin

```sh
SEED_ADMIN_PASSWORD='<strong-password>' make deploy-seed
# optionally pick the email too (defaults to admin@prepass.local):
SEED_ADMIN_EMAIL='you@example.com' SEED_ADMIN_PASSWORD='<strong-password>' make deploy-seed
```

Sign in at `/login` with that email + password. This account is the instance
admin — user management, rate limits, the curation inbox (`/admin`).

How it works and what to watch:

- `make deploy-seed` runs the `seed` binary as a one-shot container on the
  production network against the **deployed** Postgres — the same image, same
  `DATABASE_URL` as the api service. It refuses to run without
  `SEED_ADMIN_PASSWORD` (production fail-fast guard).
- **It overwrites any existing admin's password** — so run it once, on your
  fresh stack, and keep the password strong. If you suspect the deployed
  database is not the fresh one you think (e.g. a dev stack is also running
  on this host), check first:
  `docker compose -f deploy/docker-compose.yml exec postgres psql -U prepass -d prepass -c "SELECT count(*) FROM users"`
  — a count above 0 on a "fresh" deploy means something already seeded it.
- Change the seed password after your first sign-in (account settings); the
  change invalidates every outstanding session, which is the point.
- Do **not** seed from the host with `cargo run ... --bin seed`: the
  production Postgres does not publish a host port (loopback-only design —
  the API is the only exposed service), so `127.0.0.1:5432` on the host is
  nothing (or worse, the *dev* stack's database, if you have both running).
  Host-side seeding against the deployed database is not supported — use
  `make deploy-seed`.

### Step 6 (optional, recommended) — Seed starter content

A fresh deploy is an empty site. The content seed makes it **feel complete**
the moment you open it: eight published starter statements covering every
comparison mode (exact, numeric tolerance, unordered lines, file diff, custom
evaluator), both I/O modes (stdin + files) and all six supported languages —
each with an example + hidden subtasks, a verified reference solution, tags
and a difficulty — plus the official **"Starter pack"** collection (public,
admin-owned) linking them in learning order:

```sh
make deploy-seed-content
# optionally point it at a non-default admin email (same variable as deploy-seed):
SEED_ADMIN_EMAIL='you@example.com' make deploy-seed-content
```

Requirements + behavior:

- **Run step 5 first** — the content is authored by the seeded admin (looked
  up by `SEED_ADMIN_EMAIL`, default `admin@prepass.local`). Without that user
  the seed refuses with a clear error (never a fallback author).
- **Idempotent by slug (skip-if-exists)** — re-running never duplicates and
  never overwrites: statements whose slug already exists are left alone (so
  owner edits to seeded content survive a re-seed), the collection is reused
  and its items topped up without duplication. Safe to re-run after an
  upgrade that adds new statements.
- The statements publish **curated + approved** (admin content ships
  curator-verified) and pass the same authoring validation + quality lint the
  publish gate runs; their reference solutions were verified against the
  judge's exact pinned toolchains.
- Same execution shape as step 5: a one-shot container on the production
  network against the deployed Postgres — do NOT run it from the host against
  the deployed database (see the step-5 warning).

### Step 7 (recommended) — Smoke-test the deployment

```sh
make smoke
```

Exercises the full loop against the deployed stack — register → create
statement → publish → upload a trivial solution → judge → results must reach
100%. The first run pulls the pinned Python sandbox image on demand, so give
it a minute. What the run leaves behind (a test user + statement, no
cleanup): §7.

### Done — the checklist

- [ ] `curl -fsS http://127.0.0.1:8080/health/ready` returns `"status":"ok"`.
- [ ] You can sign in at `/login` with the step-5 admin.
- [ ] (If you seeded content) the starter statements show under `/statements`.
- [ ] `make smoke` passes.
- [ ] The seed admin password was changed after first sign-in.

### Where next

| You want to… | Go to |
|---|---|
| understand/tune every setting | §4 Configuration |
| make the site public (TLS + proxy) | §9 Going public |
| verify like CI does (browser suite) | §7 Verifying the deployment |
| set up backups before real use | §8 Backups & restore |
| plan host sizing | §11 Resource planning |
| upgrade later | §12 Upgrade & rollback |
| day-2 commands at a glance | §13 Operations cheat sheet |

## 4. Configuration

All config is env-based — see `deploy/.env.example` for the full annotated list.
Key decisions:

| Variable | What it does |
|---|---|
| `POSTGRES_PASSWORD` / `JWT_SECRET` | **Required.** Database password + JWT signing secret. Generate with `openssl rand -hex 32` (password) / `openssl rand -base64 48` (JWT secret). The password is interpolated raw into `DATABASE_URL` (no URL-encoding anywhere), so it must stay URL-safe — a base64 password contains `/` roughly half the time and makes the stack fail to parse its connection string. `JWT_SECRET` is not a URL component; base64 is fine there. |
| `WEB_PORT` | Loopback port the API is published on (default 8080). |
| `ENVIRONMENT=production` | Set by the compose file. Turns on fail-fast guards: weak/default JWT secrets abort startup. |
| `STAGING_VOLUME` | `prepass-staging` (compose-managed). The host mountpoint is resolved via `docker volume inspect` — no host path is baked into the image or compose file. |
| `STORAGE_DRIVER` | Storage driver (Phase 16). Only `local` is implemented — any other value fails fast at startup ("S3-compatible driver is planned"). The abstraction (`packages/prepass-storage`: `trait Storage` + `LocalDriver`) is in place for the future S3-compatible driver. |
| `STORAGE_DIR` | `/data/sources` (shared volume `prepass-sources`) — upload storage. |
| `SANDBOX_IMAGE_*` | Digest-pinned sandbox images. See §5. |
| `HARNESS_MEMORY_MAX_MB` | Ceiling for per-subtask memory limits (default 2048). Authors cannot exceed it. |
| `MAX_UPLOAD_BYTES` | Upload cap (default 262144). |
| `JUDGE_COMPILE_TIME_LIMIT_MS` / `JUDGE_EVALUATOR_TIME_LIMIT_MS` | Compile + evaluator budgets. |
| `JUDGE_GENERATOR_TIME_LIMIT_MS` | Budget (ms) for the Phase 23 generator pipeline runs — the per-seed generator run, the expected-output reference runs and the stress re-judge (default 10000). |
| `WORKER_CONCURRENCY` | Concurrent jobs per worker (default 1 — sequential). Jobs are fully isolated; see §6.1. |
| `JUDGE_KILL_GRACE_MS` | Hard-kill grace (ms) past the subtask time limit (default 1000). TLE classification uses the measured in-container program time; this is the host-side backstop. |
| `JUDGE_MAX_ATTEMPTS` | Max processing attempts per job (default 3). Transient failures requeue (attempt+1) until exhausted, then fail with a reason naming the attempts. |
| `REDIS_QUEUE` | Job queue key. Must match across api/worker (default `prepass:judge`). The worker's processing list derives from it (`<key>:processing`) — keep it identical across workers. |
| `JWT_ACCESS_TTL_SECS` | Access-token lifetime (default 86400 = 24h). Sessions are revocable regardless of TTL: `users.auth_version` invalidates every outstanding token when a password changes (self-service or admin reset). Roles are re-read from the DB per request — role changes take effect immediately, without waiting for expiry. |
| `REGISTER_THROTTLE_MAX` / `REGISTER_THROTTLE_WINDOW_SECS` | Registration throttle: max register attempts per email per window (defaults 5 / 3600). Mirrors the login throttle; invalid payloads are rejected before the throttle, so they consume no budget. |

### Security headers & CSP

Every response (API, SPA, assets) carries conservative security headers:
`nosniff`, `DENY` frame options, referrer policy, permissions policy, COOP,
and a `Content-Security-Policy`.

The CSP's `script-src` is **hash-based** when the API serves a built SPA: at
startup, every inline `<script>` in `STATIC_DIR/index.html` (the theme
bootstrap + the SvelteKit boot script — two scripts as of Phase 13) is hashed
and served as `script-src 'self' 'sha256-…' …` — `'unsafe-inline'` is dropped.
Hashes cover the entity-decoded script text (the decoder handles the five
common named entities plus numeric references — everything the current inline
scripts could contain). Per the HTML spec `<script>` is a raw-text element —
browsers do **not** decode character references inside it — and the current
inline scripts (the machine-generated boot script, the hand-written but
entity-free theme bootstrap) contain none, so for every script that ships the
decoded text is byte-identical to the raw text. Rebuild the frontend and
restart the API after any change to the built app; the hashes are recomputed
at startup.

Fallback (deliberate, logged as a warning): when `STATIC_DIR` is unset,
`index.html` is missing/unreadable, or no inline script can be extracted, the
policy keeps `script-src 'self' 'unsafe-inline'` — a wrong CSP that bricks the
SPA boot is worse than the status quo. The startup log says plainly which mode
is active.

**Dev story:** `make dev-web` (the Vite dev server) is unaffected — the API's
CSP headers only apply to responses the API itself serves. In dev the
frontend comes from the Vite server (which proxies `/api` to the API); in
production the API serves the built SPA with the hashed CSP above.

**The ONE host-bound mount**: `/var/run/docker.sock`, mounted into
`socket-proxy` ONLY — the worker has no socket mount. The proxy (D-011
Option A) ACLs the Docker API down to what the worker needs (container
lifecycle, image pull/inspect, volume inspect, info; build/commit/swarm/
secrets/networks/plugins/system/auth and the rest stay denied — the grant
set is explicit in `deploy/docker-compose.yml`). The worker reaches the
daemon through it over the internal compose network (`DOCKER_HOST`), runs
**non-root** (uid 1000 — same convention as the api container and the
sandbox user), and carries the full hardening set: `cap_drop: ALL`,
`no-new-privileges`, `read_only` rootfs + tmpfs `/tmp`, resource limits,
log rotation. Run the host with the Docker socket's owner-only access
(default); never publish the proxy's 2375 beyond the internal network. Dev
never needs this mount.

**No host paths are mounted**: sources and staging live in named volumes
(`prepass-sources`, `prepass-staging`). Source storage is **local disk now; an
S3-compatible driver is planned** — the abstraction is in place (Phase 16: the
`packages/prepass-storage` crate — `trait Storage` + `LocalDriver`, keys kept
relative in the schema so a driver swap never migrates data). `STORAGE_DRIVER`
accepts only `local` until the S3 driver lands (fail-fast at startup
otherwise).

**Upgrade note — from ≤ 0.2.x to this version (socket proxy, D-011)**: the
worker container switched from root + raw socket to uid 1000 via the scoped
`socket-proxy`. Pre-existing deployments have a **root-owned**
`prepass-staging` volume (the old worker ran as root) — a uid-1000 worker
cannot write it, so remove it before the first `make deploy-up` of this
version:

```sh
docker volume rm prepass-staging   # ephemeral scratch — per-run dirs, nothing persistent
```

The `prepass-sources` volume needs NO action (uid-1000-owned since the api
container moved to uid 1000 in phase 8). Fresh deployments need nothing —
fresh named volumes are seeded with the image's uid-1000 ownership.

## 5. Sandbox image pinning

Sandbox images are pinned by digest in the worker defaults (`apps/worker/src/config.rs`),
the Makefile defaults, and `deploy/docker-compose.yml` env defaults. The current pins:

| Image | Digest (index) |
|---|---|
| `python:3.12-alpine` | `sha256:c5ba3deef00c7758561a0f03c26f44f10589263d40e732b8748e0d1f38f6dd89` |
| `gcc:14` | `sha256:23d8491750e365f14d8c923822163e5d2df7668df379d848ce4838adb621f65b` |
| `eclipse-temurin:21-jdk-alpine` | `sha256:c07bb82e004a166b5d3d63b84ad70e2e822f228505e2e0c0b8dfdc2890d22f13` |
| `rust:1-alpine` | `sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915` |
| `golang:1.25-alpine` | `sha256:1ae0735f00daffa3aaf1363a5184c0d2dc55c78e3db4ec70241cdac97bf84b59` |

C has no image of its own — it reuses the `gcc:14` pin (the same image
provides `g++` and `gcc`). Env overrides: `SANDBOX_IMAGE_PYTHON/_CPP/_JAVA/
_RUST/_GO` (worker config defaults in `apps/worker/src/config.rs`).

Postgres/Redis images are digest-pinned in the same file (`postgres:16-alpine`,
`redis:7-alpine`). The socket-proxy's base (`tecnativa/docker-socket-proxy:lts`)
is digest-pinned in `docker/socket-proxy.Dockerfile` — the proxy image itself
is built locally, like api/worker (the build vendors the ACL template with the
raised `docker wait` timeouts; re-diff it against upstream on any base bump).

**How to bump** (quarterly or when a base image changes for security reasons):

```sh
docker buildx imagetools inspect <tag>   # get Digest: sha256:...
```

Update the pins in `apps/worker/src/config.rs`, the `Makefile` defaults,
`deploy/docker-compose.yml`, `deploy/.env.example`, and `.env.example` — then
rebuild the images (`make deploy-up`). The index digest covers all
architectures (the daemon picks the matching per-arch manifest), so keep
index digests — not per-arch manifest digests — for multi-arch images.
**Go exception**: the staged `go.mod` (language registry,
`apps/worker/src/languages.rs`) carries a `go` directive pinned to the
image's toolchain major (currently `go 1.25` for `golang:1.25-alpine`) —
when bumping the Go image to a DIFFERENT major.minor, bump the directive in
the same change (the compile runs with `GOTOOLCHAIN=local`, so a directive
newer than the toolchain fails the compile instead of downloading one).

The sandbox stack (per run) is: `--network none`, `--read-only` rootfs,
`--cap-drop ALL`, `--security-opt no-new-privileges`, `--memory` +
`--memory-swap` equal (swap off), `--cpus 1`, `--pids-limit 256`,
`--tmpfs /tmp:rw,size=24m`, non-root `1000:1000`, `ulimit -f` output caps,
file/stdout caps in the worker. Image tags are NOT used at runtime.

### 5.1 Language pipeline notes (Phase 12)

The per-language pipeline (compile command, run command, source staging) is
data, not code: `apps/worker/src/languages.rs` (the registry). Operator-
visible consequences:

- **Rust** — `rustc -O <src> -o <binary>`: single file, stdlib-only, no
  Cargo, no registry/network access; `rustc` needs no writable HOME. The
  binary is static and runs directly.
- **C** — `gcc -O2 -std=c11`, same pinned `gcc:14` image as C++.
- **Go** — the worker stages a minimal `go.mod` (module name + go directive)
  next to the submitted source and runs `go build` with:
  - `GOPROXY=off`, `GOFLAGS=-mod=mod`, `GOTOOLCHAIN=local` — stdlib-only
    builds; a stray third-party import fails fast with a compiler error
    (no module fetching is possible under `--network none` anyway).
  - `CGO_ENABLED=0` — static binaries (the alpine image has no C toolchain;
    the binaries run fine on musl).
  - `GOCACHE`/`GOPATH`/`HOME`/`TMPDIR` redirected INSIDE the staging dir
    (`/work`) — the rootfs is read-only and the image defaults (`/root`)
    are not writable by the untrusted uid. Build caches therefore live in
    the per-submission staging dir and are deleted with the run.
  - The Go COMPILE phase carries a raised per-file cap (64 MiB instead of
    8 MiB — the compiler's intermediate package archives exceed 8 MiB);
    RUN containers keep the 8 MiB cap for every language.
  - **Disk footprint**: a cold-cache hello-world build peaks around ~64 MB
    of staging (build work dir + cache) — within the default 256 MB
    `SANDBOX_DISK_MAX_MB` watchdog cap, but programs importing large parts
    of the stdlib (e.g. `net/http`, `crypto/*`) use more; raise the cap if
    Go compiles ever fail with a staging-disk detail.

## 6. Health checks & graceful degradation

- `GET /health` — liveness (process up). Used by the API image's Dockerfile
  `HEALTHCHECK`.
- `GET /health/ready` — readiness: database reachable (Redis is reported, not
  gated). Used by the `api` service's compose healthcheck — the gate
  `deploy-up` effectively waits on.
- Worker liveness — the worker writes a heartbeat file (~1s); the worker
  image's `HEALTHCHECK` (`docker/healthcheck-worker.sh`) fails the container
  if the heartbeat is stale (>120s).
- **API stays up and browsable without Redis**: submissions 503 with a clear
  reason and the submission is marked `failed` with a reason (never stuck in `queued`).
- **Worker restart (Phase 11)**: jobs are claimed with `BLMOVE` into a
  processing list (`<REDIS_QUEUE>:processing`) and acked only when finished.
  On startup a worker drains that list: jobs with attempts left
  (`JUDGE_MAX_ATTEMPTS`, default 3) are requeued with `attempt+1`; exhausted
  ones are failed (submissions) / rejected (curation requests) with a reason
  naming the attempts. The Phase 8 in-flight reaper stays for work the queue
  cannot account for (e.g. a Redis data loss). Queued jobs are left alone and
  picked up by the next live worker. A job that arrives while the worker is
  down simply waits — it is NOT lost.

### 6.1 Horizontal scaling (multiple workers)

Any number of workers may consume the same queue — they claim jobs with
`BLMOVE` (atomic: a job is processed by exactly one worker under normal
operation) and the processing-list recovery above covers crashes.

- **Scale per host**: `WORKER_CONCURRENCY` (default 1) runs N jobs in
  parallel inside one worker — jobs are fully isolated (per-submission,
  per-attempt staging dirs). Size it against the host: each running job
  spawns one sandbox container with its own CPU/memory limits, and compiles
  are CPU-heavy. A reasonable start is ~1 per available core.
- **Scale across hosts/containers**: run more `worker` services (or
  processes) pointed at the same Redis + Postgres + staging volume. All
  workers must share the same `REDIS_QUEUE`.
- **Prefer graceful restarts**: `SIGTERM`/`SIGINT` stop claiming, finish and
  ack in-flight jobs (bounded by the worker's drain timeout — 30 s), then
  exit — nothing is left to recover. The compose file already raises the
  worker's `stop_grace_period` to 35 s (drain + margin) over Docker's 10 s
  default; raise it further if your typical job runs longer, or accept that
  a longer job gets SIGKILLed and recovered at the next startup (correct,
  but it burns an attempt).
- **After a crash**: the next worker startup recovers the processing list —
  orphans are requeued (attempt+1) until `JUDGE_MAX_ATTEMPTS`, then failed
  with a reason. No manual re-enqueue is needed.
- **The overlap window (be honest about it)**: if a NEW worker starts while
  an OLD one is still alive (e.g. `docker compose up -d --scale worker=2`
  without stopping the first, or a crashed-but-not-dead process), the new
  worker's startup recovery requeues the old worker's in-flight jobs — both
  workers then process the same submission. The outcome is a duplicate
  `judge_runs` row (last writer wins on the cached score); it is not
  corrupting, but it is wasted work. **Stop before you start** when scaling
  down/up a single-worker deploy, or accept duplicate judge runs when
  intentionally running multiple workers.
- **Timing under runsc (gVisor)**: the gVisor sentry interposes most
  syscalls, so in-container program times run slightly higher under `runsc`
  than under `runc` — the same program measures a bit slower on the gVisor
  tier. The Phase 11 in-container measurement (wrapper timestamps around the
  program exec) removes container-boot overhead from the budget on BOTH
  runtimes, and the kill-deadline grace (`JUDGE_KILL_GRACE_MS`) applies the
  same to both — but authors should still set `time_target_ms` with headroom
  when the deployment uses `runsc`. See also the TLE tolerance
  (`TLE_TOLERANCE_MS` in `apps/worker/src/runner.rs`): a program sleeping
  *exactly* at its limit is not TLE; clearly-beyond runs are.

## 7. Verifying the deployment

Two layers verify a deployment — the API-level smoke test (below) and the
browser-level E2E suite (§7.1). Run the smoke test before first use on a real
VM (and after any upgrade); the E2E suite adds full-UI regression coverage
(its own stack-lifecycle caveats apply — read §7.1 before running it on a
long-lived stack):

```sh
make deploy-up
make smoke
```

`scripts/smoke.sh` exercises register → create statement → publish → upload a
trivial solution → judge → results: must reach 100% with all verdicts correct.
It registers a fresh random user each run, so it is safe to re-run — but note
the run leaves its test user + statement on the stack (no cleanup; they carry
the plain `user` role and their own data only), so repeated runs accumulate
harmless junk on a long-lived deployment. `down -v` resets if you want a clean
slate.

CI (`.github/workflows/ci.yml`) runs the same test on the main branch
(`smoke` job) after build.

### 7.1 Browser E2E suite (Phase 15)

The smoke test drives the API directly; the E2E suite (`apps/e2e`,
Playwright/chromium) drives the **real UI** of the same production stack:

- **Golden path** — register → author (Python, stdin/exact, example + hidden
  subtasks + reference solution) → publish → submit a solution → results page
  polls to `scored` → aggregate 100% with correct per-subtask verdicts; plus
  the browse badge ("Not curator-verified"), statement-page markdown +
  example, and the results-page category badge + disclaimer.
- **Curation path** — author submits for curation → the worker's auto-check
  runs the reference solution → the seeded admin promotes the author to
  curator through `/admin` → the author approves in the curation inbox →
  the statement flips to **Curated** (browse + statement header).
- **UI verifications** — custom 404, 375px viewport (no horizontal scroll on
  landing/browse/statement/results + mobile-nav open/close/Escape), dark-mode
  persistence, the admin reset modal's focus trap, and browse-tab keyboard
  navigation (roving tabindex).

One command runs the whole lifecycle — throwaway `deploy/.env` (if missing),
`deploy-up`, health wait, admin seed, the suite, teardown:

```sh
make e2e            # local + CI use the same entry point
```

Details:

- **Seeded admin — read this before running `make e2e` on a long-lived
  stack.** The suite seeds a *dedicated* e2e admin
  (`e2e-admin@prepass.local`, throwaway password by default) so it never
  touches a "real" admin account. Both values are **public in this repo**, and
  teardown keeps the named volumes — so the e2e admin **persists on any stack
  where `make e2e` has run**, across restarts and `deploy-down`. Anyone who
  has read the repo knows those credentials — so `make e2e` now **refuses to
  seed the defaults**: it fails fast before any stack activity unless you opt
  in with `E2E_ALLOW_DEFAULT_ADMIN=1` (throwaway/CI stacks only), or override
  BOTH `E2E_ADMIN_EMAIL` and `E2E_ADMIN_PASSWORD` with private values (the
  specs read the same vars). On a stack with data you care about: either
  override, or reset the volumes (`down -v`) after the run. Never run
  `make e2e` against a production stack without one of the two.
- **Isolation** — every run registers its own users and creates
  run-unique statements/slugs; nothing shared is mutated. Re-runs are safe
  (the registration throttle is per-email, and every email is new).
- **Judging is real** — the worker judges through the Docker sandbox with the
  pinned images (pulled on demand on a cold host); polling budgets are
  generous accordingly. The browser itself installs to
  `apps/e2e/.playwright-browsers` (`make e2e-browser`, idempotent; the suite's
  config defaults `PLAYWRIGHT_BROWSERS_PATH` there — sandboxed dev machines
  can't write `~/.cache`).
- **Debugging** — failures leave traces/screenshots in
  `apps/e2e/test-results/` and an HTML report in `apps/e2e/playwright-report/`
  (`pnpm --dir apps/e2e report`). `E2E_KEEP_STACK=1 make e2e` leaves the stack
  running afterwards. Running `pnpm --dir apps/e2e test` directly works
  against an already-running stack (`make deploy-up` first; `E2E_BASE_URL`
  overrides the default `http://127.0.0.1:8080` — match `WEB_PORT`).
- **CI** — the `e2e` job (main branch + manual dispatch, mirroring `smoke`)
  installs chromium with `--with-deps`, renders the throwaway env, sets
  `E2E_ALLOW_DEFAULT_ADMIN=1` (the stack is throwaway — volumes are reset
  with `down -v`), runs `make e2e`, and resets the volumes (`down -v`).

## 8. Backups & restore

Phase 16 made backups a first-class operation. Two scripts, two make targets —
no host-bound paths anywhere (everything runs through compose + named volumes):

```sh
make backup DEST=./backups     # scripts/backup.sh — pg_dump + sources tar + manifest
make restore DEST=./backups    # scripts/restore.sh — explicit confirmation, never silent
make verify-backup-roundtrip   # scripts/verify-backup-roundtrip.sh — safe fidelity proof (§8.4)
```

`backups/` is gitignored — artifacts contain user data. DEST must be private:
`backup.sh` runs under `umask 077` and creates the dest dir `700` with every
artifact `600` (the dump holds Argon2 hashes, emails and handles; the sources
tar holds user code).

### 8.1 What a backup contains

`scripts/backup.sh [DEST]` (default `./backups`) writes three timestamped
artifacts per run:

| Artifact | Content |
|---|---|
| `prepass-dump-<UTC>.sql.gz` | `pg_dump` of the `prepass` database — run **inside** the compose postgres container (credentials from `deploy/.env`). A consistent snapshot: no downtime needed. |
| `prepass-sources-<UTC>.tar.gz` | tar of the **sources named volume** (`prepass-sources`), read through a throwaway container (`docker run --rm -v <volume>:/data:ro … tar`) — never a host path. |
| `prepass-manifest-<UTC>.txt` | versions (git commit, `pg_dump` version), per-table row counts, file count, sha256 + size of both artifacts. |

The postgres service is started automatically if it is not running. A dump or
tar that comes out empty aborts the run (partial artifacts are removed) — a
zero-byte "backup" never ships.

**Not backed up — Redis.** The judging queue (and its processing list) is
ephemeral work-state by design; see §8.3 for the operational consequence.

### 8.2 Cron example + retention

Daily off-peak backup (adjust the path + destination to your VM):

```cron
# /etc/cron.d/prepass-backup — daily 03:30 UTC
30 3 * * * root cd /opt/prepass && ./scripts/backup.sh /var/backups/prepass >> /var/log/prepass-backup.log 2>&1
```

Retention is your policy, not the script's — artifacts are plain files:

```sh
# keep 14 days in place…
find /var/backups/prepass -name 'prepass-*' -mtime +14 -delete
# …and copy them OFF the VM before pruning (a backup on the same disk as the
# data is not a backup). rsync/scp/rclone to object storage or another host.
```

Size guidance: the dump is metadata-only (small); the sources tar ≈ the
sources volume size (≤ 256 KiB per submission + directory overhead — see §11
for disk planning).

### 8.3 Restore — and the Redis consequence

`scripts/restore.sh [DEST] [--yes]` restores the **newest complete pair** in
DEST (dump + sources tar with the same stamp). It:

1. prints exactly what will be restored (manifest included) and **requires
   explicit confirmation** — type `prepass-prod`, or pass `--yes`
   (`make restore DEST=./backups YES=1`) for non-interactive use. It refuses
   to run silently, and warns loudly when the target is non-empty;
2. stops `api` + `worker` (no writes during the restore);
3. drops the `prepass` schema and replays the dump (`ON_ERROR_STOP`);
4. wipes the sources volume and untars the backup into it, re-chowned to the
   API's uid (1000) so future uploads keep working;
5. restarts `redis` + `api` + `worker` — redis is brought up explicitly
   because neither api nor worker declares `depends_on: redis` in compose (a
   restore from a fully-stopped stack would otherwise leave the worker
   crash-looping on the queue connection); the `migrate` service runs first,
   so a dump older than the running code is forward-migrated. For a full
   point-in-time rollback, redeploy the matching commit (§12).

**Redis queue state is ephemeral — read this before restoring.** The queue
(`prepass:judge` + its processing list) is deliberately not part of a backup.
The operational consequence of a data loss:

- jobs **queued** at backup/loss time are gone — the submissions that produced
  them stay `queued` in the restored database forever unless re-driven;
- jobs **in flight** are gone mid-run;
- after the restore, the worker's startup reaper fails submissions stuck in
  `compiling`/`running` with a reason (Phase 8/11 behavior) — affected users
  see a failed submission and **resubmit**. Scored history (Postgres) is
  intact.

There is no silent repair for the lost queue: it is work-state, not data. If
you restore into a stack that must re-judge old submissions, resubmit them
through the UI (or re-enqueue deliberately — not scripted here on purpose).

### 8.4 Round-trip verification (safe by design)

`make verify-backup-roundtrip` proves backup → restore fidelity **without
touching live data** — safe against a running stack, repeatable:

1. writes a marker file into the sources volume (removed on every exit path)
   and checksums one real `submissions/*/source.*` file when present;
2. runs the real `scripts/backup.sh` into a temp dir;
3. restores the dump into a **throwaway database** (`prepass_roundtrip_verify`)
   in the same postgres container — the live `prepass` database is only read;
4. extracts the sources tar into a temp dir and compares: full file list,
   marker content, known-file checksum;
5. compares per-table row counts + a content checksum of `users`
   (pre-backup vs restored);
6. cleans up everything it created (throwaway DB, marker, temp dirs; it stops
   postgres again only if it started it).

Run it after any change to the backup scripts, and periodically against
production backups. A fully scripted round-trip is the acceptance bar for
backup changes — a "we ran a backup once" is not verification.

### 8.5 Restoring into a fresh stack

Disaster recovery onto a new VM (or a reset volume set):

```sh
git clone <repo> && cd Prepass
cp deploy/.env.example deploy/.env      # set POSTGRES_PASSWORD + JWT_SECRET
make deploy-up                          # once — creates the volumes, runs migrations
make deploy-down                        # stop; the restore restarts what it needs
# copy the backup artifacts over (scp/rsync — they are plain files), then:
make restore DEST=/path/to/backups      # confirmation prompt applies
make smoke                              # verify: register → publish → upload → 100%
```

`restore` starts postgres itself, does the surgery, and brings `redis` +
`api` + `worker` back (migrate forward-applies anything newer than the dump;
redis is started explicitly — neither api nor worker declares `depends_on` on
it). If the fresh stack should run the *same code version* as the backup,
check out that commit before `deploy-up`.

## 9. Going public: reverse proxy

The API publishes on `127.0.0.1:${WEB_PORT:-8080}` — reachable from the VM
itself (and from SSH tunnels), nowhere else. That is deliberate: the app is
designed for private/self-hosted use, and a public deployment needs a proxy
in front for TLS termination, real rate limiting, and optionally an extra
auth layer for `/admin`. Do **not** expose the API directly without one.

Two ways to front it:

- **Keep the loopback binding and point a proxy at it** (recommended —
  nothing else changes): proxy `https://your-domain/` → `127.0.0.1:${WEB_PORT}`.
- **Or change the binding** in `deploy/docker-compose.yml`: the `127.0.0.1:`
  prefix on the api service's port mapping is what keeps it loopback-only —
  change it (e.g. `"443:8080"`) or drop the prefix when behind a trusted
  network.

Sample configs live in `deploy/examples/` — two **documented samples** (not
wired into compose — adapt and run them yourself):

| File | What it is |
|---|---|
| `caddy.Caddyfile` | Caddy site block: automatic HTTPS (Let's Encrypt obtain + renew), HTTP/2+3, proxy to `127.0.0.1:8080`, HSTS + the app's header values as an edge safety net. |
| `nginx.conf.example` | nginx server pair: HTTP→HTTPS redirect, certbot TLS paths (commented — `certbot --nginx` fills them in), `proxy_pass` with the standard forwarded headers, `client_max_body_size 256k` matching the default `MAX_UPLOAD_BYTES`. |

**Header guidance — complement, never conflict.** The API already sets its own
conservative headers on every response (CSP with the startup-hashed
`script-src`, `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`,
`Referrer-Policy: strict-origin-when-cross-origin`, Permissions-Policy, COOP —
§4 "Security headers & CSP"). The samples therefore:

- add **HSTS** — the one header the proxy *owns* (TLS terminates at the proxy;
  the app cannot emit HSTS over plain HTTP);
- repeat `nosniff` / referrer-policy / frame-deny with the **exact** app values
  (Caddy replaces → never a conflict; nginx appends → duplicate-but-identical,
  harmless — drop them if you prefer a single source of truth);
- never touch the CSP — it passes through untouched, hashes included.

Keep `client_max_body_size` in sync with `MAX_UPLOAD_BYTES` so oversized
uploads are rejected consistently at the edge and in the API (both 413).

## 10. Rotating the JWT secret

`JWT_SECRET` signs every access token. Rotate it when a secret may have
leaked, on a schedule, or after a team change.

**Procedure:**

```sh
openssl rand -base64 48                          # 1. generate a new secret
$EDITOR deploy/.env                              # 2. set JWT_SECRET=<new>
docker compose -f deploy/docker-compose.yml up -d api   # 3. recreate the API container
```

**Consequences — be honest with users:**

- **ALL existing sessions are invalid.** Tokens signed with the old secret
  fail verification the moment the new container is up — every user is logged
  out and must log in again (the frontend redirects to `/login?next=`).
- **Zero-downtime is NOT claimed.** `up -d api` recreates the container — a
  brief API outage during the swap. Schedule it for a quiet window.
- **The TTL is 24 h, so the window matters.** `JWT_ACCESS_TTL_SECS` defaults
  to 86400: an unrotated (or leaked) secret stays useful to an attacker for
  up to a full day. Rotation invalidates everything immediately — that is the
  point — but it also means rotation is the blunt instrument; for per-user
  invalidation use password change / admin reset (`users.auth_version`,
  Phase 10), which needs no downtime.
- **No dual-secret verification yet.** The API verifies against exactly one
  secret; there is no "accept old + new during a transition window" mode.
  That would allow rotation without forced logouts — documented here as a
  future option, not implemented.

The worker and migrate/seed services do not use `JWT_SECRET` — only the API
container needs the restart.

## 11. Resource planning

Peak host sizing is dominated by **concurrent judged runs**:

```
host RAM ≳ WORKER_CONCURRENCY × (HARNESS_MEMORY_MAX_MB + compile overhead)
        + worker/API process overhead + Postgres + Redis
```

- Each running job spawns one sandbox container capped at
  `HARNESS_MEMORY_MAX_MB` (default 2048 — `--memory` = `--memory-swap`, swap
  off). Compiles run under the same per-container cap and are CPU-heavy.
- The worker + API are small Rust binaries — budget ~256–512 MB combined.
- **Go cold-build staging peak** (Phase 12, §5.1): ~64 MB of *staging disk*
  per cold-cache build (work dir + build cache inside the per-run staging
  dir) — disk, not RAM, and within the default 256 MB/run
  `SANDBOX_DISK_MAX_MB` watchdog cap. Programs importing large stdlib parts
  use more — the watchdog fails the run loudly rather than filling the disk.

Example sizing (worst case — every slot at the memory ceiling):

| `WORKER_CONCURRENCY` | Sandbox ceiling (2048 MB each) | + overhead | Recommended host RAM |
|---|---|---|---|
| 1 (default) | ~2.0 GB | ~0.5 GB | 4 GB |
| 2 | ~4.0 GB | ~0.75 GB | 8 GB |
| 4 | ~8.0 GB | ~1.0 GB | 16 GB |

Most real submissions sit far below the ceiling — size for the worst case, or
lower `HARNESS_MEMORY_MAX_MB` if your problem set allows it. Cores: ~1 per
concurrency slot is a reasonable start (§6.1).

**Postgres / Redis one-liners:** both run stock in the compose stack — Postgres
defaults are fine at this scale (metadata + results; a few hundred MB), Redis
holds only job payloads (submission ids — kilobytes; no `maxmemory` tuning
needed). Neither is the bottleneck; the sandboxes are.

**Disk:**

- Sandbox images: ~2 GB (pulled on demand, §5).
- **Sources volume** (`prepass-sources`): grows with submissions — ≤
  `MAX_UPLOAD_BYTES` (256 KiB) each + small directory overhead → roughly
  ~1 GB per 4,000 submissions. This is what the backup tars (§8.1) — plan
  retention around it.
- **Staging volume** (`prepass-staging`): transient — per-run dirs, watchdog-
  capped at `SANDBOX_DISK_MAX_MB` (default 256) per run, deleted with the run.
  A SIGKILLed worker can leave a stale per-attempt dir behind (the retry uses
  a fresh one); they are safe to delete manually.
- **Backups**: artifacts ≈ sources volume size per run (dump is small) — see
  §8.2 retention.

## 12. Upgrade & rollback

```sh
git pull
make deploy-up        # rebuilds changed images, starts everything
make smoke            # verify the new version before opening the door
```

**Upgrading from ≤ 0.2.x?** Remove the old root-owned staging volume first —
see the upgrade note in §4 (one `docker volume rm`, then the commands above).

Migrations are linear (`migrations/NNNN_*.sql`) applied at deploy time by the
`migrate` service — a rollback means "redeploy an older commit" together with
its schema. Data persists in the named volumes; nothing in the compose file
wipes it.

**Do NOT run the dev stack and production stack against the same Postgres** —
the dev compose (`docker-compose.yml` at the repo root) uses its own database
and volumes (project `prepass`); the production stack uses
`prepass-prod` with its own volumes. The two share nothing.

## 13. Operations cheat sheet

```sh
make deploy-logs                     # tail everything
SEED_ADMIN_PASSWORD='...' make deploy-seed   # seed the first admin (profile-gated one-shot)
make deploy-seed-content             # optional first-run content (after deploy-seed; idempotent by slug)
make backup DEST=./backups           # pg_dump + sources tar + manifest (§8.1)
make restore DEST=./backups          # restore — explicit confirmation, never silent (§8.3)
make verify-backup-roundtrip         # safe backup→restore fidelity proof (§8.4)
docker compose -f deploy/docker-compose.yml logs api worker
docker compose -f deploy/docker-compose.yml restart worker   # restart the judge (startup recovery requeues or fails in-flight jobs — §6)
docker compose -f deploy/docker-compose.yml down              # stop (keeps data)
docker compose -f deploy/docker-compose.yml down -v          # STOP + RESET (deletes all data — destructive)
```

Reset/reset-decisions are always deliberate `down -v` actions — the named
volumes contain your users, statements and results.
