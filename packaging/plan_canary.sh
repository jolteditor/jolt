#!/bin/sh
# Tells whether the commit that is checked out should be released as a canary, for canary.yml: `version=` with its version
# and `last=` with the commit of the one before, or nothing.
#
#   packaging/plan_canary.sh NUMBER
#
# NUMBER is larger each time. GH_REPO is the repository. The version before it is that of the next stable one, which is in Cargo.toml.
set -eu
number=$1
last=$(gh release download canary --pattern canary.json --output - 2> /dev/null | jq -r '.feed | fromjson | .commit') || last=
# It is gone if master has been rewritten.
if [ -n "$last" ] && git cat-file -e "$last^{commit}" 2> /dev/null; then
    if git merge-base --is-ancestor HEAD "$last"; then
        echo "$last is out already, and has all of this" >&2
        exit
    fi
    # What doesn't get into the packages.
    if git diff --quiet "$last" HEAD -- . ':!docs' ':!logo' ':!*.md' ':!.github'; then
        echo "nothing has changed in Jolt since $last" >&2
        exit
    fi
else
    last=
fi
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
echo "version=$version-canary.$number"
echo "last=$last"
