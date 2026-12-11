# syntax=docker/dockerfile:1
# Prepass scoped Docker socket proxy — fronts /var/run/docker.sock with
# haproxy path-prefix ACLs (D-011 Option A). The worker reaches the Docker
# API through this container over the internal compose network (DOCKER_HOST);
# only THIS container mounts the socket, and the ACL env in
# deploy/docker-compose.yml scopes it to the sections the worker needs
# (containers/images/volumes/info; build/commit/swarm/secrets/networks/
# plugins/system/auth/... stay denied).
#
# Base image: Tecnativa/docker-socket-proxy (haproxy:lts-alpine + the ACL
# template), digest-pinned — multi-arch index digest, keep index digests when
# bumping (docs/DEPLOY.md §5). The base runs haproxy as root (needed to read
# the socket) via docker-entrypoint.sh, which seds the template below into
# /tmp/haproxy.cfg; entrypoint + CMD come from the base — do not redefine.
#
# Why a vendored template (docker/socket-proxy-haproxy.cfg.template): the
# upstream default `timeout client/server 10m` severs the worker's
# `docker wait` long-poll — that request blocks for the WHOLE container
# lifetime, and subtask time limits reach 1 h (apps/api MAX_TIME_MS =
# 3_600_000) plus the kill grace. The vendored template raises exactly those
# two timeouts to 2h; everything else is byte-identical to upstream
# (Apache-2.0 attribution + re-diff note live in the template header). On any
# base-image bump: re-diff the vendored template against upstream master.
FROM tecnativa/docker-socket-proxy:lts@sha256:fd2294f299284d272199257f0455ec0e80557c34d5cf2803ff3fc8b6562a4d99
COPY docker/socket-proxy-haproxy.cfg.template /usr/local/etc/haproxy/haproxy.cfg.template
