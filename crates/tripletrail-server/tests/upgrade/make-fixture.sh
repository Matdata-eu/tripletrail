#!/usr/bin/env bash
# Writes the upgrade fixture of one release (#431): a dataset that release's own binary loaded
# from input.trig and served once, so its store, spatial and full-text indexes and routing
# network are on disk as that release writes them, and the answers it gave to queries/*.rq.
#
#   tests/upgrade/make-fixture.sh 0.2.0 path/to/tripletrail-0.2.0 [OUT]
#
# Run it from any directory with the release binary. The release workflow runs it on the
# Linux binary it built after each tag and opens a pull request with the result (#518); by
# hand, build the binary from the tag
# (`git worktree add /tmp/tt-v0.2.0 v0.2.0 && cargo build --release -p tripletrail-server`).
# It writes tests/upgrade/fixtures/<version>/ (the location `data/` and the answers
# `expected/`), replacing what was there, and the release's line in formats.tsv.
# tests/upgrade_in_place.rs then opens every fixture with the current code. With OUT it writes
# there instead and leaves formats.tsv alone (the forward check, .github/scripts/upgrade-forward.sh).
#
# From 0.3.0 the dataset is written in two sessions, so the fixture holds what a store keeps
# after writes too (#518): the second (writes.ru) adds new terms and a polygon of more than 64
# bytes, and removes quads of the first checkpoint, so the second checkpoint has a second
# dictionary piece (dict-1.bin) and a second geometry file with a saved box (geoms-1.bin). Runs
# of added and removed quads beside a segment are kept only for permutations of 16M quads or
# more, which a fixture this small cannot have. None of the writes is a station's label or
# geometry, a track or a junction, so the answers the test checks after its own writes stay the
# same.
set -euo pipefail

usage="usage: make-fixture.sh VERSION TRIPLETRAIL_BINARY [OUT]"
version=${1:?$usage}
bin=$(realpath "${2:?$usage}")
here=$(cd "$(dirname "$0")" && pwd)
out=${3:-"$here/fixtures/$version"}
port=${PORT:-17931}

"$bin" --version | grep -q " $version\b" || {
  echo "$bin is not TripleTrail $version: $("$bin" --version)" >&2
  exit 1
}

rm -rf "$out"
mkdir -p "$out/expected"
"$bin" load --location "$out/data" --dataset kg "$here/input.trig"

serve() {
  "$bin" serve --location "$out/data" --dataset kg --bind "127.0.0.1:$port" --no-warm-up 2>"$out/serve.log" &
  server=$!
  trap 'kill $server 2>/dev/null || true' EXIT
  # Until the dataset is open (a debug build takes a while), for at most a minute.
  for _ in $(seq 600); do
    curl -sf "http://127.0.0.1:$port/\$/ready" >/dev/null && return
    kill -0 $server 2>/dev/null || break
    sleep 0.1
  done
  cat "$out/serve.log" >&2
  echo "make-fixture.sh: $bin serve did not get ready" >&2
  exit 1
}

# Stop it as an operator would, so it closes the store and writes what it keeps.
stop() {
  kill -INT $server
  wait $server || true
  trap - EXIT
}

serve
curl -sS --fail-with-body "http://127.0.0.1:$port/kg/update" --data-urlencode "update@$here/writes.ru" >/dev/null
stop

serve

# Each query once: the first search builds the full-text index, the first route the named
# network, the first spatial filter the spatial index, all of which the server keeps on disk.
for q in "$here"/queries/*.rq; do
  name=$(basename "$q" .rq)
  curl -sf "http://127.0.0.1:$port/kg/query" -H 'Accept: text/csv' \
    --data-urlencode "query@$q" | tr -d '\r' >"$out/expected/$name.csv"
done

stop
rm -f "$out/serve.log" "$out/data/LOCK" "$out/data/"*/LOCK
# Git keeps no empty folders: leave none, so the test opens what a checkout has.
find "$out" -type d -empty -delete
echo "$version" >"$out/VERSION"
if [ -z "${3:-}" ]; then
  # The release's store format, for tests/upgrade_in_place.rs.
  format=$(cat "$out/data/kg/FORMAT")
  { grep -v "^$version	" "$here/formats.tsv" || true; printf '%s\t%s\n' "$version" "$format"; } >"$here/formats.tsv.new"
  mv "$here/formats.tsv.new" "$here/formats.tsv"
fi
du -sh "$out"
