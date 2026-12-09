# Prepass — Self-hosted deployment

This guide covers deploying Prepass to a fresh self-hosted VM (single-node,
Docker Compose). It is written for a single Docker host — the sandbox does not
support remote daemons.

## 1. What you get

| Service | Role |
|---|---|
| `postgres` | Metadata store (users, statements, submissions, results). Named volume. |
| `redis` | Judging queue (list). Named volume. |
| `api` | Rust+axum API — serves the JSON API **and** the built SvelteKit SPA at `/`. Published on `${WEB_PORT:-8080}` on `127.0.0.1` (loopback) by default. |
| `worker` | Rust judge worker — BRPOPs jobs, runs each subtask in a pinned sandbox container. Needs the host docker socket. |
| `migrate` | One-shot SQL migrations (runs automatically before `api`/`worker` start). |

The frontend is **not** served by a separate container — the API serves the
built SPA, so the public origin is the API itself (one port, no gateway).

## 2. Prerequisites

- Linux host with Docker (≥ 24) and Docker Compose v2.
- One host-side directory where the **host docker socket** will live (standard: `/var/run/docker.sock`).
- ~2 GB free disk for sandbox images (python / gcc / temurin) plus your data.
- 4 GB+ RAM recommended (sandbox limits are per-run, not host-sized).

## 3. Deploy

```sh
git clone <repo> && cd Prepass
cp deploy/.env.example deploy/.env
$EDITOR deploy/.env   # set JWT_SECRET + POSTGRES_PASSWORD (required)
make deploy-up        # or: docker compose -f deploy/docker-compose.yml up -d --build
```

`make deploy-up` builds both production images (api = frontend build + Rust binaries;
worker = Rust binary + static docker CLI) and starts everything. The `migrate`
service applies SQL migrations before the API and worker start. To re-run it
manually: `make deploy-migrate`.

Check the stack:

```sh
docker compose -f deploy/docker-compose.yml ps
curl -fsS http://127.0.0.1:8080/health/ready
```

`/health/ready` returns `{"status":"ok","checks":{"database":"ok","redis":"ok"}}`.

### Expose it

The API publishes on `127.0.0.1:${WEB_PORT:-8080}` by default. To put it behind a
reverse proxy (recommended — TLS termination, real rate limiting, auth for /admin):

- Point your proxy at `127.0.0.1:${WEB_PORT}`; or
- change the port mapping in `deploy/docker-compose.yml` and add the host binding.

Do **not** expose the API directly without a proxy. The app is designed for
private/self-hosted use; a public deployment needs a proxy (TLS + rate limiting).

### First admin

Create the seed admin once the stack is up (run against the DEPLOYED database —
**not** the dev one):

```sh
docker compose -f deploy/docker-compose.yml exec postgres psql -U prepass -d prepass -c \
  "SELECT count(*) FROM users"
```

Then seed the first admin **inside the deployed stack**:

```sh
SEED_ADMIN_PASSWORD='<strong-password>' make deploy-seed
# optionally pick the email too (defaults to admin@prepass.local):
SEED_ADMIN_EMAIL='you@example.com' SEED_ADMIN_PASSWORD='<strong-password>' make deploy-seed
```

`make deploy-seed` runs the `seed` binary in a one-shot container on the
production network against the deployed Postgres — the same image, same
`DATABASE_URL` as the api service. It refuses to run without
`SEED_ADMIN_PASSWORD` (production fail-fast guard), and it overwrites any
existing admin's password, so run it once and keep the password strong.

Do **not** seed from the host with `cargo run ... --bin seed`: the production
Postgres does not publish a host port (loopback-only design — the API is the
only exposed service), so `127.0.0.1:5432` on the host is nothing (or worse,
the *dev* stack's database, if you have both running). Host-side seeding
against the deployed database is not supported — use `make deploy-seed`.

(The seeded admin handle/role gives you a curator/admin for the admin UI. Keep
`SEED_ADMIN_PASSWORD` strong and change it after first sign-in.)

## 4. Configuration

All config is env-based — see `deploy/.env.example` for the full annotated list.
Key decisions:

| Variable | What it does |
|---|---|
| `POSTGRES_PASSWORD` / `JWT_SECRET` | **Required.** Database password + JWT signing secret. Generate with `openssl rand -base64 48`. |
| `WEB_PORT` | Loopback port the API is published on (default 8080). |
| `ENVIRONMENT=production` | Set by the compose file. Turns on fail-fast guards: weak/default JWT secrets abort startup. |
| `STAGING_VOLUME` | `prepass-staging` (compose-managed). The host mountpoint is resolved via `docker volume inspect` — no host path is baked into the image or compose file. |
| `STORAGE_DIR` | `/data/sources` (shared volume `prepass-sources`) — upload storage. |
| `SANDBOX_IMAGE_*` | Digest-pinned sandbox images. See §5. |
| `HARNESS_MEMORY_MAX_MB` | Ceiling for per-subtask memory limits (default 2048). Authors cannot exceed it. |
| `MAX_UPLOAD_BYTES` | Upload cap (default 262144). |
| `JUDGE_COMPILE_TIME_LIMIT_MS` / `JUDGE_EVALUATOR_TIME_LIMIT_MS` | Compile + evaluator budgets. |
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
Hashes cover the entity-decoded script text (what browsers actually parse);
the decoder handles the five common named entities plus numeric references —
everything the current inline scripts contain (the boot script is
machine-generated; the theme bootstrap is hand-written but entity-free). Rebuild the frontend and restart the API after any change to the
built app; the hashes are recomputed at startup.

Fallback (deliberate, logged as a warning): when `STATIC_DIR` is unset,
`index.html` is missing/unreadable, or no inline script can be extracted, the
policy keeps `script-src 'self' 'unsafe-inline'` — a wrong CSP that bricks the
SPA boot is worse than the status quo. The startup log says plainly which mode
is active.

**Dev story:** `make dev-web` (the Vite dev server) is unaffected — the API's
CSP headers only apply to responses the API itself serves. In dev the
frontend comes from the Vite server (which proxies `/api` to the API); in
production the API serves the built SPA with the hashed CSP above.

**The ONE host-bound mount**: `/var/run/docker.sock`, mounted into the worker
so it can spawn sandbox containers on the host daemon. This is irreducible for a
Docker-sandboxed judge — the worker has to reach the host daemon. Run the host
with the Docker socket's owner-only access (default); the worker container runs
as root inside itself ONLY because of the socket. Dev never needs this mount.

**No host paths are mounted**: sources and staging live in named volumes
(`prepass-sources`, `prepass-staging`). Replicating sources outside the VM is
a future S3-compatible storage driver — the schema deliberately keeps the
`source_file` key relative so the driver can be swapped.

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
`redis:7-alpine`).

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

- `GET /health` — liveness (process up). Used by the API's compose healthcheck.
- `GET /health/ready` — readiness: database reachable (Redis is reported, not
  gated). Used by `deploy-up` healthchecks.
- Worker liveness — the worker writes a heartbeat file (~1s); the compose
  healthcheck fails the worker if the heartbeat is stale (>120s).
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
  ack in-flight jobs (bounded by the worker's drain timeout), then exit —
  nothing is left to recover. Compose's default stop grace is 10 s; raise
  `stop_grace_period` on the worker service if your typical job runs longer,
  or accept that a longer job gets SIGKILLed and recovered at the next
  startup (correct, but it burns an attempt).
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

## 7. Smoke test

The deployment is verified by an end-to-end test. Before first use on a real VM
(and after any upgrade):

```sh
make deploy-up
make smoke
```

`scripts/smoke.sh` exercises register → create statement → publish → upload a
trivial solution → judge → results: must reach 100% with all verdicts correct.
It registers a fresh random user each run, so it is safe to re-run.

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

- **Seeded admin** — the suite seeds a *dedicated* e2e admin
  (`e2e-admin@prepass.local`, throwaway password by default) so it never
  touches a "real" admin account on a long-lived stack. Override with
  `E2E_ADMIN_EMAIL` / `E2E_ADMIN_PASSWORD` (the specs read the same vars).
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
  installs chromium with `--with-deps`, renders the throwaway env, runs
  `make e2e`, and resets the volumes (`down -v`).

## 8. Upgrade & rollback

```sh
git pull
make deploy-up        # rebuilds changed images, starts everything
make smoke            # verify the new version before opening the door
```

Migrations are linear (`migrations/NNNN_*.sql`) applied at deploy time by the
`migrate` service — a rollback means "redeploy an older commit" together with
its schema. Data persists in the named volumes; nothing in the compose file
wipes it.

**Do NOT run the dev stack and production stack against the same Postgres** —
the dev compose (`docker/compose` at the repo root) uses its own database and
volumes (project `prepass`); the production stack uses
`prepass-prod` with its own volumes. The two share nothing.

## 9. Operations cheat sheet

```sh
make deploy-logs                     # tail everything
SEED_ADMIN_PASSWORD='...' make deploy-seed   # seed the first admin (profile-gated one-shot)
docker compose -f deploy/docker-compose.yml logs api worker
docker compose -f deploy/docker-compose.yml restart worker   # restart the judge (reaper marks in-flight failed)
docker compose -f deploy/docker-compose.yml down              # stop (keeps data)
docker compose -f deploy/docker-compose.yml down -v          # STOP + RESET (deletes all data — destructive)
```

Reset/reset-decisions are always deliberate `down -v` actions — the named
volumes contain your users, statements and results.
