#!/usr/bin/env bash
# Prepass production restore (Phase 16) — DB dump + sources volume, with
# EXPLICIT confirmation. Never silent.
#
# Usage: ./scripts/restore.sh [DEST] [--yes]
#        (or: make restore DEST=./backups   — add YES=1 for non-interactive)
#
#   DEST   directory holding backup artifacts (default ./backups). The
#          newest COMPLETE pair is restored: prepass-dump-<stamp>.sql.gz +
#          prepass-sources-<stamp>.tar.gz (same stamp).
#   --yes  skip the interactive type-the-target confirmation (for cron/CI).
#          Without it the script refuses to run non-interactively.
#
# What it does (against the deploy/ production stack — project prepass-prod):
#   1. stops api + worker (no writes during the restore),
#   2. DROPs the `prepass` database schema and replays the dump,
#   3. wipes the sources named volume and untars the backup into it
#      (re-chowned to the api container's uid — the volume must stay
#      writable by the api service),
#   4. restarts redis + api + worker (the migrate service runs first — a dump
#      older than the running code gets forward-migrated; redis is brought up
#      explicitly because neither api nor worker declares depends_on redis —
#      for a full point-in-time rollback redeploy the matching commit,
#      docs/DEPLOY.md §12).
#
# The Redis queue state is NOT part of a backup (ephemeral by design — see
# docs/DEPLOY.md "Backups & restore"): submissions that were queued or
# in-flight at backup time are gone; the worker's startup reaper fails the
# ones stuck in compiling/running, and affected users resubmit.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

COMPOSE="docker compose -f deploy/docker-compose.yml"
SOURCES_VOLUME="prepass-sources"
# Keep in sync with deploy/docker-compose.yml (digest-pinned postgres:16-alpine,
# busybox tar/find) — same helper image as scripts/backup.sh.
TAR_IMAGE="postgres:16-alpine@sha256:f2f98726820d0342055351c6e9d36e705f5bfffb3dd53ff556325114b08afb6d"

usage() {
  sed -n '2,20p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

DEST=""
YES=0
for arg in "$@"; do
  case "$arg" in
    --yes|-y) YES=1 ;;
    -h|--help) usage; exit 0 ;;
    *) DEST="$arg" ;;
  esac
done
DEST="${DEST:-./backups}"

step() { printf '\n→ %s\n' "$*"; }
fail() { printf '\n✗ %s\n' "$*" >&2; exit 1; }

command -v docker >/dev/null 2>&1 || fail "docker is required (the restore drives the compose stack's volumes)"
[ -f deploy/.env ] || fail "deploy/.env is missing — copy deploy/.env.example to deploy/.env and set POSTGRES_PASSWORD + JWT_SECRET (see docs/DEPLOY.md)"
set -a
# shellcheck disable=SC1091
. deploy/.env
set +a
: "${POSTGRES_PASSWORD:?POSTGRES_PASSWORD must be set in deploy/.env}"

# --- 1. locate the newest COMPLETE backup pair ---------------------------------
shopt -s nullglob
dumps=( "$DEST"/prepass-dump-*.sql.gz )   # glob expansion is sorted — stamps sort chronologically
[ "${#dumps[@]}" -gt 0 ] || fail "no prepass-dump-*.sql.gz in $DEST — run a backup first (make backup DEST=$DEST)"
DUMP="${dumps[$((${#dumps[@]} - 1))]}"    # bash 3.2-compatible "last element"
STAMP="${DUMP##*prepass-dump-}"
STAMP="${STAMP%.sql.gz}"
SOURCES="$DEST/prepass-sources-$STAMP.tar.gz"
MANIFEST="$DEST/prepass-manifest-$STAMP.txt"
[ -f "$SOURCES" ] || fail "the newest dump ($STAMP) has no matching sources tar in $DEST — refusing to restore a partial backup"
# "Complete" = the full three-artifact contract (dump + tar + manifest) — the
# manifest carries the row counts/sha256s the restore displays, so a stamp
# missing any of the three is refused rather than half-restored.
[ -f "$MANIFEST" ] || fail "the newest dump ($STAMP) has no matching manifest in $DEST — refusing to restore a partial backup"

printf '\nwill restore:\n'
printf '   database: %s\n' "$DUMP"
printf '   storage:  %s (volume %s)\n' "$SOURCES" "$SOURCES_VOLUME"
printf '\nmanifest:\n'
sed 's/^/   /' "$MANIFEST"

# --- 2. postgres up + non-empty reconnaissance (read-only) ----------------------
step "ensuring the stack's postgres is running"
$COMPOSE up -d postgres >/dev/null
for _ in $(seq 1 60); do
  if $COMPOSE exec -T postgres pg_isready -U prepass -d prepass >/dev/null 2>&1; then break; fi
  sleep 1
done
$COMPOSE exec -T postgres pg_isready -U prepass -d prepass >/dev/null 2>&1 \
  || fail "postgres never became ready (check: make deploy-logs)"

DB_USERS="$($COMPOSE exec -T postgres psql -U prepass -d prepass -tAc "SELECT count(*) FROM users" 2>/dev/null || echo '?')"
VOL_NONEMPTY=0
if docker volume inspect "$SOURCES_VOLUME" >/dev/null 2>&1; then
  found="$(docker run --rm -v "$SOURCES_VOLUME:/data:ro" --entrypoint sh "$TAR_IMAGE" \
    -c 'find /data -mindepth 1 -print -quit' 2>/dev/null || true)"
  [ -n "$found" ] && VOL_NONEMPTY=1
fi

# --- 3. EXPLICIT confirmation — always required, never silent --------------------
printf '\n'
printf '⚠  RESTORE — target: the production stack (compose project "prepass-prod")\n'
printf '   the `prepass` database schema will be DROPPED and recreated from the dump.\n'
printf '   the %s volume will be WIPED and re-extracted from the sources tar.\n' "$SOURCES_VOLUME"
if [ "$DB_USERS" != "0" ] && [ "$DB_USERS" != "?" ]; then
  printf '   NON-EMPTY target: the database holds %s user(s) — existing data WILL BE OVERWRITTEN.\n' "$DB_USERS"
fi
if [ "$VOL_NONEMPTY" = "1" ]; then
  printf '   NON-EMPTY target: the sources volume holds files — they WILL BE OVERWRITTEN.\n'
fi
if [ "$YES" != "1" ]; then
  [ -t 0 ] || fail "non-interactive run without --yes — refusing to restore (use: make restore DEST=$DEST YES=1)"
  printf '\ntype prepass-prod to confirm: '
  read -r reply
  [ "$reply" = "prepass-prod" ] || fail "confirmation failed — nothing was changed"
else
  printf '\n--yes given — proceeding without the interactive prompt.\n'
fi

# --- 4. stop the writers ----------------------------------------------------------
step "stopping api + worker (no writes during the restore)"
$COMPOSE stop api worker >/dev/null 2>&1 || true

# --- 5. database -------------------------------------------------------------------
step "restoring the database dump"
$COMPOSE exec -T postgres psql -U prepass -d prepass -v ON_ERROR_STOP=1 -q \
  -c "DROP SCHEMA public CASCADE;" -c "CREATE SCHEMA public;"
gunzip -c "$DUMP" | $COMPOSE exec -T postgres psql -U prepass -d prepass -v ON_ERROR_STOP=1 -q
USERS_AFTER="$($COMPOSE exec -T postgres psql -U prepass -d prepass -tAc "SELECT count(*) FROM users")"
step "database restored (users: $USERS_AFTER)"

# --- 6. sources volume ----------------------------------------------------------------
step "restoring the sources volume"
# Wipe + extract in one throwaway container (as root), then hand the volume
# back to the api container's uid — docker/api.Dockerfile runs the API as
# uid 1000 (useradd --system --uid 1000 app); a root-owned volume would
# break every future upload.
# NOTE: the RAW gzip file goes into the container and busybox tar decompresses
# it (`tar -xzf -`) — do NOT `gunzip -c` on the host first, or tar tries to
# gunzip already-plain data ("invalid magic"). Caught by the real restore run.
docker run --rm -i \
  -v "$SOURCES_VOLUME:/data" \
  --entrypoint sh "$TAR_IMAGE" -c '
    set -e
    find /data -mindepth 1 -delete
    tar -xzf - -C /data
    chown -R 1000:1000 /data
  ' < "$SOURCES"
FILES_AFTER="$(docker run --rm -v "$SOURCES_VOLUME:/data:ro" --entrypoint sh "$TAR_IMAGE" \
  -c 'find /data -type f | wc -l' | tr -d ' ')"
step "sources volume restored ($FILES_AFTER file(s))"

# --- 7. bring the stack back -----------------------------------------------------------
step "restarting redis + api + worker (migrate runs first — forward-applies any newer migrations)"
# redis is listed EXPLICITLY: neither api nor worker declares depends_on redis
# in compose, so after a restore from a FULLY STOPPED stack (the documented
# §8.5 fresh-stack DR flow) the worker would crash-loop on "redis connection
# failed" without it. Caught by the reviewer executing §8.5 end-to-end.
$COMPOSE up -d redis api worker >/dev/null

printf '\n'
step "✓ restore complete"
cat <<EOF
Operational notes:
  - Redis queue state was NOT part of the backup (ephemeral by design):
    jobs queued/in-flight at backup time are gone. Submissions stuck in
    compiling/running are failed by the worker's startup reaper — affected
    users must resubmit. Scored history (Postgres) is intact.
  - The dump predates the running code? The migrate service forward-applied
    newer migrations on restart. For a full point-in-time rollback, redeploy
    the matching commit (docs/DEPLOY.md §12 "Upgrade & rollback").
  - Verify: curl -fsS http://127.0.0.1:8080/health/ready && make smoke
EOF