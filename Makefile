.PHONY: help up down logs dev dev-web build test test-judging check lint web-check web-test fmt clippy hooks progress clean db-migrate db-seed db-seed-content deploy-up deploy-down deploy-migrate deploy-logs deploy-seed deploy-seed-content smoke e2e e2e-browser audit backup restore verify-backup-roundtrip

# --- configuration -----------------------------------------------------------

DC := docker compose
# Pinned sandbox images — match the worker's defaults (docs/DEPLOY.md §5).
# The worker resolves SANDBOX_IMAGE_* from the env; the digest-pinned defaults
# keep the image check consistent with a stock .env. Override on the command line.
# C reuses SANDBOX_IMAGE_CPP (the pinned gcc image provides gcc + g++).
SANDBOX_IMAGE_PYTHON ?= python:3.12-alpine@sha256:c5ba3deef00c7758561a0f03c26f44f10589263d40e732b8748e0d1f38f6dd89
SANDBOX_IMAGE_CPP ?= gcc:14@sha256:23d8491750e365f14d8c923822163e5d2df7668df379d848ce4838adb621f65b
SANDBOX_IMAGE_JAVA ?= eclipse-temurin:21-jdk-alpine@sha256:c07bb82e004a166b5d3d63b84ad70e2e822f228505e2e0c0b8dfdc2890d22f13
SANDBOX_IMAGE_RUST ?= rust:1-alpine@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915
SANDBOX_IMAGE_GO ?= golang:1.25-alpine@sha256:1ae0735f00daffa3aaf1363a5184c0d2dc55c78e3db4ec70241cdac97bf84b59

help: ## Show this help
	@grep -E '^[a-zA-Z0-9_-]+:.*?## ' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-16s\033[0m %s\n", $$1, $$2}'

# --- services ----------------------------------------------------------------

up: ## Start Postgres + Redis (dev) and wait for health (default for everything)
	@test -f .env || { \
		echo 'No .env found — creating it from .env.example (edit it to match your machine).'; \
		cp .env.example .env; \
	}
	$(DC) up -d postgres redis
	@for i in $$(seq 1 60); do \
		if $(DC) exec -T postgres pg_isready -U prepass -d prepass >/dev/null 2>&1 \
		   && $(DC) exec -T redis redis-cli ping 2>/dev/null | grep -q PONG; then \
			echo 'postgres + redis are healthy'; \
			exit 0; \
		fi; \
		sleep 1; \
	done; \
	echo 'timed out waiting for postgres/redis to become healthy' >&2; \
	$(DC) logs postgres redis; \
	exit 1

down: ## Stop dev services
	$(DC) down

logs: ## Tail dev service logs
	$(DC) logs -f

# --- production deploy (Phase 8) ------------------------------------------------

# Phase 26 buildx hygiene (the Phase 25 handoff): sandboxed agent sessions can
# deny writes to ~/.docker — buildx then dies on its "builder last activity"
# bookkeeping and any `docker compose ... --build` fails. Mirrors
# scripts/e2e.sh's guard: when the activity directory isn't writable, fall back
# to the classic builder (DOCKER_BUILDKIT=0 — daemon-side, writes nothing
# client-side). Normal machines keep the default buildx path untouched.
#
# SHELL-SCOPE NOTE: the export only lives for the shell it runs in, so the
# guard is a VARIABLE concatenated into the SAME recipe line as the build (a
# separate recipe line would be a separate shell — the export would not reach
# docker compose). Wired into every target that builds/runs a compose image
# (deploy-up, deploy-migrate, deploy-seed, deploy-seed-content — the paths
# `make smoke` / `make e2e` go through; e2e.sh carries the same guard for its
# own invocations).
BUILDX_GUARD := activity_dir="$${DOCKER_CONFIG:-$$HOME/.docker}/buildx/activity"; \
	if ! mkdir -p "$$activity_dir" 2>/dev/null || [ ! -w "$$activity_dir" ]; then \
		export DOCKER_BUILDKIT=0; \
		echo "note: $${DOCKER_CONFIG:-$$HOME/.docker} is not writable — using the classic docker builder for image builds"; \
	fi;

deploy-up: ## Build + start the production stack (requires deploy/.env — see docs/DEPLOY.md)
	@$(BUILDX_GUARD) \
	$(DC) -f deploy/docker-compose.yml up -d --build

deploy-down: ## Stop the production stack (data persists in the named volumes)
	$(DC) -f deploy/docker-compose.yml down

deploy-migrate: ## One-shot: apply SQL migrations (runs automatically on deploy-up)
	@$(BUILDX_GUARD) \
	$(DC) -f deploy/docker-compose.yml run --rm migrate

deploy-seed: ## Seed the first admin (SEED_ADMIN_PASSWORD required in the environment; SEED_ADMIN_EMAIL optional)
	@$(BUILDX_GUARD) \
	$(DC) --profile tools -f deploy/docker-compose.yml run --rm -T -e SEED_ADMIN_PASSWORD -e SEED_ADMIN_EMAIL seed

deploy-seed-content: ## Seed the production first-run content (optional; the admin must exist first — make deploy-seed)
	@$(BUILDX_GUARD) \
	$(DC) --profile tools -f deploy/docker-compose.yml run --rm -T -e SEED_ADMIN_EMAIL seed-content

deploy-logs: ## Tail production logs
	$(DC) -f deploy/docker-compose.yml logs -f

# --- development -------------------------------------------------------------

dev: up ## Run API + worker (foreground; Ctrl-C stops both)
	./scripts/dev.sh

dev-web: ## Run the SvelteKit frontend dev server
	pnpm --dir apps/web dev

db-migrate: up ## Apply SQL migrations to the dev database
	cargo run -q -p prepass-api --bin migrate

db-seed: up ## Seed the dev admin user (idempotent)
	cargo run -q -p prepass-api --bin seed

# Phase 33: the first-run CONTENT seeder — the starter statements (every
# comparison mode + both I/O modes + all six languages) + the official
# "Starter pack" collection, authored by the seeded admin (run db-seed
# first). Idempotent by slug: re-running skips what exists, never duplicates
# or overwrites (the mechanism is documented in apps/api/src/seed_content.rs).
db-seed-content: up ## Seed the dev first-run content (optional; idempotent by slug — needs db-seed first)
	cargo run -q -p prepass-api --bin seed-content

# --- tests -------------------------------------------------------------------

test: up ## Run the full test suite (cargo test --workspace)
	cargo test --workspace

test-judging: up ## Run judging-engine tests (needs Docker + sandbox images)
	@for img in "$(SANDBOX_IMAGE_PYTHON)" "$(SANDBOX_IMAGE_CPP)" "$(SANDBOX_IMAGE_JAVA)" "$(SANDBOX_IMAGE_RUST)" "$(SANDBOX_IMAGE_GO)"; do \
		if ! docker image inspect "$$img" >/dev/null 2>&1; then \
			echo "pulling $$img…"; \
			docker pull "$$img"; \
		fi; \
	done
	PREPASS_RUN_DOCKER_TESTS=1 cargo test -p prepass-worker

# --- quality gates -----------------------------------------------------------

fmt: ## Check formatting (rustfmt)
	cargo fmt --all --check

clippy: ## Lint the workspace (no warnings allowed)
	cargo clippy --workspace --all-targets -- -D warnings

lint: fmt clippy ## Fast static gates: fmt + clippy

check: lint test web-test ## Run quality gates: fmt + clippy + tests + frontend check + frontend tests
	pnpm --dir apps/web check

web-check: ## Type-check and build the frontend (pnpm check + build)
	pnpm --dir apps/web check
	pnpm --dir apps/web build

web-test: ## Run the frontend unit tests (vitest — sanitization, theme, UI infra)
	pnpm --dir apps/web test

build: ## Build Rust workspace + frontend
	cargo build --workspace
	pnpm --dir apps/web build

hooks: ## Install git pre-commit/pre-push hooks (lint+frontend on commit; test+build on push)
	./scripts/install-hooks.sh

smoke: ## End-to-end production smoke test (needs the production stack running; scripts/smoke.sh)
	./scripts/smoke.sh

# --- browser E2E (Phase 15) -----------------------------------------------------

# Workspace-local chromium install: sandboxed dev machines can't write the
# default ~/.cache / ~/Library/Caches browser locations, and apps/e2e's
# playwright.config.ts defaults PLAYWRIGHT_BROWSERS_PATH to this directory.
E2E_BROWSERS_DIR := $(CURDIR)/apps/e2e/.playwright-browsers

e2e-browser: ## Install the chromium browser for `make e2e` (idempotent)
	PLAYWRIGHT_BROWSERS_PATH="$(E2E_BROWSERS_DIR)" pnpm --dir apps/e2e exec playwright install chromium

e2e: ## Browser E2E suite vs the production stack — full lifecycle: scripts/e2e.sh (env → deploy-up → seed → Playwright → teardown); refuses the public default e2e admin unless E2E_ALLOW_DEFAULT_ADMIN=1 or both E2E_ADMIN_EMAIL + E2E_ADMIN_PASSWORD are overridden
	./scripts/e2e.sh

# --- backups (Phase 16) -------------------------------------------------------------

backup: ## Back up the production stack (pg_dump + sources-volume tar + manifest) → DEST (default ./backups): make backup DEST=./backups
	./scripts/backup.sh "$(DEST)"

restore: ## Restore the newest complete backup in DEST into the production stack (explicit confirmation required; YES=1 for non-interactive)
	./scripts/restore.sh "$(DEST)" $(if $(YES),--yes)

verify-backup-roundtrip: ## Verify backup→restore fidelity against a THROWAWAY database + temp extraction (live data untouched)
	./scripts/verify-backup-roundtrip.sh

# --- security audit (Phase 9) ---------------------------------------------------

# cargo-audit is chosen over cargo-deny deliberately: this gate is about
# KNOWN VULNERABILITIES (the RustSec advisory DB) and nothing else. cargo-deny
# would additionally enforce license/source policies — a separate concern that
# can block on non-security issues; it can be layered on later without
# replacing this gate. The gate FAILS on vulnerabilities; if a dependency ever
# carries an unfixable advisory, document it here/PROGRESS.md rather than
# weakening the check silently.
#
# Tool resolution: prefer a cargo-audit on PATH (`cargo install cargo-audit
# --locked`); fall back to the workspace-local .cargo-home/bin (useful on
# locked-down machines where ~/.cargo/bin is not writable — gitignored). The
# fallback also points CARGO_HOME at .cargo-home so the advisory DB has a
# writable home; the PATH form uses the default (writable) ~/.cargo.
CARGO_AUDIT_ON_PATH := $(shell command -v cargo-audit 2>/dev/null)

# DOCUMENTED AUDIT EXCEPTIONS (do not widen without a review):
# - RUSTSEC-2026-0459 (libsqlite3-sys, via sqlx-sqlite) and
#   RUSTSEC-2023-0071 (rsa, via sqlx-mysql) live in sqlx's OPTIONAL
#   mysql/sqlite backends, which this workspace never enables (postgres
#   only) — the vulnerable code is not part of any build artifact. They are
#   unfixable within sqlx 0.8.x (sqlx-sqlite pins libsqlite3-sys ^0.30.1,
#   sqlx-mysql pins rsa ^0.9). Upgrading sqlx to 0.9.x would clear both
#   (sqlx-sqlite 0.9.1 accepts libsqlite3-sys <0.41; sqlx-mysql 0.9.1 uses
#   rsa ^0.10) — tracked as a follow-up, not done here to keep this phase
#   scoped. If either ignore becomes stale (the advisory stops matching or
#   sqlx moves to 0.9), remove it.
CARGO_AUDIT_IGNORES := --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2023-0071

audit: ## Security audit: cargo audit (RustSec advisories) + pnpm audit — fails on vulnerabilities
	@if [ -n "$(CARGO_AUDIT_ON_PATH)" ]; then \
		cargo audit $(CARGO_AUDIT_IGNORES); \
	elif [ -x ./.cargo-home/bin/cargo-audit ]; then \
		CARGO_HOME="$(CURDIR)/.cargo-home" ./.cargo-home/bin/cargo-audit audit $(CARGO_AUDIT_IGNORES); \
	else \
		echo 'cargo-audit not found — install it first: cargo install cargo-audit --locked' >&2; \
		exit 1; \
	fi
	pnpm audit

progress: ## Print current status (docs/PROGRESS.md — state, capture, queue, blockers)
	cat docs/PROGRESS.md

clean: ## Remove build artifacts
	cargo clean
	rm -rf apps/web/.svelte-kit apps/web/build
