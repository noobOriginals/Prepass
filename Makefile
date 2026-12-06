.PHONY: help up down logs dev dev-web build test test-judging check lint web-check fmt clippy hooks progress clean db-migrate db-seed

# --- configuration -----------------------------------------------------------

DC := docker compose
# Pinned sandbox images — match the worker's defaults (docs/PLAN.md §5).
# The worker resolves SANDBOX_IMAGE_* from the env; these defaults keep the
# image check consistent with a stock .env. Override on the command line.
SANDBOX_IMAGE_PYTHON ?= python:3.12-alpine
SANDBOX_IMAGE_CPP ?= gcc:14
SANDBOX_IMAGE_JAVA ?= eclipse-temurin:21-jdk-alpine

help: ## Show this help
	@grep -E '^[a-zA-Z_-]+:.*?## ' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-16s\033[0m %s\n", $$1, $$2}'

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

# --- development -------------------------------------------------------------

dev: up ## Run API + worker (foreground; Ctrl-C stops both)
	./scripts/dev.sh

dev-web: ## Run the SvelteKit frontend dev server
	pnpm --dir apps/web dev

db-migrate: up ## Apply SQL migrations to the dev database
	cargo run -q -p prepass-api --bin migrate

db-seed: up ## Seed the dev admin user (idempotent)
	cargo run -q -p prepass-api --bin seed

# --- tests -------------------------------------------------------------------

test: up ## Run the full test suite (cargo test --workspace)
	cargo test --workspace

test-judging: up ## Run judging-engine tests (needs Docker + sandbox images)
	@for img in "$(SANDBOX_IMAGE_PYTHON)" "$(SANDBOX_IMAGE_CPP)" "$(SANDBOX_IMAGE_JAVA)"; do \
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

check: lint test ## Run quality gates: fmt + clippy + tests + frontend check
	pnpm --dir apps/web check

web-check: ## Type-check and build the frontend (pnpm check + build)
	pnpm --dir apps/web check
	pnpm --dir apps/web build

build: ## Build Rust workspace + frontend
	cargo build --workspace
	pnpm --dir apps/web build

hooks: ## Install git pre-commit/pre-push hooks (lint+frontend on commit; test+build on push)
	./scripts/install-hooks.sh

progress: ## Print current phase status (docs/PROGRESS.md)
	cat docs/PROGRESS.md

clean: ## Remove build artifacts
	cargo clean
	rm -rf apps/web/.svelte-kit apps/web/build
