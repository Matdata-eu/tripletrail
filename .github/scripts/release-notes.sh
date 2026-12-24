#!/usr/bin/env bash
# Release notes for version $1 (e.g. 1.2.0), on standard output: the CHANGELOG.md section of
# that version, then the commits since the previous tag grouped by their Conventional
# Commits type. With --check, only checks that the release is consistent:
#   - the workspace version in Cargo.toml is $1;
#   - CHANGELOG.md has a "## $1" (or "## [$1]") section, and changelog.d/ no entries left;
#   - the newest entry of crates/tripletrail-server/ui/whats-new.json is for $1;
#   - python/Cargo.toml and clients/js/package.json have version $1 (PyPI and npm);
#   - the Helm chart has version $1 and, as appVersion, the image it installs by default: $1.
# A development version such as 1.1.0-dev (main between releases) has no CHANGELOG section and
# no What's new entry yet, so --check skips those two for it, and its chart installs the image
# "main".
set -euo pipefail

check=false
if [ "${1:-}" = --check ]; then
  check=true
  shift
fi
version=${1:?usage: release-notes.sh [--check] <version>}
version=${version#v}
root=$(git rev-parse --show-toplevel)
cd "$root"

section() {
  awk -v v="$version" '
    /^## / {
      if (found) exit
      h = $0; sub(/^## \[?/, "", h); sub(/[] ].*$/, "", h)
      if (h == v) { found = 1; next }
    }
    found { print }
  ' CHANGELOG.md
}

if $check; then
  status=0
  cargo_version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
  if [ "$cargo_version" != "$version" ]; then
    echo "Cargo.toml has version $cargo_version, not $version" >&2
    echo "(the tag must be v$cargo_version, or set that version in Cargo.toml first)" >&2
    status=1
  fi
  dev=false
  case $version in *-dev) dev=true ;; esac
  if ! $dev && [ -z "$(section | tr -d '[:space:]')" ]; then
    echo "CHANGELOG.md has no section \"## $version\" (run .github/scripts/changelog.py release $version)" >&2
    status=1
  fi
  # A release gathers the entries of changelog.d/ into its section first (#967).
  left=$(find changelog.d -maxdepth 1 -name '*.md' ! -name README.md 2>/dev/null | wc -l)
  if ! $dev && [ "$left" -gt 0 ]; then
    echo "changelog.d/ still has $left entries: run .github/scripts/changelog.py release $version" >&2
    status=1
  fi
  news=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))[0]["version"])' \
    crates/tripletrail-server/ui/whats-new.json)
  if ! $dev && [ "$news" != "$version" ]; then
    echo "whats-new.json starts with $news, not $version" >&2
    status=1
  fi
  # The packages published to PyPI and npm carry the same version.
  py_version=$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"/\1/p' python/Cargo.toml)
  if [ "$py_version" != "$version" ]; then
    echo "python/Cargo.toml has version $py_version, not $version" >&2
    status=1
  fi
  js_version=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' \
    clients/js/package.json)
  if [ "$js_version" != "$version" ]; then
    echo "clients/js/package.json has version $js_version, not $version" >&2
    status=1
  fi
  # The chart in a release's tag installs that release, not the image of main (#1631).
  chart=deploy/helm/tripletrail/Chart.yaml
  chart_version=$(sed -n 's/^version: *"\{0,1\}\([^" ]*\).*/\1/p' $chart)
  if [ "$chart_version" != "$version" ]; then
    echo "$chart has version $chart_version, not $version" >&2
    status=1
  fi
  image=$version
  if $dev; then image=main; fi
  app_version=$(sed -n 's/^appVersion: *"\{0,1\}\([^" ]*\).*/\1/p' $chart)
  if [ "$app_version" != "$image" ]; then
    echo "$chart has appVersion $app_version, not $image (the image that version $version installs)" >&2
    status=1
  fi
  exit $status
fi

section
# The release before this one by version, not by ancestry: releases are tagged on their
# release/ branches, so the nearest tag below main is an old one. Commits it already has are left
# out. A release candidate counts from the candidate before it, a release from the last release.
previous=$({ git tag --list 'v[0-9]*'; echo "v$version"; } |
  case $version in *-*) cat ;; *) grep -v -- - ;; esac |
  sed 's/-/~/' | sort -Vu | sed 's/~/-/' | awk -v v="v$version" '$0 == v { found = 1; print last } !found { last = $0 }')
range=${previous:+$previous..}HEAD
if git rev-parse -q --verify "refs/tags/v$version" >/dev/null; then
  range=${previous:+$previous..}v$version
fi
echo
echo "## Commits${previous:+ since $previous}"
for group in "feat:Features" "fix:Fixes" "perf:Performance" "other:Other changes"; do
  type=${group%%:*}
  title=${group#*:}
  if [ "$type" = other ]; then
    lines=$(git log --first-parent --no-merges --format='%s (%h)' "$range" | grep -Ev '^(feat|fix|perf)(\(|!|:)' || true)
  else
    lines=$(git log --first-parent --no-merges --format='%s (%h)' "$range" | grep -E "^$type(\\(|!|:)" || true)
  fi
  if [ -n "$lines" ]; then
    echo
    echo "### $title"
    echo
    echo "$lines" | sed 's/^/- /'
  fi
done
