#!/usr/bin/env bash
# Prepass production backup (Phase 16) — pg_dump + sources-volume tar + manifest.
#
# Artifacts (timestamped, flat in DEST — default ./backups, gitignored):
#   prepass-dump-<UTC stamp>.sql.gz      pg_dump of the `prepass` database
#   prepass-sources-<UTC stamp>.tar.gz   tar of the sources named volume
#   prepass-manifest-<UTC stamp>.txt     versions, row counts, sha256s, sizes
#
# Permissions (review M5): DEST must be private — the dump contains Argon2
# hashes, emails and handles; the sources tar contains user code. The script
# runs under `umask 077` and additionally chmods the dest dir to 700 and every
# artifact to 600, so even pre-existing loose dirs/files end up tight.
#
# How it works — no host-bound paths (AGENTS.md §1):
#   - pg_dump runs INSIDE the compose postgres container (credentials from
#     deploy/.env, the same file the stack reads). The stack's postgres is
#     started if it is not running; the dump is a consistent snapshot, so no
#     downtime is needed.
#   - The sources tar reads the NAMED volume `prepass-sources` through a
#     throwaway container (`docker run --rm -v <volume>:/data:ro ... tar`) —
#     never a host path.
#   - Redis queue state is deliberately NOT backed up: it is ephemeral
#     work-state (in-flight/queued jobs do not survive data loss — the
#     operational consequence is documented in docs/DEPLOY.md
#     "Backups & restore").
#
# Usage: ./scripts/backup.sh [DEST]        (or: make backup DEST=./backups)
set -euo pipefail

# Permissions guarantee (review M5): everything created from here on is
# private by default (dest dir 700, artifacts 600 — see the header). The
# explicit chmods below additionally tighten pre-existing loose dirs/files.
umask 077

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

COMPOSE="docker compose -f deploy/docker-compose.yml"
SOURCES_VOLUME="prepass-sources"
# Keep in sync with deploy/docker-compose.yml (digest-pinned postgres:16-alpine):
# its alpine base provides busybox tar for the volume read — no extra image
# is pulled, and the pinned postgres image is guaranteed present whenever the
# stack has run.
TAR_IMAGE="postgres:16-alpine@sha256:f2f98726820d0342055351c6e9d36e705f5bfffb3dd53ff556325114b08afb6d"
# Tables whose row counts go into the manifest (all tables in migrations/).
TABLES="users statements subtasks submissions judge_runs subtask_results scores curation_requests rate_limit_configs audit_events"

DEST="${1:-}"
DEST="${DEST:-./backups}"

step() { printf '\n→ %s\n' "$*"; }
fail() { printf '\n✗ %s\n' "$*" >&2; exit 1; }

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

command -v docker >/dev/null 2>&1 || fail "docker is required (the backup reads the compose stack's volumes)"
[ -f deploy/.env ] || fail "deploy/.env is missing — copy deploy/.env.example to deploy/.env and set POSTGRES_PASSWORD + JWT_SECRET (see docs/DEPLOY.md)"

# Credentials for pg_dump — the same env file the compose stack reads.
set -a
# shellcheck disable=SC1091
. deploy/.env
set +a
: "${POSTGRES_PASSWORD:?POSTGRES_PASSWORD must be set in deploy/.env}"

step "ensuring the stack's postgres is running"
$COMPOSE up -d postgres >/dev/null
for _ in $(seq 1 60); do
  if $COMPOSE exec -T postgres pg_isready -U prepass -d prepass >/dev/null 2>&1; then break; fi
  sleep 1
done
$COMPOSE exec -T postgres pg_isready -U prepass -d prepass >/dev/null 2>&1 \
  || fail "postgres never became ready (check: make deploy-logs)"

TS="$(date -u +%Y%m%dT%H%M%SZ)"
mkdir -p "$DEST"
chmod 700 "$DEST"
DUMP="$DEST/prepass-dump-$TS.sql.gz"
SOURCES="$DEST/prepass-sources-$TS.tar.gz"
MANIFEST="$DEST/prepass-manifest-$TS.txt"

step "pg_dump (inside the postgres container) → $DUMP"
# The if-wrap matters: under `set -euo pipefail` a failing pipeline exits
# BEFORE the empty-check below could clean up, leaving a partial artifact in
# DEST. Catching the pipeline failure here removes it instead.
if ! $COMPOSE exec -T postgres pg_dump -U prepass -d prepass | gzip > "$DUMP"; then
  rm -f "$DUMP"
  fail "pg_dump failed — aborting (partial artifact removed)"
fi
# Exit 0 but zero bytes means the pipe died silently — same treatment: never
# ship a zero-byte "backup".
if [ ! -s "$DUMP" ]; then
  rm -f "$DUMP"
  fail "pg_dump produced an empty dump — aborting (partial artifact removed)"
fi
chmod 600 "$DUMP"

step "tar of the sources volume ($SOURCES_VOLUME) → $SOURCES"
if ! docker run --rm -v "$SOURCES_VOLUME:/data:ro" --entrypoint tar "$TAR_IMAGE" \
  -czf - -C /data . > "$SOURCES"; then
  rm -f "$SOURCES"
  fail "the sources tar failed — aborting (partial artifact removed)"
fi
if [ ! -s "$SOURCES" ]; then
  rm -f "$SOURCES"
  fail "the sources tar is empty — aborting (partial artifact removed)"
fi
chmod 600 "$SOURCES"

step "collecting versions, row counts and checksums"
GIT_COMMIT="$(git -C "$ROOT" rev-parse --short HEAD 2>/dev/null || echo unknown)"
PG_DUMP_VERSION="$($COMPOSE exec -T postgres pg_dump --version 2>/dev/null | head -1 || echo unknown)"

ROW_COUNTS=""
for t in $TABLES; do
  n="$($COMPOSE exec -T postgres psql -U prepass -d prepass -tAc "SELECT count(*) FROM $t" 2>/dev/null || echo '?')"
  ROW_COUNTS="$ROW_COUNTS
row_counts.$t=$n"
done

# File count from the artifact itself (not the volume) — verifies the tar.
SOURCE_FILES="$(tar -tzf "$SOURCES" 2>/dev/null | grep -cv '/$' || true)"
SOURCE_FILES="${SOURCE_FILES:-0}"

DUMP_SHA="$(sha256_of "$DUMP")"
SOURCES_SHA="$(sha256_of "$SOURCES")"
DUMP_BYTES="$(wc -c < "$DUMP" | tr -d ' ')"
SOURCES_BYTES="$(wc -c < "$SOURCES" | tr -d ' ')"

{
  echo "created_utc=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "prepass_git_commit=$GIT_COMMIT"
  echo "pg_dump_version=$PG_DUMP_VERSION"
  echo "sources_volume=$SOURCES_VOLUME"
  echo "tar_image=$TAR_IMAGE"
  echo "sources_file_count=$SOURCE_FILES"
  echo "dump_file=$(basename "$DUMP")"
  echo "dump_bytes=$DUMP_BYTES"
  echo "dump_sha256=$DUMP_SHA"
  echo "sources_file=$(basename "$SOURCES")"
  echo "sources_bytes=$SOURCES_BYTES"
  echo "sources_sha256=$SOURCES_SHA"
  # shellcheck disable=SC2086 # intentional multi-line expansion
  echo "$ROW_COUNTS" | sed '/^$/d'
} > "$MANIFEST"
chmod 600 "$MANIFEST"

step "✓ backup complete"
cat "$MANIFEST"
printf '\nartifacts in: %s\n' "$DEST"