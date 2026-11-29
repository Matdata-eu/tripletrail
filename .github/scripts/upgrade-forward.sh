#!/usr/bin/env bash
# The forward check (#518): the previous release opens a dataset this build wrote, and answers
# as this build did. This build writes it as a fixture is made (tests/upgrade/make-fixture.sh:
# input.trig loaded, the second session's writes, the queries of tests/upgrade/queries), then
# the previous release serves a copy and answers the same queries.
#
#   .github/scripts/upgrade-forward.sh PREVIOUS_BINARY CURRENT_BINARY
#
# From 1.0, within one major version, it must: an older 1.x reads what a newer 1.x writes
# (docs/store-formats.md). Before 1.0, and across major versions, the previous release may
# refuse the dataset, but only as written by a newer TripleTrail, the refusal it gives a
# newer format; any other failure, and any other answer, fails the check.
set -euo pipefail

usage="usage: upgrade-forward.sh PREVIOUS_BINARY CURRENT_BINARY"
prev=$(realpath "${1:?$usage}")
cur=$(realpath "${2:?$usage}")
root=$(cd "$(dirname "$0")/../.." && pwd)
upgrade="$root/crates/tripletrail-server/tests/upgrade"
port=${PORT:-17932}

version_of() { "$1" --version | grep -oE '[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?' | head -1; }
prev_version=$(version_of "$prev")
cur_version=$(version_of "$cur")
prev_major=${prev_version%%.*}
cur_major=${cur_version%%.*}
if [ "$prev_major" -ge 1 ] && [ "$prev_major" = "$cur_major" ]; then
  strict=true
else
  strict=false
fi
echo "previous $prev_version, current $cur_version: must read it: $strict"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
PORT=$port "$upgrade/make-fixture.sh" "$cur_version" "$cur" "$work/written" >/dev/null
cp -r "$work/written/data" "$work/data"

"$prev" serve --location "$work/data" --dataset kg --bind "127.0.0.1:$port" --no-warm-up 2>"$work/serve.log" &
server=$!
ready=false
for _ in $(seq 600); do
  if curl -sf "http://127.0.0.1:$port/\$/ready" >/dev/null; then
    ready=true
    break
  fi
  kill -0 $server 2>/dev/null || break
  sleep 0.1
done

if ! $ready; then
  kill $server 2>/dev/null || true
  wait $server 2>/dev/null || true
  cat "$work/serve.log" >&2
  if grep -q "written by a newer TripleTrail" "$work/serve.log" && [ "$strict" = false ]; then
    echo "$prev_version refuses the dataset $cur_version wrote, as written by a newer TripleTrail: allowed before 1.0"
    exit 0
  fi
  echo "::error::$prev_version could not open the dataset $cur_version wrote"
  exit 1
fi

failed=0
for q in "$upgrade"/queries/*.rq; do
  name=$(basename "$q" .rq)
  got=$(curl -sf "http://127.0.0.1:$port/kg/query" -H 'Accept: text/csv' --data-urlencode "query@$q" | tr -d '\r') || got="(no answer)"
  if [ "$got" != "$(cat "$work/written/expected/$name.csv")" ]; then
    echo "::error::$prev_version answers $name otherwise than $cur_version did on its dataset"
    diff <(cat "$work/written/expected/$name.csv") <(printf '%s\n' "$got") || true
    failed=1
  else
    echo "$name: as $cur_version answered"
  fi
done
kill -INT $server
wait $server || true
exit $failed
