# Prepass

Web app that hosts short programming tasks. Users receive an example input set,
upload a single-file program, Prepass compiles/runs it against the hidden
subtasks, and returns an aggregate score based on output correctness, time
performance, and memory usage.

> Status: early development. See `docs/PLAN.md` for the product design and
> `AGENTS.md` for the implementation plan (phases 0–8).

## Stack

| Layer | Tech |
|---|---|
| Frontend | SvelteKit (TypeScript) |
| API server | Rust + `axum` (serves JSON; frontend served by it in later phases) |
| Worker | Rust (`prepass-worker`, judge sandbox adapter) |
| Queue | Redis + `apalis` (Phase 4) |
| Storage | Postgres (metadata) + local disk / S3-compatible (Phase 8) |

## Repository layout

```
apps/
  api/      # Rust + axum API server   (crate: prepass-api)
  web/      # SvelteKit frontend        (package: web)
  worker/   # Judge worker              (crate: prepass-worker)
docs/       # product design (PLAN.md — source of truth)
scripts/    # dev/CI helper scripts
.githooks/  # git pre-commit/pre-push hooks (make hooks)
deploy/     # docker-compose production profiles (Phase 8)
docker/     # Dockerfiles, sandbox base images (Phase 4/8)
migrations/ # Postgres migrations (Phase 1)
packages/   # shared crates / TS types (added when needed)
```

## Quickstart

Prerequisites: Node.js + pnpm, Rust toolchain, Docker (with Compose).

```sh
cp .env.example .env        # dev defaults; never commit .env
make up                     # Postgres + Redis via docker compose
make db-migrate              # apply SQL migrations
make db-seed                 # seed the dev admin user
make dev                    # API + worker on the host (foreground)
make dev-web                # SvelteKit dev server (separate terminal)
```

- API: http://127.0.0.1:8080/health
- Frontend: http://127.0.0.1:5173
- Browse statements: http://127.0.0.1:5173/statements (Curated / User-created tabs)

Authoring: sign in (or register) at `/login`, then `/statements/new` to create a
draft statement (example + ≥1 hidden subtasks) and publish it from
`/author/statements`. Public responses expose only the example subtask
(input + expected output + requirements); hidden subtasks, evaluator sources
and reference solutions never leave the server.

`make help` lists all targets. `make check` runs the quality gates
(cargo check/test + frontend check). `make test-schema` runs the schema
integration tests (needs a running Postgres). `make hooks` installs git hooks
that run the gates on commit/push (`SKIP_PRE_COMMIT=1` /
`SKIP_PRE_PUSH=1` to bypass in an emergency).

## Development workflow

Phases are tracked in `AGENTS.md` and must be completed in order; each phase
ends with a commit. `docs/PROGRESS.md` is the live status tracker — read it at session
start (or run `make progress`); it stays in sync with the `AGENTS.md` checkboxes.
See `docs/PLAN.md` for the product spec.
