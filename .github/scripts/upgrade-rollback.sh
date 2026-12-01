#!/usr/bin/env bash
# The rollback check (#517): this build upgrades the previous release's dataset as it opens it
# (serve --upgrade auto, keeping a restore point), `store rollback` makes the restore point
# current again, and the previous release's own binary then opens the dataset and answers as
# it did when it wrote it. The dataset is the release's upgrade fixture
# (crates/tripletrail-server/tests/upgrade/fixtures/<version>/), with its stats.bin marked as
# of an older version so that there is an upgrade to roll back even when every file of the
# release is current.
#
#   .github/scripts/upgrade-rollback.sh PREVIOUS_BINARY CURRENT_BINARY
set -euo pipefail

usage="usage: upgrade-rollback.sh PREVIOUS_BINARY CURRENT_BINARY"
prev=$(realpath "${1:?$usage}")
cur=$(realpath "${2:?$usage}")
root=$(cd "$(dirname "$0")/../.." && pwd)
upgrade="$root/crates/tripletrail-server/tests/upgrade"
port=${PORT:-17933}

version_of() { "$1" --version | grep -oE '[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?' | head -1; }
prev_version=$(version_of "$prev")
fixture="$upgrade/fixtures/$prev_version"
# The release workflow adds a release's fixture in a pull request of its own after the tag.
[ -d "$fixture/data" ] || {
  echo "::warning::no upgrade fixture of $prev_version yet ($fixture): rollback check skipped"
  exit 0
}

work=$(mktemp -d)
server=
trap '[ -n "$server" ] && kill $server 2>/dev/null; rm -rf "$work"' EXIT
cp -r "$fixture/data" "$work/data"
generation=$(cat "$work/data/kg/CURRENT")
printf 'OXGSSTA1' | dd of="$work/data/kg/checkpoint-$generation/stats.bin" bs=1 count=8 conv=notrunc status=none

# Serves the dataset with BINARY until it is ready; extra arguments go to serve.
serve() {
  local bin=$1
  shift
  "$bin" serve --location "$work/data" --dataset kg --bind "127.0.0.1:$port" --no-warm-up "$@" 2>"$work/serve.log" &
  server=$!
  for _ in $(seq 600); do
    curl -sf "http://127.0.0.1:$port/\$/ready" >/dev/null && return
    kill -0 $server 2>/dev/null || break
    sleep 0.1
  done
  cat "$work/serve.log" >&2
  echo "::error::$bin serve did not get ready"
  exit 1
}

stop() {
  kill -INT $server
  wait $server || true
  server=
}

serve "$cur"
stop
grep -q "upgrade:" "$work/serve.log" || {
  cat "$work/serve.log" >&2
  echo "::error::this build did not upgrade the dataset of $prev_version"
  exit 1
}
"$cur" store rollback --location "$work/data" --dataset kg

serve "$prev"
failed=0
for q in "$upgrade"/queries/*.rq; do
  name=$(basename "$q" .rq)
  got=$(curl -sf "http://127.0.0.1:$port/kg/query" -H 'Accept: text/csv' --data-urlencode "query@$q" | tr -d '\r') || got="(no answer)"
  if [ "$got" != "$(cat "$fixture/expected/$name.csv")" ]; then
    echo "::error::$prev_version answers $name otherwise after the rollback"
    diff <(cat "$fixture/expected/$name.csv") <(printf '%s\n' "$got") || true
    failed=1
  else
    echo "$name: as $prev_version answered"
  fi
done
stop
exit $failed
