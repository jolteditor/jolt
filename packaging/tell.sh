#!/bin/sh
# Has the repositories for apt, dnf and Homebrew look for new versions. GH_TOKEN is one that may start their workflows.
set -eu
[ -n "${GH_TOKEN-}" ] || { echo "::warning::There is no PACKAGES_TOKEN, so apt, dnf and Homebrew don't get this version"; exit; }
status=0
for workflow in packages/actions/workflows/lists.yml homebrew-tap/actions/workflows/update.yml; do
    # The other one shouldn't have to wait if this one fails.
    gh api --method POST "repos/jolteditor/$workflow/dispatches" -f ref=master || { echo "::error::$workflow didn't start"; status=1; }
done
exit $status
