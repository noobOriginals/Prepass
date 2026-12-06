.PHONY: help up down logs dev dev-web build check fmt hooks progress clean db-migrate db-seed test-schema test-judging

help: ## Show this help
	@grep -E '^[a-zA-Z_-]+:.*?## ' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2}'

up: ## Start Postgres + Redis (dev)
	docker compose up -d postgres redis

down: ## Stop dev services
	docker compose down

logs: ## Tail dev service logs
	docker compose logs -f

dev: ## Run API + worker (foreground; Ctrl-C stops both)
	./scripts/dev.sh

dev-web: ## Run the SvelteKit frontend dev server
	pnpm --dir apps/web dev

db-migrate: ## Apply SQL migrations (requires a running Postgres)
	cargo run -q -p prepass-api --bin migrate

db-seed: ## Seed dev admin user (requires a running Postgres)
	cargo run -q -p prepass-api --bin seed

test-schema: ## Run schema integration tests (requires a running Postgres)
	cargo test -p prepass-api

test-judging: ## Run judging-engine integration tests (requires Postgres + Docker)
	PREPASS_RUN_DOCKER_TESTS=1 cargo test -p prepass-worker

build: ## Build Rust workspace + frontend
	cargo build --workspace
	pnpm --dir apps/web build

check: ## Run quality gates: cargo check/test + frontend check
	cargo check --workspace
	cargo test --workspace
	pnpm --dir apps/web check

fmt: ## Check formatting (rustfmt)
	cargo fmt --all --check

hooks: ## Install git pre-commit hook (cargo check + frontend check)
	./scripts/install-hooks.sh

progress: ## Print current phase status (docs/PROGRESS.md)
	cat docs/PROGRESS.md

clean: ## Remove build artifacts
	cargo clean
	rm -rf apps/web/.svelte-kit apps/web/build
