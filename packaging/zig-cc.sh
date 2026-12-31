#!/usr/bin/env bash
# Zig as a C compiler for Linux: ZIG_TARGET is what it calls the target. Rust's build scripts also name that, in a way that Zig doesn't know.
arguments=()
for argument in "$@"; do
  [[ $argument == --target=* ]] || arguments+=("$argument")
done
exec "${ZIG:-zig}" cc -target "$ZIG_TARGET" -fno-sanitize=all "${arguments[@]}"
