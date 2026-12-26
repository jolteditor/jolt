# For the other scripts, with $program and $licenses set: the version it has, and the names that come from it. Nightly is
# an app of its own.
version=$("$program" --version | sed -n 's/^Jolt //p')
[ -n "$version" ] || { echo "$program does not tell its version" >&2; exit 1; }
case $version in
*-nightly*) name="Jolt Nightly" id=com.jolteditor.JoltNightly command=jolt-nightly ;;
*) name=Jolt id=com.jolteditor.Jolt command=jolt ;;
esac
[ -s "$licenses/crates.txt" ] || { echo "$licenses is not from licenses.sh" >&2; exit 1; }
