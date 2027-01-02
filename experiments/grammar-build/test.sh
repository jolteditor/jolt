#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export CLANG=${CLANG:-/opt/homebrew/opt/llvm/bin/clang}
out=$(cargo build --locked --manifest-path guest/Cargo.toml --target wasm32-unknown-unknown --message-format=json-render-diagnostics |
    python3 -c 'import json,sys
rows = list(map(json.loads,sys.stdin))
print(next(x["out_dir"] for x in rows if "out_dir" in x and "markdown-guest" in x["out_dir"]))')
if [[ ${1:-} == --buffer ]]; then
    python3 buffer/prepare.py
    exec cargo run --offline --release --manifest-path target/experiment/Cargo.toml --target-dir target -- "$out"
fi
cargo run --release --locked -- "$out" "$@"
