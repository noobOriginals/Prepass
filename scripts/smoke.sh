#!/usr/bin/env bash
# Prepass end-to-end production smoke test (Phase 8 acceptance gate).
#
# Exercises the full flow against the running production stack (default
# http://127.0.0.1:8080 — see deploy/.env WEB_PORT):
#   register → create + publish statement → upload a trivial solution →
#   judge → results show 100% with all verdicts correct.
#
# Requires: curl, jq, and a stack running via `make deploy-up` (with the
# sandbox images available — the worker pulls on demand).
#
# Env: SMOKE_BASE_URL (default http://127.0.0.1:8080)
#      SMOKE_TIMEOUT (seconds to wait for the submission to be scored; default 180)
set -euo pipefail

BASE_URL="${SMOKE_BASE_URL:-http://127.0.0.1:8080}"
TIMEOUT="${SMOKE_TIMEOUT:-180}"
EMAIL="smoke-$(date +%s)@example.com"
HANDLE="smoke$(date +%s)"
PASSWORD="smoke-password-$(date +%s)"

step()  { printf '\n→ %s\n' "$*"; }
fail()  { printf '\n✗ %s\n' "$*" >&2; exit 1; }

step "waiting for the API at $BASE_URL"
for i in $(seq 1 60); do
  if curl -fsS "$BASE_URL/health" >/dev/null 2>&1; then break; fi
  sleep 1
done
curl -fsS "$BASE_URL/health" >/dev/null \
  || fail "API at $BASE_URL never became healthy (check: make deploy-up, make deploy-logs)"
step "API healthy — checking readiness"
curl -fsS "$BASE_URL/health/ready"
echo

step "checking the SPA is served at /"
SPA_BODY="$(curl -fsS "$BASE_URL/")"
case "$SPA_BODY" in
  *index*|*'<title'*|*'<body'*) ;;
  *) fail "expected the SPA shell at / (got: ${SPA_BODY:0:200})" ;;
esac
echo "  served the built SPA ✓"

# Phase 34: the CSP hash verification IN THE PRODUCTION BUILD — the stack's
# API serves the container-built SPA with STATIC_DIR set, so the hashed
# inline boot script (Phase 10) must be active: script-src carries the
# 'sha256-…' source expressions and 'unsafe-inline' is gone. The deep check
# recomputes every inline script's hash independently (the same algorithm
# the API uses — sha256 + base64 over the entity-decoded bytes the browser
# hashes) and asserts the header covers each one. (The local-build unit pin
# lives in apps/api/tests/csp.rs; this is the production-stack verification.)
step "verifying the CSP hash in the production build"
CSP_HEADER="$(curl -fsS -D - -o /dev/null "$BASE_URL/" | tr -d '\r' \
  | grep -i '^content-security-policy:' | head -1 | sed 's/^[^:]*: *//')"
[ -n "$CSP_HEADER" ] || fail "no Content-Security-Policy header on /"
case "$CSP_HEADER" in
  *"script-src 'self' 'sha256-"*) ;;
  *) fail "script-src must carry the hashed boot script (Phase 10): $CSP_HEADER" ;;
esac
# Scope the 'unsafe-inline' check to the script-src DIRECTIVE — style-src
# legitimately keeps 'unsafe-inline' (SvelteKit's inline styles; the csp.rs
# module never drops it). Only script-src must shed it once the boot scripts
# are hashed.
SCRIPT_SRC="$(printf '%s' "$CSP_HEADER" | tr ';' '\n' | grep -i '^[[:space:]]*script-src' | head -1)"
case "$SCRIPT_SRC" in
  *"'unsafe-inline'"*) fail "script-src must drop 'unsafe-inline' for the built SPA: $SCRIPT_SRC" ;;
esac
curl -fsS "$BASE_URL/" | python3 -c '
import sys, hashlib, base64, re, html
html_text = sys.stdin.read()
csp = sys.argv[1]
# Only the BARE <script> tags are inline (the external module script carries
# attributes and rides script-src '"'"'self'"'"' — never hashed).
scripts = re.findall(r"<script>(.*?)</script>", html_text, re.S)
if not scripts:
    sys.exit("no inline <script> found in the served index.html")
for src in scripts:
    decoded = html.unescape(src)  # the browser hashes the decoded text
    h = base64.b64encode(hashlib.sha256(decoded.encode()).digest()).decode()
    if f"sha256-{h}" not in csp:
        sys.exit(f"inline boot script not covered by the CSP hash: sha256-{h}")
print(f"  {len(scripts)} inline script(s) — all covered by the CSP hash")
' "$CSP_HEADER" || fail "CSP hash verification failed"
echo "  CSP hash verified in the production build ✓"

step "registering a fresh user ($EMAIL)"
REGISTER="$(curl -fsS -X POST "$BASE_URL/api/auth/register" \
  -H 'Content-Type: application/json' \
  -d "{\"email\":\"$EMAIL\",\"password\":\"$PASSWORD\",\"handle\":\"$HANDLE\"}")" \
  || fail "register request failed"
TOKEN="$(echo "$REGISTER" | jq -r '.token')"
[ -n "$TOKEN" ] && [ "$TOKEN" != "null" ] || fail "register response has no token: $REGISTER"
echo "  registered + got token ✓"

step "creating a statement (python, stdin → echo)"
# The title carries a per-run timestamp: the Phase 20 quality lint BLOCKS
# publishing a duplicate title, and the production volume persists between
# runs (CI wipes it with `down -v`, local runs do not) — a fixed title made
# every second smoke run on a dirty volume 400 at the publish gate. Same
# per-run-identity philosophy as the e2e helpers.
CREATE="$(curl -fsS -X POST "$BASE_URL/api/statements" \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{
    "title": "Smoke test '"$(date +%s)"'",
    "statement_md": "Read a line from stdin and echo it back.",
    "language": "python",
    "io_mode": "stdin",
    "subtasks": [
      {
        "is_example": true,
        "input_text": "hello\\n",
        "expected_output": "hello\\n",
        "time_target_ms": 1000,
        "time_limit_ms": 5000,
        "memory_limit_mb": 256,
        "comparison": "exact"
      },
      {
        "is_example": false,
        "input_text": "hidden-world\\n",
        "expected_output": "hidden-world\\n",
        "time_target_ms": 1000,
        "time_limit_ms": 5000,
        "memory_limit_mb": 256,
        "comparison": "exact"
      }
    ]
  }')" || fail "create statement failed"
SLUG="$(echo "$CREATE" | jq -r '.slug')"
[ -n "$SLUG" ] && [ "$SLUG" != "null" ] || fail "create response has no slug: $CREATE"
echo "  created draft: $SLUG ✓"

step "publishing the statement"
curl -fsS -X POST "$BASE_URL/api/author/statements/$SLUG/publish" \
  -H "Authorization: Bearer $TOKEN" >/dev/null || fail "publish failed"
echo "  published ✓"

step "uploading a solution (read stdin, echo it back)"
TMPDIR_SMOKE="$(mktemp -d)"
trap 'rm -rf "$TMPDIR_SMOKE"' EXIT
cat > "$TMPDIR_SMOKE/solution.py" <<'PY'
import sys
print(sys.stdin.read().strip())
PY
SUBMIT="$(curl -fsS -X POST "$BASE_URL/api/statements/$SLUG/submissions" \
  -H "Authorization: Bearer $TOKEN" \
  -F "file=@$TMPDIR_SMOKE/solution.py;type=text/x-python")" \
  || fail "submit failed"
SUBMISSION_ID="$(echo "$SUBMIT" | jq -r '.id')"
[ -n "$SUBMISSION_ID" ] && [ "$SUBMISSION_ID" != "null" ] || fail "submit response has no id: $SUBMIT"
echo "  submission: $SUBMISSION_ID ✓"

step "waiting up to ${TIMEOUT}s for grading"
for i in $(seq 1 "$TIMEOUT"); do
  DETAIL="$(curl -fsS "$BASE_URL/api/submissions/$SUBMISSION_ID" -H "Authorization: Bearer $TOKEN")" \
    || { sleep 1; continue; }
  STATUS="$(echo "$DETAIL" | jq -r '.status')"
  if [ "$STATUS" = "scored" ]; then break; fi
  if [ "$STATUS" = "failed" ]; then fail "submission failed: $(echo "$DETAIL" | jq -r '.failure_reason')"; fi
  sleep 1
done
[ "${STATUS:-}" = "scored" ] || fail "submission did not reach scored within ${TIMEOUT}s (status: ${STATUS:-unknown})"

step "checking results"
AGG="$(echo "$DETAIL" | jq -r '.aggregate_pct')"
RESULTS="$(echo "$DETAIL" | jq -r '.results | length')"
WRONG="$(echo "$DETAIL" | jq -r '[.results[] | select(.verdict != "correct")] | length')"
echo "  aggregate: ${AGG}%  results: ${RESULTS} (wrong: ${WRONG})"
[ "$WRONG" = "0" ] || fail "not every graded subtask is correct"
[ "${AGG%.*}" = "100" ] || fail "expected 100% aggregate, got $AGG"

echo
echo "✓ smoke test passed — register → statement → publish → upload → scored → 100%"
