#!/bin/sh
# Offers a release to the Jolts out there and to the install scripts, for the workflows: signs its feed, commits it to the
# branch `updates`, which updates.jolteditor.com serves, and waits until it is there.
#
#   packaging/feed.sh PACKAGES ADDRESS DATE NOTES COMMIT
#
# These are as for jolt-update's example `release`, which has to be built. JOLT_FEED_KEY is the secret key, and GH_REPO the
# repository. For trials, JOLT_SITE names another one, JOLT_UPDATES where it is served, and JOLT_TRIAL takes any key.
set -eu
packages=$1 address=$2 date=$3 notes=$4 commit=$5
here=$(dirname "$0")
remote=${JOLT_SITE:-https://github.com/$GH_REPO}
updates=${JOLT_UPDATES:-https://updates.jolteditor.com}

rm -rf site
# Of the same kind as this repository, whose objects are named by SHA-256: git can't push from one kind to the other.
git init --quiet --object-format="$(git -C "$here" rev-parse --show-object-format)" --initial-branch updates site
git -C site remote add origin "$remote"
git -C site config user.name "github-actions[bot]"
git -C site config user.email "41898282+github-actions[bot]@users.noreply.github.com"
if [ -n "$(git -C site ls-remote origin refs/heads/updates)" ]; then git -C site pull --quiet origin updates; fi

cp "$here/updates/_headers" "$here/updates/_redirects" "$here/install.sh" "$here/install.ps1" site
offered=$(target/debug/examples/release feed "$packages" "$address" "$date" "$notes" "$commit" site ${JOLT_TRIAL:+--trial})
echo "$offered"
# "stable 0.1.0, 2027-01-05"
channel=$(echo "$offered" | sed -n '1s/ .*//p') version=$(echo "$offered" | sed -n '1s/.* \(.*\),.*/\1/p')

git -C site add --all
git -C site commit --quiet --allow-empty --message "Offer Jolt $version"
# The other channel may have come in between.
git -C site push --quiet origin updates || { git -C site pull --quiet --rebase origin updates && git -C site push --quiet origin updates; }

tries=0
until curl -fsS --max-time 10 "$updates/$channel.json" | cmp -s - "site/$channel.json"; do
    tries=$((tries + 1))
    [ $tries -lt 60 ] || { echo "$updates does not have the new feed after 10 minutes" >&2; exit 1; }
    sleep 10
done
echo "$updates offers Jolt $version."
