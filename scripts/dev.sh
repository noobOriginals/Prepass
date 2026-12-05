#!/bin/sh
# Start the API and judge worker on the host. Ctrl-C stops both.
# Frontend is started separately with `make dev-web`.
set -eu

pids=
trap 'for p in $pids; do kill "$p" 2>/dev/null || true; done; wait 2>/dev/null || true' EXIT

cargo run -p prepass-worker &
pids="$pids $!"

cargo run -p prepass-api &
pids="$pids $!"

wait
