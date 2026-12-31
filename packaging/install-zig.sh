#!/usr/bin/env bash
# Installs Zig on a computer of GitHub's: the version in zig-version, checked against the hashes that https://ziglang.org/download
# lists. A new version needs new hashes.
set -euo pipefail

version=$(cat "$(dirname "$0")/zig-version")
case "$RUNNER_OS-$RUNNER_ARCH" in
  Linux-X64) name=x86_64-linux hash=3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a ;;
  Linux-ARM64) name=aarch64-linux hash=a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795 ;;
  macOS-ARM64) name=aarch64-macos hash=75f1bc7a1e9852f17ec9a0c1895f767c4ec56d46bc8a834920eece1d0359dd8d ;;
  macOS-X64) name=x86_64-macos hash=9af07b20319fbd0c92ee46ad23e81d6a782b1aaea2cfb8dcbff35f1d2c7ddbb7 ;;
  Windows-X64) name=x86_64-windows hash=b03f477a1943673e02aca0f570e8030dffd536ce1f45cbc4d3326ec31159562e ;;
  Windows-ARM64) name=aarch64-windows hash=4789895bdb1e312a2ea73b2a7c0a0cc8d2ab62ba6976e834a7c54cf443377c15 ;;
  *) echo "No Zig for $RUNNER_OS-$RUNNER_ARCH" >&2; exit 1 ;;
esac
folder=zig-$name-$version
cd "$RUNNER_TEMP"
[ "$RUNNER_OS" = Windows ] && file=$folder.zip || file=$folder.tar.xz
curl --fail --silent --show-error --location --retry 5 --output "$file" "https://ziglang.org/download/$version/$file"
if [ "$RUNNER_OS" = macOS ]; then
  echo "$hash  $file" | shasum --algorithm 256 --check
else
  echo "$hash  $file" | sha256sum --check
fi
if [ "$RUNNER_OS" = Windows ]; then
  # The tar of Windows, not that of Git, reads ZIP files.
  "$SYSTEMROOT/System32/tar.exe" -xf "$file"
  cygpath --windows "$PWD/$folder" >>"$GITHUB_PATH"
else
  tar -xf "$file"
  echo "$PWD/$folder" >>"$GITHUB_PATH"
fi
rm "$file"
