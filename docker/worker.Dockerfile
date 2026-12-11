# syntax=docker/dockerfile:1
# Prepass judge worker — consumes judging jobs from Redis and runs them in
# Docker sandbox containers (pinned, network-isolated images).
#
# The worker reaches the host's Docker daemon through the scoped socket-proxy
# (DOCKER_HOST=tcp://socket-proxy:2375 — deploy/docker-compose.yml, D-011);
# it has NO socket mount of its own. It therefore:
#   - runs as uid 1000 AND gid 1000 (same convention as the api container's
#     uid and the sandbox user) — nothing in the container requires root
#     anymore. The gid matters: safepath chowns each per-run dir to
#     (1000,1000), and a process whose primary gid is NOT 1000 cannot chown
#     a dir's group to 1000 without CAP_CHOWN (verified — it fails with
#     EPERM and would silently drop every dir to the 0777 fallback). With
#     gid 1000 the chown is to the process's own uid/gid, so it succeeds
#     unprivileged and the TIGHT staging modes are the production path.
#   - reads sources + staging from shared volumes (never host paths)
#   - runs under a read-only rootfs + tmpfs /tmp (compose hardening) —
#     HOME points at the tmpfs, keeping CLI state off the read-only fs.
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
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 1000 prepass \
    && useradd --system --uid 1000 --gid 1000 --home /tmp prepass
# Static docker CLI (no daemon — the CLI talks to the socket-proxy over
# DOCKER_HOST, not against a socket mount; see the header + compose).
ARG DOCKER_CLI_VERSION=27.5.1
RUN curl -fsSL "https://download.docker.com/linux/static/stable/x86_64/docker-${DOCKER_CLI_VERSION}.tgz" \
        | tar -xz --strip-components=1 -C /usr/local/bin docker/docker \
    && chmod +x /usr/local/bin/docker
# Note: x86_64 static binary. For arm64 (e.g. Apple Silicon VMs), download the
# matching tgz or build the CLI from the daemon's package manager.
COPY --from=rust-builder /app/target/release/prepass-worker /usr/local/bin/prepass-worker
# Named volumes mounted here at runtime; ownership inherited by the fresh
# volume (same pattern as the api image). The uid/gid-1000 worker must
# create per-run dirs under /data/staging and read /data/sources.
RUN mkdir -p /data/staging /data/sources && chown -R 1000:1000 /data
ENV HOME=/tmp
ENV WORKER_HEARTBEAT_FILE=/tmp/prepass-worker-heartbeat
COPY docker/healthcheck-worker.sh /usr/local/bin/healthcheck-worker.sh
RUN chmod +x /usr/local/bin/healthcheck-worker.sh
# Drop to the unprivileged user only AFTER the last root-owned build step
# (the chmod above needs root; a root-owned 0755 script cannot be chmodded
# by uid 1000).
USER prepass
CMD ["prepass-worker"]
HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD ["/usr/local/bin/healthcheck-worker.sh"]
