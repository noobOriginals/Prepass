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
| `REDIS_QUEUE` | Job queue key. Must match across api/worker (default `prepass:judge`). |
| `JWT_ACCESS_TTL_SECS` | Access-token lifetime (default 86400 = 24h). Sessions are revocable regardless of TTL: `users.auth_version` invalidates every outstanding token when a password changes (self-service or admin reset). Roles are re-read from the DB per request — role changes take effect immediately, without waiting for expiry. |
| `REGISTER_THROTTLE_MAX` / `REGISTER_THROTTLE_WINDOW_SECS` | Registration throttle: max register attempts per email per window (defaults 5 / 3600). Mirrors the login throttle; invalid payloads are rejected before the throttle, so they consume no budget. |

### Security headers & CSP

Every response (API, SPA, assets) carries conservative security headers:
`nosniff`, `DENY` frame options, referrer policy, permissions policy, COOP,
and a `Content-Security-Policy`.

The CSP's `script-src` is **hash-based** when the API serves a built SPA: at
startup, every inline `<script>` in `STATIC_DIR/index.html` (the SvelteKit
boot script) is hashed and served as `script-src 'self' 'sha256-…' …` —
`'unsafe-inline'` is dropped. Hashes cover the entity-decoded script text
(what browsers actually parse); the decoder handles the five common named
entities plus numeric references — all the machine-generated boot script can
contain. Rebuild the frontend and restart the API after any change to the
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

The sandbox stack (per run) is: `--network none`, `--read-only` rootfs,
`--cap-drop ALL`, `--security-opt no-new-privileges`, `--memory` +
`--memory-swap` equal (swap off), `--cpus 1`, `--pids-limit 256`,
`--tmpfs /tmp:rw,size=24m`, non-root `1000:1000`, `ulimit -f` output caps,
file/stdout caps in the worker. Image tags are NOT used at runtime.

## 6. Health checks & graceful degradation

- `GET /health` — liveness (process up). Used by the API's compose healthcheck.
- `GET /health/ready` — readiness: database reachable (Redis is reported, not
  gated). Used by `deploy-up` healthchecks.
- Worker liveness — the worker writes a heartbeat file (~1s); the compose
  healthcheck fails the worker if the heartbeat is stale (>120s).
- **API stays up and browsable without Redis**: submissions 503 with a clear
  reason and the submission is marked `failed` with a reason (never stuck in `queued`).
- **Worker restart**: in-flight (compiling/running) submissions are marked
  `failed` with reason "worker restarted — …" at worker startup; queued jobs
  are left alone and picked up by the next live worker. A job that arrives
  while the worker is down simply waits — it is NOT lost.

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
