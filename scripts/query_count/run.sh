#!/usr/bin/env bash
# Count the D1 statements and serial D1 rounds per Mastodon API request on a
# seeded local database (`cf dev --mode query-count` builds the worker with
# the dev profile):
#   bash scripts/query_count/run.sh            # the table
#   bash scripts/query_count/run.sh "POST"     # plus the SQL of rows matching a regex
#   DELAY=5 bash scripts/query_count/run.sh    # hold each D1 call back 5 ms; adds LATENCY_ROW|label|ms
#   SHAPE=1 bash scripts/query_count/run.sh    # plus normalized response bodies
#   NOISE=20000 bash scripts/query_count/run.sh  # first add unrelated rows (noise.sql)
#   SCENARIO=streaming bash scripts/query_count/run.sh  # streaming.mjs instead
#   SCENARIO=parity bash scripts/query_count/run.sh > a  # parity.mjs: responses and rows to diff across two builds
#   SCENARIO=sse bash scripts/query_count/run.sh  # sse.mjs: D1 polling without StreamHub
# Rows: QUERY_COUNT_ROW|label|status|items|statements|rounds|batches|after|
#   rows_read|rows_written|do_requests|queue_messages|kv_reads|kv_writes|workflows
# (statements and rounds before the response; `after` ran once it was sent;
# the billed columns are totals, deferred work included).
# tstodon prints the same rows from its query-count.bench.test.ts.
set -euo pipefail
repo="$(cd "$(dirname "$0")/../.." && pwd)"
here="$repo/scripts/query_count"
state="$(mktemp -d)"
port="${PORT:-8787}"
cf="$repo/node_modules/.bin/cf"
db="$(cd "$repo" && node --input-type=module -e \
  'console.log((await (await import("./scripts/lib/cloudflare_config.mjs")).instanceDatabase()).id)')"
cp "$here/entry.mjs" "$repo/crates/cfwdon-worker/build/query-count-entry.mjs"
cd "$repo"
"$cf" d1 migrations apply "$db" --local --persist-to "$state" > /dev/null
"$cf" d1 raw "$db" --local --persist-to "$state" --sql="$(cat "$here/seed.sql")" > /dev/null
if [ "${NOISE:-0}" -gt 0 ]; then
  "$cf" d1 raw "$db" --local --persist-to "$state" --sql="$(sed "s/@N@/$NOISE/g" "$here/noise.sql")" > /dev/null
fi
# `--mode query-count` swaps in entry.mjs (see cloudflare.config.ts).
# setsid gives the dev server its own process group so the trap stops all of
# it; macOS has no setsid, so there it falls back to the direct child.
hub=(); [ "${SCENARIO:-}" = sse ] && hub=(--var "QUERY_COUNT_NO_STREAM_HUB:1")
delay=(); [ -n "${DELAY:-}" ] && delay=(--var "QUERY_COUNT_DELAY_MS:$DELAY")
detach=(); command -v setsid > /dev/null && detach=(setsid)
WORKER_BUILD_PROFILE="${WORKER_BUILD_PROFILE:-dev}" "${detach[@]}" "$cf" dev --mode query-count -- \
  --persist-to "$state" --port "$port" \
  --var "INSTANCE_DOMAIN:localhost:$port" --var "AUTH0_AUDIENCE:https://localhost:$port" "${hub[@]}" "${delay[@]}" \
  > "$state/dev.log" 2>&1 &
pgid=$!
trap 'kill -- -"$pgid" 2>/dev/null || pkill -P "$pgid" 2>/dev/null || true' EXIT
for _ in $(seq 1 300); do
  curl -sf "localhost:$port/__qc" > /dev/null && break
  sleep 1
done
BASE="http://localhost:$port" VERBOSE="${1:-}" node "$here/${SCENARIO:-scenario}.mjs"
