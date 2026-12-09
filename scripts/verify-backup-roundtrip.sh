#!/usr/bin/env bash
# Phase 16 acceptance: prove backup → restore fidelity WITHOUT touching live
# data (the dev/CI stack must survive the run).
#
# Design:
#   - The backup runs through the REAL scripts/backup.sh against the running
#     production stack (deploy/, project prepass-prod).
#   - A marker file is written into the sources volume first (unique content,
#     removed on every exit path), and — when the stack has submissions — one
#     real source file is checksummed before the backup.
#   - The DB dump is restored into a THROWAWAY database
#     (`prepass_roundtrip_verify`) in the SAME postgres container — the live
#     `prepass` database is only ever read.
#   - The sources tar is extracted into a temp dir and compared file-by-file:
#     full file list, marker content, known-file checksum.
#   - Row counts for every table + a content checksum of `users` must match
#     pre-backup vs restored.
#
# Everything created (throwaway database, temp dirs, marker file) is removed
# on every exit path; postgres is stopped again only if THIS script started
# it. Safe to run against a live stack and repeatedly.
#
# Usage: ./scripts/verify-backup-roundtrip.sh   (or: make verify-backup-roundtrip)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

COMPOSE="docker compose -f deploy/docker-compose.yml"
SOURCES_VOLUME="prepass-sources"
# Keep in sync with deploy/docker-compose.yml (digest-pinned postgres:16-alpine
# — busybox tar/find/sha256sum; same helper image as backup/restore).
TAR_IMAGE="postgres:16-alpine@sha256:f2f98726820d0342055351c6e9d36e705f5bfffb3dd53ff556325114b08afb6d"
ROUNDTRIP_DB="prepass_roundtrip_verify"
TABLES="users statements subtasks submissions judge_runs subtask_results scores curation_requests rate_limit_configs audit_events"
MARKER_DIR="roundtrip-verify"

step() { printf '\n→ %s\n' "$*"; }
fail() { printf '\n✗ %s\n' "$*" >&2; exit 1; }

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

psql_live()  { $COMPOSE exec -T postgres psql -U prepass -d prepass -tAc "$1" 2>/dev/null; }
psql_rt()    { $COMPOSE exec -T postgres psql -U prepass -d "$ROUNDTRIP_DB" -tAc "$1" 2>/dev/null; }

# Row counts + a content checksum of `users` (row-text md5, ordered by id).
count_snapshot() { # $1 = "live" | "rt"
  local out="" t n
  for t in $TABLES; do
    if [ "$1" = "live" ]; then n="$(psql_live "SELECT count(*) FROM $t" || echo '?')"
    else n="$(psql_rt "SELECT count(*) FROM $t" || echo '?')"; fi
    out="$out$t=$n "
  done
  echo "$out"
}
users_checksum() { # $1 = "live" | "rt"
  local q="SELECT COALESCE(md5(string_agg((u)::text, ',' ORDER BY u.id)), 'empty') FROM users u"
  if [ "$1" = "live" ]; then psql_live "$q"; else psql_rt "$q"; fi
}

command -v docker >/dev/null 2>&1 || fail "docker is required"

# --- 0. deploy/.env (throwaway render if missing; NEVER overwrite) -------------
if [ ! -f deploy/.env ]; then
  step "deploy/.env missing — rendering throwaway values (gitignored; CI does the same)"
  command -v openssl >/dev/null 2>&1 || fail "openssl is required to render deploy/.env"
  (
    umask 077
    printf 'POSTGRES_PASSWORD=%s\nJWT_SECRET=%s\n' \
      "$(openssl rand -hex 16)" "$(openssl rand -hex 32)" > deploy/.env
  )
fi
set -a
# shellcheck disable=SC1091
. deploy/.env
set +a
: "${POSTGRES_PASSWORD:?POSTGRES_PASSWORD must be set in deploy/.env}"

# --- 1. postgres up (remember whether WE started it) -----------------------------
STARTED_POSTGRES=0
if ! $COMPOSE ps --status running --services 2>/dev/null | grep -qx postgres; then
  STARTED_POSTGRES=1
  step "starting the stack's postgres (this script will stop it again at the end)"
  $COMPOSE up -d postgres >/dev/null
fi
for _ in $(seq 1 60); do
  if $COMPOSE exec -T postgres pg_isready -U prepass -d prepass >/dev/null 2>&1; then break; fi
  sleep 1
done
$COMPOSE exec -T postgres pg_isready -U prepass -d prepass >/dev/null 2>&1 \
  || fail "postgres never became ready (check: make deploy-logs)"
# The round-trip is only meaningful against a migrated stack — fail loudly
# instead of "passing" trivially against an empty database.
psql_live "SELECT count(*) FROM users" >/dev/null \
  || fail "the live stack has no migrated 'prepass' database — run 'make deploy-up' (or 'make e2e') first"

# --- 2. temp areas + cleanup trap ---------------------------------------------------
TMP_BACKUP="$(mktemp -d "${TMPDIR:-/tmp}/prepass-roundtrip-backup.XXXXXX")"
TMP_STG="$(mktemp -d "${TMPDIR:-/tmp}/prepass-roundtrip-extract.XXXXXX")"

cleanup() {
  # Best-effort on every exit path — never mask the real exit status.
  $COMPOSE exec -T postgres psql -U prepass -d postgres -q \
    -c "DROP DATABASE IF EXISTS $ROUNDTRIP_DB" >/dev/null 2>&1 || true
  docker run --rm -v "$SOURCES_VOLUME:/data" --entrypoint sh "$TAR_IMAGE" \
    -c "rm -rf /data/$MARKER_DIR" >/dev/null 2>&1 || true
  rm -rf "$TMP_BACKUP" "$TMP_STG" 2>/dev/null || true
  if [ "$STARTED_POSTGRES" = "1" ]; then
    $COMPOSE stop postgres >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

# --- 3. marker file + known-file checksum (pre-backup state) ------------------------
step "writing a marker file into the sources volume (removed at the end)"
MARKER_CONTENT="prepass-roundtrip-verify-$(date -u +%Y%m%dT%H%M%SZ)-$$"
docker run --rm -v "$SOURCES_VOLUME:/data" --entrypoint sh "$TAR_IMAGE" -c \
  "mkdir -p /data/$MARKER_DIR && printf '%s\n' '$MARKER_CONTENT' > /data/$MARKER_DIR/marker.txt && chown -R 1000:1000 /data/$MARKER_DIR"

KNOWN_REL="$(docker run --rm -v "$SOURCES_VOLUME:/data:ro" --entrypoint sh "$TAR_IMAGE" \
  -c 'find /data/submissions -type f -name "source.*" 2>/dev/null | head -1' | sed 's|^/data/||' || true)"
if [ -n "$KNOWN_REL" ]; then
  KNOWN_SHA_BEFORE="$(docker run --rm -v "$SOURCES_VOLUME:/data:ro" --entrypoint sha256sum "$TAR_IMAGE" "/data/$KNOWN_REL" | awk '{print $1}')"
  step "known source file: $KNOWN_REL (sha256 ${KNOWN_SHA_BEFORE:0:12}…)"
else
  KNOWN_SHA_BEFORE=""
  step "no submissions/*/source.* in the sources volume — marker file only (fresh stack)"
fi

step "snapshotting live row counts + users checksum"
COUNTS_BEFORE="$(count_snapshot live)"
USERS_BEFORE="$(users_checksum live)"
printf '   %s\n' "$COUNTS_BEFORE"

# --- 4. the real backup ---------------------------------------------------------------
step "running scripts/backup.sh → $TMP_BACKUP"
./scripts/backup.sh "$TMP_BACKUP" >/dev/null

shopt -s nullglob
dumps=( "$TMP_BACKUP"/prepass-dump-*.sql.gz )
[ "${#dumps[@]}" -gt 0 ] || fail "backup.sh produced no dump"
DUMP="${dumps[$((${#dumps[@]} - 1))]}"
STAMP="${DUMP##*prepass-dump-}"; STAMP="${STAMP%.sql.gz}"
SOURCES="$TMP_BACKUP/prepass-sources-$STAMP.tar.gz"
[ -f "$SOURCES" ] || fail "backup.sh produced no sources tar"

# --- 5. restore the dump into the THROWAWAY database ------------------------------------
step "restoring the dump into throwaway database '$ROUNDTRIP_DB' (live DB untouched)"
$COMPOSE exec -T postgres psql -U prepass -d postgres -v ON_ERROR_STOP=1 -q \
  -c "DROP DATABASE IF EXISTS $ROUNDTRIP_DB" \
  -c "CREATE DATABASE $ROUNDTRIP_DB"
gunzip -c "$DUMP" | $COMPOSE exec -T postgres psql -U prepass -d "$ROUNDTRIP_DB" \
  -v ON_ERROR_STOP=1 -q

COUNTS_AFTER="$(count_snapshot rt)"
USERS_AFTER="$(users_checksum rt)"
printf '   %s\n' "$COUNTS_AFTER"
[ "$COUNTS_BEFORE" = "$COUNTS_AFTER" ] || fail "row counts differ after restore:
   before: $COUNTS_BEFORE
   after:  $COUNTS_AFTER"
[ "$USERS_BEFORE" = "$USERS_AFTER" ] || fail "users content checksum differs after restore:
   before: $USERS_BEFORE
   after:  $USERS_AFTER"
step "✓ database fidelity: row counts + users checksum identical"

# --- 6. extract the sources tar and compare -----------------------------------------------
step "extracting the sources tar into a temp dir and comparing"
# Extract the gzip FILE directly (tar decompresses) — never `gunzip -c | tar`
# (double-decompression: tar would choke on already-plain data).
tar -xzf "$SOURCES" -C "$TMP_STG"

VOL_LIST="$(docker run --rm -v "$SOURCES_VOLUME:/data:ro" --entrypoint sh "$TAR_IMAGE" \
  -c 'cd /data && find . -type f | sort')"
STG_LIST="$(cd "$TMP_STG" && find . -type f | sort)"
if [ "$VOL_LIST" != "$STG_LIST" ]; then
  diff <(printf '%s\n' "$VOL_LIST") <(printf '%s\n' "$STG_LIST") >&2 || true
  fail "sources file lists differ (volume vs restored tar) — note: a submission
   arriving DURING the backup window legitimately adds volume files that are
   not in the tar; re-run against a quiet stack to confirm"
fi
step "✓ file list identical ($(printf '%s\n' "$VOL_LIST" | grep -c . || true) file(s))"

MARKER_AFTER="$(cat "$TMP_STG/$MARKER_DIR/marker.txt" 2>/dev/null || true)"
[ "$MARKER_AFTER" = "$MARKER_CONTENT" ] || fail "marker file content mismatch after extraction"
step "✓ marker file survived the round-trip"

if [ -n "$KNOWN_REL" ]; then
  KNOWN_SHA_AFTER="$(sha256_of "$TMP_STG/$KNOWN_REL")"
  [ "$KNOWN_SHA_BEFORE" = "$KNOWN_SHA_AFTER" ] \
    || fail "known source file checksum differs: $KNOWN_REL"
  step "✓ known source file checksum identical ($KNOWN_REL)"
fi

printf '\n'
step "✓ ROUND-TRIP VERIFIED — backup → restore fidelity proven (live data untouched; cleanup ran)"