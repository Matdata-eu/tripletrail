#!/usr/bin/env bash
# Writes the upgrade fixture of one release (#431): a dataset that release's own binary loaded
# from input.trig and served once, so its store, spatial and full-text indexes and routing
# network are on disk as that release writes them, and the answers it gave to queries/*.rq.
#
#   tests/upgrade/make-fixture.sh 0.2.0 path/to/tripletrail-0.2.0
#
# Run it from any directory with the release binary (build it from the tag:
# `git worktree add /tmp/tt-v0.2.0 v0.2.0 && cargo build --release -p tripletrail-server`).
# It writes tests/upgrade/fixtures/<version>/ (the location `data/` and the answers
# `expected/`) and replaces what was there. tests/upgrade_in_place.rs then opens every fixture
# with the current code. A new release adds its own fixture with this one command.
set -euo pipefail

version=${1:?usage: make-fixture.sh VERSION TRIPLETRAIL_BINARY}
bin=$(realpath "${2:?usage: make-fixture.sh VERSION TRIPLETRAIL_BINARY}")
here=$(cd "$(dirname "$0")" && pwd)
out="$here/fixtures/$version"
port=${PORT:-17931}

"$bin" --version | grep -q " $version\b" || {
  echo "$bin is not TripleTrail $version: $("$bin" --version)" >&2
  exit 1
}

rm -rf "$out"
mkdir -p "$out/expected"
"$bin" load --location "$out/data" --dataset kg "$here/input.trig"

"$bin" serve --location "$out/data" --dataset kg --bind "127.0.0.1:$port" --no-warm-up 2>"$out/serve.log" &
server=$!
trap 'kill $server 2>/dev/null || true' EXIT
for _ in $(seq 100); do
  curl -sf "http://127.0.0.1:$port/\$/ping" >/dev/null && break
  sleep 0.1
done

# Each query once: the first search builds the full-text index, the first route the named
# network, the first spatial filter the spatial index, all of which the server keeps on disk.
for q in "$here"/queries/*.rq; do
  name=$(basename "$q" .rq)
  curl -sf "http://127.0.0.1:$port/kg/query" -H 'Accept: text/csv' \
    --data-urlencode "query@$q" | tr -d '\r' >"$out/expected/$name.csv"
done

# Stop it as an operator would, so it closes the store and writes what it keeps.
kill -INT $server
wait $server || true
trap - EXIT
rm -f "$out/serve.log" "$out/data/LOCK" "$out/data/"*/LOCK
# Git keeps no empty folders: leave none, so the test opens what a checkout has.
find "$out" -type d -empty -delete
echo "$version" >"$out/VERSION"
du -sh "$out"
