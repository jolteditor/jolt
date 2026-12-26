#!/bin/sh
# Prints what is new in a stable version, from CHANGELOG.md.
#
#   packaging/changes.sh VERSION
set -eu
changes=$(awk -v title="## $1" '/^## / { found = $0 == title; next } found' "$(dirname "$0")/../CHANGELOG.md")
[ -n "$changes" ] || { echo "CHANGELOG.md has no section \"## $1\", or nothing in it" >&2; exit 1; }
echo "$changes"
