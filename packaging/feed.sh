#!/bin/sh
# Offers a release to the Jolts out there and to the install scripts, for the workflows: signs its feed, puts it where
# updates.jolteditor.com has it from, and waits until it is there.
#
#   packaging/feed.sh CHANNEL PACKAGES ADDRESS DATE NOTES COMMIT
#
# What follows the channel is as for jolt-update's example `release`, which has to be built. JOLT_FEED_KEY is the secret
# key, and GH_REPO the repository. For trials, JOLT_TRIAL takes any key, JOLT_SITE names another repository, JOLT_ASSETS a
# folder in place of canary's release, and JOLT_UPDATES where all this is served.
set -eu
channel=$1 packages=$2 address=$3 date=$4 notes=$5 commit=$6
here=$(dirname "$0")
updates=${JOLT_UPDATES:-https://updates.jolteditor.com}

# The site is the branch `updates`. Its repository is of the same kind as this one, whose objects are named by SHA-256: git
# can't push from one kind to the other.
rm -rf site feed
git init --quiet --object-format="$(git -C "$here" rev-parse --show-object-format)" --initial-branch updates site
git -C site remote add origin "${JOLT_SITE:-https://github.com/$GH_REPO}"
git -C site config user.name "github-actions[bot]"
git -C site config user.email "41898282+github-actions[bot]@users.noreply.github.com"
if [ -n "$(git -C site ls-remote origin refs/heads/updates)" ]; then git -C site pull --quiet origin updates; fi

# With the feed that is offered now, so that no older version takes its place.
mkdir feed
case $channel in
stable) cp site/stable.json feed 2> /dev/null || true ;;
canary)
    if [ -n "${JOLT_ASSETS:-}" ]; then cp "$JOLT_ASSETS/canary.json" feed 2> /dev/null || true
    else gh release download canary --pattern canary.json --dir feed 2> /dev/null || true; fi
    ;;
esac
target/debug/examples/release feed "$packages" "$address" "$date" "$notes" "$commit" feed ${JOLT_TRIAL:+--trial}

# Cloudflare builds the site 500 times a month for free, and there are more canaries than that. So their feed is a file of
# their release, which the site only has a redirect to.
case $channel in
stable) cp feed/stable.json feed/stable.txt site ;;
canary)
    if [ -n "${JOLT_ASSETS:-}" ]; then cp feed/canary.json feed/canary.txt "$JOLT_ASSETS"
    else gh release upload canary feed/canary.json feed/canary.txt --clobber; fi
    ;;
esac
cp "$here/updates/_headers" "$here/updates/_redirects" "$here/install.sh" "$here/install.ps1" site
git -C site add --all
if ! git -C site diff --cached --quiet; then
    git -C site commit --quiet --message "Update the site for $channel"
    # The other channel may have come in between.
    git -C site push --quiet origin updates || { git -C site pull --quiet --rebase origin updates && git -C site push --quiet origin updates; }
fi

tries=0
until curl -fsSL --max-time 10 "$updates/$channel.json" | cmp -s - "feed/$channel.json"; do
    tries=$((tries + 1))
    [ $tries -lt 60 ] || { echo "$updates does not have the new feed after 10 minutes" >&2; exit 1; }
    sleep 10
done
echo "$updates has it."
