#!/bin/sh
# Prints the version a release build carries: the workspace version of Cargo.toml (the file
# given, by default the repository's). On a tag push (GITHUB_REF_TYPE=tag) the tag must name that
# version (`v1.2.3` for 1.2.3), and a development version (`1.1.0-dev`) is never released; else
# it stops with an error, so that no image is published under a tag the binary does not carry
# (#1209). docker.yml runs it before it builds anything.
#
#   .github/scripts/tag-version.sh [Cargo.toml]
#   GITHUB_REF_TYPE=tag GITHUB_REF_NAME=v1.2.3 .github/scripts/tag-version.sh   # a dry run of a tag
set -eu
manifest=${1:-$(dirname "$0")/../../Cargo.toml}
[ -f "$manifest" ] || { echo "::error::no $manifest" >&2; exit 1; }
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$manifest")
[ -n "$version" ] || { echo "::error::no [workspace.package] version in $manifest" >&2; exit 1; }
if [ "${GITHUB_REF_TYPE:-}" = tag ]; then
  tag=${GITHUB_REF_NAME#v}
  case $tag in *-dev)
    echo "::error::${GITHUB_REF_NAME} is a development version, not a release" >&2
    exit 1 ;;
  esac
  # The binary prints the workspace version: an image tagged otherwise would mislead.
  case $version in *-dev)
    echo "::error::tag ${GITHUB_REF_NAME}, but Cargo.toml is at the development version $version: set the release's version first (CONTRIBUTING.md, \"Releasing\")" >&2
    exit 1 ;;
  esac
  if [ "$tag" != "$version" ]; then
    echo "::error::tag ${GITHUB_REF_NAME}, but Cargo.toml is at version $version: tag v$version, or set the release's version first (CONTRIBUTING.md, \"Releasing\")" >&2
    exit 1
  fi
fi
echo "$version"
