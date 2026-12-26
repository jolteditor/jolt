#!/bin/sh
# Makes the Linux packages: an archive that updates itself, for the install script and the updater, and a .deb and an .rpm
# that are left to the package manager.
#
#   packaging/linux.sh PROGRAM LICENSES OUT
#
# PROGRAM is Jolt's release build, LICENSES the folder that licenses.sh makes. Needs dpkg-dev and rpm.
set -eu
program=$(realpath "$1") licenses=$(realpath "$2")
mkdir -p "$3"
out=$(realpath "$3")
here=$(realpath "$(dirname "$0")")
. "$here/names.sh"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
umask 022
machine=$(uname -m)
summary="Code editor with search, diffs and Git"
desktop_file() {
    sed -e "s/@NAME@/$name/" -e "s/@ID@/$id/" -e "s|@EXEC@|$1|" "$here/jolt.desktop"
}

# The archive has one folder. install.sh puts the path of the program in the .desktop file.
folder="$work/archive/$command"
mkdir -p "$folder"
install -m 755 "$program" "$folder/jolt"
install -m 644 "$here/icon/jolt.png" "$folder/$id.png"
cp -R "$licenses" "$folder/licenses"
desktop_file @EXEC@ > "$folder/$id.desktop"
echo '{ "updates": "self" }' > "$folder/install.json"
archive="$out/jolt-$version-linux-$machine.tar.gz"
tar --owner=0 --group=0 --numeric-owner -C "$work/archive" -czf "$archive" "$command"
echo "$archive"

# What the other two install, with the record that names their package manager.
root="$work/root"
lay_out() {
    rm -rf "$root"
    mkdir -p "$root/usr/bin" "$root/usr/lib/$command" "$root/usr/share/applications" "$root/usr/share/doc/$command" \
        "$root/usr/share/icons/hicolor/512x512/apps" "$root/usr/share/icons/hicolor/scalable/apps"
    install -m 755 "$program" "$root/usr/lib/$command/jolt"
    ln -s "../lib/$command/jolt" "$root/usr/bin/$command"
    desktop_file "$command" > "$root/usr/share/applications/$id.desktop"
    install -m 644 "$here/icon/jolt.png" "$root/usr/share/icons/hicolor/512x512/apps/$id.png"
    install -m 644 "$here/icon/jolt.svg" "$root/usr/share/icons/hicolor/scalable/apps/$id.svg"
    install -m 644 "$licenses"/* "$root/usr/share/doc/$command"
    printf '{ "updates": "external", "manager": "%s", "command": "%s" }\n' "$1" "$2" > "$root/usr/lib/$command/install.json"
}

# A dash means something else to both: a `~` sorts a version before the one without what follows, as in 0.3.0~nightly.
package_version=$(echo "$version" | tr - '~')

lay_out apt "sudo apt update && sudo apt install $command"
mv "$root/usr/share/doc/$command/NOTICE" "$root/usr/share/doc/$command/copyright"
architecture=$(dpkg --print-architecture)
# dpkg-shlibdeps finds the packages of the libraries that the program is linked to. It wants a source package around it.
mkdir -p "$work/source/debian"
echo "Source: $command" > "$work/source/debian/control"
libraries=$(cd "$work/source" && dpkg-shlibdeps -O "$root/usr/lib/$command/jolt" 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
[ -n "$libraries" ] || { echo "no libraries found" >&2; exit 1; }
mkdir "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<END
Package: $command
Version: $package_version
Architecture: $architecture
Maintainer: The Jolt authors <https://github.com/jolteditor/jolt>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $libraries, libvulkan1
Recommends: git, mesa-vulkan-drivers
Section: editors
Priority: optional
Homepage: https://jolteditor.com
Description: $summary
 Jolt is a port of the open-source IntelliJ Platform to Rust. Not affiliated
 with or endorsed by JetBrains.
END
deb="$out/${command}_${package_version}_$architecture.deb"
dpkg-deb --root-owner-group -Zxz --build "$root" "$deb" > /dev/null
echo "$deb"

lay_out dnf "sudo dnf upgrade $command"
cat > "$work/jolt.spec" <<END
%global debug_package %{nil}
%global _build_id_links none
%global __os_install_post %{nil}
Name: $command
Version: $package_version
Release: 1
Summary: $summary
License: Apache-2.0
URL: https://jolteditor.com
Requires: vulkan-loader
Recommends: git
Recommends: mesa-vulkan-drivers

%description
Jolt is a port of the open-source IntelliJ Platform to Rust. Not affiliated with
or endorsed by JetBrains.

%install
cp -a $root/usr %{buildroot}

%files
/usr/bin/$command
/usr/lib/$command
/usr/share/applications/$id.desktop
/usr/share/icons/hicolor/512x512/apps/$id.png
/usr/share/icons/hicolor/scalable/apps/$id.svg
%doc /usr/share/doc/$command
END
rpmbuild -bb --quiet --define "_topdir $work/rpm" --define "_rpmdir $work/rpms" "$work/jolt.spec"
cp "$work/rpms/$machine/"*.rpm "$out"
echo "$out/$command-$package_version-1.$machine.rpm"
