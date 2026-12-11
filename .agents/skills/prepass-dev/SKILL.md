---
name: prepass-dev
description: Use when setting up, running, seeding, or debugging Prepass locally — make up/dev/dev-web, .env, Postgres/Redis, sandbox images, Docker/OrbStack issues, resets.
---

# Prepass — local development

Everything runs through the root `Makefile` (`make help`). Never use raw
`cargo`/`pnpm`/`docker compose` commands as the entry point — the make targets
prepare the environment (`.env`, services, health waits) identically for
humans, agents, CI, and hooks (AGENTS.md §5a).

## First run

```sh
make up        # creates .env from .env.example if missing; starts Postgres + Redis, waits for health
make dev       # runs API + worker in the foreground (Ctrl-C stops both)
make dev-web   # separate terminal: the SvelteKit dev server
```

## Seeding

- `make db-seed` — dev admin user (idempotent).
- `make db-seed-content` — first-run content: sample statements covering all
  I/O modes and evaluators + the "Starter pack" collection (idempotent by
  slug; needs `db-seed` first).
- Production equivalents: `make deploy-seed`, `make deploy-seed-content`
  (see `docs/DEPLOY.md`).

## Day to day

| Task | Command |
|---|---|
| Service logs | `make logs` |
| Apply migrations | `make db-migrate` |
| Stop services (data persists in named volumes) | `make down` |
| Remove build artifacts | `make clean` |
| Full dev-data reset | `docker compose down -v` — **destroys** the Postgres/Redis volumes; dev only, never against production |

## Gates (short version — full guide: `prepass-gates` skill)

`make lint` → `make test` → `make check` → `make test-judging` →
`make web-check` / `make web-test`. `make check` is the standard "done" gate
for code changes.

## Known gotchas

- **OrbStack (macOS) bind-mount wedge**: OrbStack file-sharing can wedge on
  bind mounts of host paths under `/Users` (esp. `~/Documents`) — sandbox
  containers then hang in `Created` and cannot be inspected/killed/removed
  until a full OrbStack restart
  (`osascript -e 'quit app "OrbStack"'; pkill -f -i orbstack; open -a OrbStack`).
  Mounts of `/tmp`, `$TMPDIR`, `/opt/homebrew` are unaffected, and the test
  suites stage under `$TMPDIR`, so all gates (and Linux CI) are unaffected.
  User-level fixes: OrbStack's Documents-folder permission (System Settings)
  or a Mac restart. Details: `docs/history/phases-v2.md` (phase 12 notes).
- **API can't reach the DB**: run `make up` first (it health-waits for
  Postgres + Redis and creates `.env` if missing).
- **Port conflicts**: override via `.env` (`API_PORT` etc.); `make logs` to
  diagnose.
- **Stale frontend build**: `make web-check` rebuilds (svelte-check + build).
- **Sandbox images**: pulled on demand by `make test-judging`; the digest pins
  live in `docker/`, the Makefile, compose, the `.env.example`s, and the
  `docs/DEPLOY.md` pin table — update all of them together (phase 12
  discipline).

## Where to look next

- `docs/DEPLOY.md` — production stack, backups, reverse proxy, first-run.
- `docs/TEST-TOOLING.md` — test generators & stress testing (authoring tooling).
- `docs/history/phases-v1.md` / `phases-v2.md` — per-phase operational notes
  (grep for the phase you need).