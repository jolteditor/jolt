#!/bin/sh
# Makes the macOS packages: a disk image for people, and an archive for the updater and the install script.
#
#   packaging/macos.sh PROGRAM LICENSES OUT
#
# PROGRAM is Jolt's release build, LICENSES the folder that licenses.sh makes. JOLT_SIGN_IDENTITY names the certificate
# to sign with. Without it the signature is ad-hoc: macOS then takes every version for another app.
set -eu
program=$1 licenses=$2 out=$3
here=$(dirname "$0")
. "$here/names.sh"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/image/$name.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/bin" "$out"

cp "$program" "$app/Contents/MacOS/jolt"
# For the PATH, by the command's name.
ln -s ../../MacOS/jolt "$app/Contents/Resources/bin/$command"
cp "$here/icon/$command.icns" "$app/Contents/Resources/jolt.icns"
cp -R "$licenses" "$app/Contents/Resources/licenses"
echo '{ "updates": "self" }' > "$app/Contents/Resources/install.json"
# The oldest system that the program was built for.
system=$(vtool -show-build "$program" | awk '$1 == "minos" { print $2 }')
sed -e "s/@NAME@/$name/" -e "s/@ID@/$id/" -e "s/@VERSION@/$version/" -e "s/@SYSTEM@/$system/" "$here/Info.plist" > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"

# Files that were downloaded, or came from a program that was, have attributes that would end up in the archive.
xattr -cr "$app"
codesign --force --sign "${JOLT_SIGN_IDENTITY:--}" --timestamp=none "$app"
codesign --verify --strict "$app"

file="jolt-$version-macos-$(lipo -archs "$program" | sed 's/arm64/aarch64/')"
rm -f "$out/$file.tar.gz" "$out/$file.dmg"
COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata -C "$work/image" -czf "$out/$file.tar.gz" "$name.app"
ln -s /Applications "$work/image/Applications"
# It fails now and then, as long as something else in macOS still has the new volume open.
for pause in 2 5 10 end; do
  if hdiutil create -ov -volname "$name" -srcfolder "$work/image" -fs HFS+ -format ULMO "$out/$file.dmg" > "$work/log" 2>&1; then break; fi
  cat "$work/log" >&2
  [ $pause != end ] || exit 1
  sleep $pause
done
echo "$out/$file.dmg"
echo "$out/$file.tar.gz"
