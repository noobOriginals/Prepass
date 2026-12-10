# syntax=docker/dockerfile:1
# Prepass API server — serves the JSON API AND the built SvelteKit SPA.
#
# Stage 1 builds the frontend (adapter-static). Stage 2 builds the Rust
# binaries. The runtime image carries:
#   - prepass-api (ENTRYPOINT via CMD), migrate, seed, seed-content
#   - the SPA build (served at / via STATIC_DIR)
#   - the SQL migrations (for the migrate bin)
#
# Build-tag note: the build-stage images (node:20-bookworm-slim, rust:1-bookworm)
# are pinned by name for readability, not digest — they never ship to production
# (only the compiled binary and static assets do). The *sandbox* images are
# digest-pinned — see docs/DEPLOY.md §5.

# ---- web build ----------------------------------------------------------------
FROM node:22-bookworm-slim AS web
RUN corepack enable && corepack prepare pnpm@12.26.0 --activate
WORKDIR /app
COPY pnpm-workspace.yaml pnpm-lock.yaml ./
COPY apps/web/package.json apps/web/package.json
RUN pnpm install --frozen-lockfile
COPY apps/web apps/web
RUN pnpm --dir apps/web build

# ---- rust build ---------------------------------------------------------------
FROM rust:1-bookworm AS rust-builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY apps/api/Cargo.toml apps/api/Cargo.toml
COPY apps/worker/Cargo.toml apps/worker/Cargo.toml
# Phase 16: the storage crate is a workspace member AND an api dependency —
# both its manifest and its source must be in the build context.
COPY packages/prepass-storage/Cargo.toml packages/prepass-storage/Cargo.toml
COPY packages/prepass-storage/src packages/prepass-storage/src
COPY apps/api/src apps/api/src
COPY migrations migrations
RUN cargo build --release -p prepass-api

# ---- runtime ------------------------------------------------------------------
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 1000 --home /app app
WORKDIR /app
COPY --from=rust-builder /app/target/release/prepass-api /usr/local/bin/prepass-api
COPY --from=rust-builder /app/target/release/migrate /usr/local/bin/migrate
COPY --from=rust-builder /app/target/release/seed /usr/local/bin/seed
COPY --from=rust-builder /app/target/release/seed-content /usr/local/bin/seed-content
COPY --from=rust-builder /app/migrations /app/migrations
COPY --from=web /app/apps/web/build /app/static
# Named volume mounted here at runtime; ownership inherited by the fresh volume.
RUN mkdir -p /data/sources && chown -R app:app /data/sources
USER app
ENV STATIC_DIR=/app/static
ENV MIGRATIONS_DIR=/app/migrations
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8080/health >/dev/null || exit 1
CMD ["prepass-api"]
