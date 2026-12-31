#!/usr/bin/env bash
# Builds the worker that Jolt brings to servers, as a program that needs nothing of the system: worker.sh x86_64|aarch64 FOLDER
# Makes FOLDER/linux-ARCHITECTURE.gz. The same code gives the same file, in any folder, so that a new Jolt whose worker is as before
# has nothing to send. Jolt's build takes in what is in the folder that JOLT_WORKERS names (crates/jolt-remote). Works on macOS and Linux and needs Zig, which compiles the C code of the grammars and of wasmtime.
set -euo pipefail

architecture=$1
mkdir -p "$2"
to=$(cd "$2" && pwd)
cd "$(dirname "$0")/.."
root=$PWD
target=$architecture-unknown-linux-musl
target_dir=${CARGO_TARGET_DIR:-$root/target}/worker
variable=${target//-/_}

wanted=$(cat packaging/zig-version)
found=$("${ZIG:-zig}" version)
[ "$found" = "$wanted" ] || { echo "Zig $wanted is needed, this is $found" >&2; exit 1; }

export ZIG_TARGET=$architecture-linux-musl
export "CC_$variable=$root/packaging/zig-cc.sh" "AR_$variable=$root/packaging/zig-ar.sh"
export CARGO_TARGET_DIR=$target_dir CARGO_INCREMENTAL=0 CARGO_PROFILE_RELEASE_STRIP=symbols
# No path of this computer gets into the program or the plugins in it. The last that fits counts.
paths=()
for pair in "$root=jolt" "$target_dir=target" "${CARGO_HOME:-$HOME/.cargo}=cargo" "$(rustc --print sysroot)=rust"; do
  paths+=("--remap-path-prefix=$pair")
done
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="${paths[*]}"
# Rust has all that the program is linked with.
flags_variable=CARGO_TARGET_$(tr '[:lower:]' '[:upper:]' <<<"$variable")_RUSTFLAGS
export "$flags_variable=-C linker=rust-lld -C link-self-contained=yes ${paths[*]}"

cargo build --locked --release --package jolt-worker --bin jolt-worker --target "$target" ${CARGO_ARGUMENTS:-}
program=$target_dir/$target/release/jolt-worker
if grep --quiet --text --fixed-strings --regexp="$root" --regexp="$HOME/" "$program"; then
  echo "The program has paths of this computer" >&2
  exit 1
fi
gzip --no-name --best --stdout "$program" >"$to/linux-$architecture.gz"
ls -l "$to/linux-$architecture.gz"
