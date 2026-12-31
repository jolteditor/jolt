#!/usr/bin/env bash
# Starts the worker for this Linux computer from the folder that worker.sh made, in another home folder, as a server would.
set -euo pipefail
home=$(mktemp -d)
gzip -dc "$1/linux-$(uname -m).gz" >"$home/jolt-worker"
chmod 700 "$home/jolt-worker"
# It ends with the connection, and what serves by itself after that.
said=$(HOME=$home JOLT_WORKER_WAITS=1 "$home/jolt-worker" connect </dev/null)
cat "$home/log"
[ "$said" = "jolt-worker ready" ] || { echo "It says '$said'" >&2; exit 1; }
for _ in {1..50}; do
  [ -e "$home/socket" ] || exit 0
  sleep 0.2
done
echo "It goes on without a connection" >&2
exit 1
