"""Prints the plugin each bundled action descriptor belongs to, one "descriptor<TAB>plugin name" a line.

A plugin has its plugin.xml, the content modules it names and the files those include. A descriptor no
plugin has is the platform's own. Used by sync-upstream.sh.

usage: plugin-descriptors.py UPSTREAM BUNDLED_DESCRIPTORS
"""

import os
import re
import subprocess
import sys

upstream, bundled_root = sys.argv[1:3]
SKIPPED = re.compile(r"/(test|tests|testData|testSrc|testResources)/")


def git(*args):
    return subprocess.run(["git", "-C", upstream, *args], capture_output=True, text=True, check=True).stdout


bundled = [
    os.path.relpath(os.path.join(folder, file), bundled_root)
    for folder, _, files in os.walk(bundled_root)
    for file in files
    if file.endswith(".xml") and "/keymaps" not in folder
]
by_name = {}
for path in git("ls-tree", "-r", "--name-only", "HEAD", "--", "platform", "plugins/git4idea").splitlines():
    if path.endswith(".xml") and not SKIPPED.search(path):
        by_name.setdefault(os.path.basename(path), []).append(path)

plugins = {}
for plugin in by_name["plugin.xml"]:
    name = re.search(r"<name>([^<]+)</name>", git("show", f"HEAD:{plugin}"))
    if not name:
        continue
    seen, left = set(), [plugin]
    while left:
        path = left.pop()
        if path in seen:
            continue
        seen.add(path)
        text = git("show", f"HEAD:{path}")
        content = "".join(re.findall(r"<content.*?</content>", text, re.S)) if path == plugin else ""
        parts = [module + ".xml" for module in re.findall(r'<module\s+name="([^"/]+)', content)]
        parts += [os.path.basename(href) for href in re.findall(r'<xi:include[^>]*href="([^"]+)"', text)]
        for part in parts:
            left += by_name.get(part, [])[:1]
    plugins.update((path, name[1]) for path in bundled if path in seen)
for path in sorted(plugins):
    print(f"{path}\t{plugins[path]}")
