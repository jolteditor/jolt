#!/bin/sh
# From the names of canary's packages, prints those of all versions but the newest COUNT.
#
#   packaging/old_canaries.sh COUNT < NAMES
set -eu
awk -v count="$1" '
    # The number in jolt-0.2.0-canary.142-macos-aarch64.dmg goes up whatever comes before it.
    match($0, /-canary\.[0-9]+-/) {
        number = substr($0, RSTART + 8, RLENGTH - 9) + 0
        names[NR] = $0
        numbers[NR] = number
        versions[number]
    }
    END {
        for (line in names) {
            newer = 0
            for (number in versions) if (number + 0 > numbers[line]) newer++
            if (newer >= count) print names[line]
        }
    }'
