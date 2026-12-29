#!/usr/bin/env python3
"""Copies the icons that crates/jolt-icons/icons.txt lists out of the intellij-community checkout: sync-icons.py UPSTREAM LIST OUT.

Prints how many files it copied. See the list for what its lines can be.
"""
import fnmatch
import os
import re
import subprocess
import sys

upstream, listed, out = sys.argv[1:]
PICTURE = re.compile(r"\.(svg|png|gif)$")
ICONS = "platform/icons/src/"
OLD_ICONS = "platform/icons/compatibilityResources/"
ALL_ICONS = "platform/util/ui/src/com/intellij/icons/AllIcons.java"


def git(*args, **options):
    return subprocess.run(["git", "-C", upstream, *args], capture_output=True, check=True, **options).stdout


blobs = {}
for line in git("ls-tree", "-r", "HEAD", text=True).splitlines():
    meta, path = line.split("\t")
    if PICTURE.search(path):
        blobs[path] = meta.split()[2]


def destination(path):
    """Under the path that follows `/icons/src/` or `/icons/`."""
    return re.split(r"/icons/src/|/icons/", path, maxsplit=1)[1]


def with_variants(path):
    """An icon with its variants for dark themes and sharp screens."""
    stem, extension = os.path.splitext(path)
    found = [stem + variant + extension for variant in ("", "_dark", "@2x", "@2x_dark") if stem + variant + extension in blobs]
    if path not in found:
        sys.exit(f"error: {path} is not in {upstream}")
    return found


copies, clashes = {}, []


def add(source, to):
    known = copies.setdefault(to, source)
    if blobs[known] != blobs[source]:
        clashes.append(f"error: {known} and {source} both go to {to}")


entries = [line.strip() for line in open(listed) if line.strip() and not line.startswith("#")]
left_out = [entry[1:].strip() for entry in entries if entry.startswith("-")]


def stays_out(path):
    return any(fnmatch.fnmatchcase(path, pattern) for pattern in left_out)


for entry in entries:
    if entry.startswith("-"):
        continue
    source, _, folder = (part.strip() for part in entry.partition("=>"))
    if source == "AllIcons":
        for field in re.findall(r'Icon \w+ = load\("([^"]+)"', git("show", f"HEAD:{ALL_ICONS}", text=True)):
            # A few are only among those kept for old plugins, and one is nowhere.
            for root in (ICONS, OLD_ICONS):
                if root + field in blobs:
                    for path in with_variants(root + field):
                        if not stays_out(path):
                            add(path, path[len(root):])
                    break
    elif source.endswith("/"):
        within = [path for path in blobs if path.startswith(source)]
        if not within:
            sys.exit(f"error: no icons in {source}")
        for path in within:
            if not stays_out(path):
                add(path, folder + path[len(source):] if folder else destination(path))
    else:
        for path in with_variants(source):
            add(path, destination(path))

if clashes:
    sys.exit("\n".join(clashes))
unused = [pattern for pattern in left_out if not fnmatch.filter(blobs, pattern)]
if unused:
    sys.exit(f"error: nothing to leave out for {', '.join(unused)}")

order = sorted(copies)
data = git("cat-file", "--batch", input="\n".join(blobs[copies[to]] for to in order).encode() + b"\n")
at = 0
for to in order:
    end = data.index(b"\n", at)
    size = int(data[at:end].split()[2])
    path = os.path.join(out, to)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as file:
        file.write(data[end + 1 : end + 1 + size])
    at = end + size + 2
print(len(order))
