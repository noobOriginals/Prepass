#!/bin/sh
# Worker liveness check for the production compose stack.
# The worker refreshes this file every heartbeat interval (~1s). Fail unless
# the file exists and is fresh (<120s) — i.e. the loop is still alive.
hb_file=/tmp/prepass-worker-heartbeat
hb=$(cat "$hb_file" 2>/dev/null) || exit 1
[ -n "$hb" ] || exit 1
now=$(date +%s)
# numeric comparison — both sides are digits; non-numeric hb fails below
hb_int=$((hb)) 2>/dev/null || exit 1
now_int=$((now)) 2>/dev/null || exit 1
diff=$((now_int - hb_int))
[ "$diff" -ge 0 ] && [ "$diff" -lt 120 ] || exit 1
exit 0
