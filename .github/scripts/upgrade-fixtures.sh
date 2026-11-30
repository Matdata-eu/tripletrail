#!/usr/bin/env bash
# Fails when a release has no upgrade fixture (#518): every tag `vX.Y.Z` (release candidates
# such as `v0.1.0-rc.2` aside) needs crates/tripletrail-server/tests/upgrade/fixtures/X.Y.Z/
# and its line in tests/upgrade/formats.tsv, so the next change to the store is tested on what
# that release wrote. The release workflow opens the pull request that adds them.
#
#   .github/scripts/upgrade-fixtures.sh            the tags of origin
#   .github/scripts/upgrade-fixtures.sh v0.1.0 …   these tags (for its own test)
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
upgrade="$root/crates/tripletrail-server/tests/upgrade"

if [ $# -gt 0 ]; then
  tags=$(printf '%s\n' "$@")
else
  # The remote's tags: a checkout in CI has none of its own.
  tags=$(git -C "$root" ls-remote --tags --refs origin 'v*' | sed 's|.*refs/tags/||')
fi

missing=0
for tag in $tags; do
  version=${tag#v}
  # Releases only: a pre-release's datasets are not kept.
  [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || continue
  if [ ! -d "$upgrade/fixtures/$version/data" ]; then
    echo "::error::$tag has no upgrade fixture: merge the release workflow's pull request, or run tests/upgrade/make-fixture.sh $version <its binary>"
    missing=1
  elif ! grep -q "^$version	" "$upgrade/formats.tsv"; then
    echo "::error::$tag has a fixture but no line in tests/upgrade/formats.tsv"
    missing=1
  else
    echo "$tag: fixture $version"
  fi
done
exit $missing
