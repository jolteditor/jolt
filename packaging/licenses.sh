#!/bin/sh
# Collects into a folder what has to come with Jolt: its own license and notice, those of the fonts and of
# the emulator of its terminal, and those of the Rust crates in the executable and in its plugins.
#
#   packaging/licenses.sh TARGET OUT
#
# Needs cargo-about. Fails if a crate has a license that about.toml doesn't accept.
set -eu
target=$1 out=$2
cd "$(dirname "$0")/.."
mkdir -p "$out"
cp LICENSE NOTICE "$out"
cp crates/jolt-ui/fonts/inter/OFL.txt "$out/Inter-OFL.txt"
cp crates/jolt-ui/fonts/jetbrains-mono/OFL.txt "$out/JetBrainsMono-OFL.txt"
cp crates/jolt-ui/microba/LICENSE "$out/Microba-LICENSE.txt"
cp packaging/musl-COPYRIGHT.txt "$out/musl-COPYRIGHT.txt"
cp crates/jolt-terminal/ghostty/LICENSES.txt "$out/Ghostty-LICENSES.txt"
about() {
    cargo about generate --locked --fail -c packaging/about.toml "$@" packaging/licenses.hbs
}
# All of it or nothing.
crates=$(mktemp)
trap 'rm -f "$crates"' EXIT
about -m crates/jolt/Cargo.toml --target "$target" > "$crates"
# The worker for servers.
about -m crates/jolt-worker/Cargo.toml --target x86_64-unknown-linux-musl >> "$crates"
about --workspace -m plugins/Cargo.toml --target wasm32-unknown-unknown >> "$crates"
cp "$crates" "$out/crates.txt"
chmod 644 "$out/crates.txt"
