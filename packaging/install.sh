#!/bin/sh
# Installs Jolt on macOS and Linux, for the current user. It updates itself from then on.
#
#   curl -fsSL https://updates.jolteditor.com/install.sh | sh
#
# JOLT_CHANNEL=nightly installs the nightly version, beside the stable one. JOLT_INSTALL_DIR names another folder to
# install into than /Applications on macOS and ~/.local/share on Linux.

# In a function, so that nothing runs if the download of this script breaks off.
main() {
    set -eu
    updates=${JOLT_UPDATES:-https://updates.jolteditor.com}
    channel=${JOLT_CHANNEL:-stable}
    case $channel in
    stable) name=Jolt id=com.jolteditor.Jolt command=jolt ;;
    nightly) name="Jolt Nightly" id=com.jolteditor.JoltNightly command=jolt-nightly ;;
    *) fail "There is no channel \"$channel\": it is stable or nightly." ;;
    esac

    system=$(uname -s) machine=$(uname -m)
    case $system-$machine in
    Darwin-arm64) platform=macos-aarch64 ;;
    # A shell that runs under Rosetta says so too.
    Darwin-x86_64)
        [ "$(sysctl -n hw.optional.arm64 2> /dev/null)" = 1 ] || fail "Jolt needs a Mac with Apple silicon."
        platform=macos-aarch64
        ;;
    Linux-x86_64) platform=linux-x86_64 ;;
    *) fail "There is no Jolt for $system on $machine yet." ;;
    esac
    for tool in curl tar; do
        command -v $tool > /dev/null || fail "This needs $tool."
    done

    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    trap 'exit 1' HUP INT TERM
    # A line for each platform: its name, the file's SHA-256 and the address.
    fetch "$updates/$channel.txt" > "$work/files" || fail "Cannot get the list of versions from $updates."
    file=$(awk -v platform="$platform" '$1 == platform' "$work/files")
    [ -n "$file" ] || fail "There is no $channel version for $platform yet."
    hash=$(echo "$file" | awk '{ print $2 }') url=$(echo "$file" | awk '{ print $3 }')
    echo "Downloading $url"
    fetch "$url" > "$work/package" || fail "The download failed."
    [ "$(sha256 "$work/package")" = "$hash" ] || fail "The download is damaged. Try again."
    mkdir "$work/new"
    tar -xzf "$work/package" -C "$work/new"
    if [ "$system" = Darwin ]; then install_macos; else install_linux; fi
}

fail() {
    echo "$1" >&2
    exit 1
}

fetch() {
    case $1 in
    https://*) curl --proto '=https' --tlsv1.2 -fsSL --retry 3 "$1" ;;
    # For tests.
    *) curl -fsSL "$1" ;;
    esac
}

sha256() {
    if command -v sha256sum > /dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d ' ' -f 1
}

# Puts the folder $1 at $2, in place of an earlier version.
replace() {
    old="$2.old-$$"
    # First onto the same volume, so that what remains is only renaming.
    rm -rf "$2.new-$$"
    mv "$1" "$2.new-$$" || fail "Cannot write to $(dirname "$2")."
    if [ -e "$2" ]; then mv "$2" "$old"; fi
    if ! mv "$2.new-$$" "$2"; then
        [ ! -e "$old" ] || mv "$old" "$2"
        fail "Cannot install to $2."
    fi
    rm -rf "$old"
}

check_closed() {
    if pgrep -f "^$1( |\$)" > /dev/null 2>&1; then fail "$name is open. Quit it, then try again."; fi
}

install_macos() {
    folder=${JOLT_INSTALL_DIR:-/Applications}
    # Someone who isn't an administrator has a folder of their own for apps.
    if [ -z "${JOLT_INSTALL_DIR:-}" ] && [ ! -w "$folder" ]; then folder="$HOME/Applications"; fi
    mkdir -p "$folder"
    app="$folder/$name.app"
    check_closed "$app/Contents/MacOS/jolt"
    "$work/new/$name.app/Contents/MacOS/jolt" --version > /dev/null || fail "Jolt does not run on this version of macOS."
    replace "$work/new/$name.app" "$app"
    echo "Installed $("$app/Contents/MacOS/jolt" --version) in $folder."
}

install_linux() {
    data=${XDG_DATA_HOME:-$HOME/.local/share}
    folder=${JOLT_INSTALL_DIR:-$data}
    mkdir -p "$folder" "$data/applications" "$HOME/.local/bin"
    app="$folder/$command"
    check_closed "$app/jolt"
    # What is missing, if anything, is in the message of the system.
    "$work/new/$command/jolt" --version > /dev/null || fail "Jolt does not run on this system. It needs glibc 2.35 or later."
    # A folder that isn't Jolt's stays.
    [ ! -e "$app" ] || [ -f "$app/install.json" ] || fail "$app is there already, and is not Jolt."
    replace "$work/new/$command" "$app"
    ln -sfn "$app/jolt" "$HOME/.local/bin/$command"
    # Where a path has a space, the desktop needs quotes.
    sed -e "s|@EXEC@|\"$app/jolt\"|" -e "s|^Icon=.*|Icon=$app/$id.png|" "$app/$id.desktop" > "$data/applications/$id.desktop"
    echo "Installed $("$app/jolt" --version) in $app."
    case :$PATH: in
    *":$HOME/.local/bin:"*) echo "Start it with \"$command\", or from the applications menu." ;;
    *) echo "Start it from the applications menu, or with \"$HOME/.local/bin/$command\", as ~/.local/bin is not in the PATH." ;;
    esac
}

main
