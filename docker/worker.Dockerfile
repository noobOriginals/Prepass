# syntax=docker/dockerfile:1
# Prepass judge worker — consumes judging jobs from Redis and runs them in
# Docker sandbox containers (pinned, network-isolated images).
#
# The worker talks to the host's Docker daemon via the mounted socket
# (/var/run/docker.sock) — the sandbox images come from the HOST daemon.
# It therefore:
#   - needs the socket mounted (see deploy/docker-compose.yml)
#   - runs as root inside the container (socket access requires it — the
#     sandbox user is uid 1000 inside the sandbox, unaffected)
#   - reads sources + staging from shared volumes (never host paths)
#
# The untrusted code itself NEVER runs in this container — only in the
# sandbox containers spawned from it.

# ---- rust build ---------------------------------------------------------------
FROM rust:1-bookworm AS rust-builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY apps/api/Cargo.toml apps/api/Cargo.toml
COPY apps/worker/Cargo.toml apps/worker/Cargo.toml
# Phase 16: the storage crate is a workspace member AND a worker dependency —
# both its manifest and its source must be in the build context.
COPY packages/prepass-storage/Cargo.toml packages/prepass-storage/Cargo.toml
COPY packages/prepass-storage/src packages/prepass-storage/src
COPY apps/worker/src apps/worker/src
# The explicit seccomp profile is embedded into the worker binary at compile
# time (include_str!) — it must be present in the build context.
COPY docker/seccomp-sandbox.json docker/seccomp-sandbox.json
RUN cargo build --release -p prepass-worker

# ---- runtime ------------------------------------------------------------------
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
# Static docker CLI (no daemon — the CLI shells out against the mounted socket).
ARG DOCKER_CLI_VERSION=27.5.1
RUN curl -fsSL "https://download.docker.com/linux/static/stable/x86_64/docker-${DOCKER_CLI_VERSION}.tgz" \
        | tar -xz --strip-components=1 -C /usr/local/bin docker/docker \
    && chmod +x /usr/local/bin/docker
# Note: x86_64 static binary. For arm64 (e.g. Apple Silicon VMs), download the
# matching tgz or build the CLI from the daemon's package manager.
COPY --from=rust-builder /app/target/release/prepass-worker /usr/local/bin/prepass-worker
ENV WORKER_HEARTBEAT_FILE=/tmp/prepass-worker-heartbeat
COPY docker/healthcheck-worker.sh /usr/local/bin/healthcheck-worker.sh
RUN chmod +x /usr/local/bin/healthcheck-worker.sh
CMD ["prepass-worker"]
HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD ["/usr/local/bin/healthcheck-worker.sh"]
