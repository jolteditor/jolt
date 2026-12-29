"""Lists the texts of the bundled action descriptors' actions that name themselves in their constructor.

Usage: action-texts.py INTELLIJ_COMMUNITY DESCRIPTORS

One line for each: its id, the message bundle, the key, and the message's argument if it has one, or else what goes before it,
separated by tabs.
"""

import re
import subprocess
import sys
from pathlib import Path

NAME = r"(?:(\w+Bundle)\s*(?:\.\s*INSTANCE\s*)?\.\s*)?(?:message|messagePointer|lazyMessage|getMessage|getLazyMessage)\(\s*\"([^\"]+)\"\s*([,)])"
# What hands the action its text: a call of its superclass's constructor, or its template presentation.
KOTLIN_SUPER = r":\s*[\w.]+(?:<[^>{]*>)?\s*\(\s*"
JAVA_SUPER = r"\bsuper\(\s*"
SETTER = r"[tT]emplatePresentation(?:\(\))?\s*\.\s*(?:setText\(\s*|text\s*=\s*)"
# Rows of actions of one class each, which hand their superclass the digit or letter that their id ends with.
SERIES = [
    ("GoToTab", "ActionsBundle", "action.GoToTab.text"),
    ("GotoBookmark", "BookmarkBundle", "goto.bookmark.type.action.text"),
    ("ToggleBookmark", "BookmarkBundle", "bookmark.type.toggle.action.text"),
]
# What `AbstractConvertLineSeparatorsAction` puts before its subclasses' texts.
# `MaximizeEditorInSplitAction` joins two texts.
JOINED = {"MaximizeEditorInSplit": ("messages.IdeBundle", "action.normalize.splits", "Maximize Editor/")}
PREFIXES = {"ConvertToWindowsLineSeparators": "CRLF - ", "ConvertToUnixLineSeparators": "LF - ", "ConvertToMacLineSeparators": "CR - "}
SUPPLIER = r"(?:\w+\s*=\s*)?(?:\{\s*|\(\)\s*->\s*)?"


def body(text, name):
    """The text of class `name` from its declaration to its end."""
    declared = re.search(rf"\b(?:class|object)\s+{name}\b", text)
    if not declared:
        return ""
    depth, seen = 0, False
    for at in range(declared.start(), len(text)):
        if text[at] == "{":
            depth, seen = depth + 1, True
        elif text[at] == "}":
            depth -= 1
            if seen and depth == 0:
                return text[declared.start() : at]
    return text[declared.start() :]


def actions(xml):
    """The attributes of each action, with the bundle that its text would be in (`ActionManagerImpl.registerActions`)."""
    module = re.search(r"<resource-bundle>\s*messages\.(\w+)", xml)
    for attributes, inner in re.findall(r"<actions\b([^>]*)>(.*?)</actions>", xml, re.S):
        own = re.search(r'resource-bundle="messages\.(\w+)"', attributes) or module
        for tag in re.findall(r"<action\b([^>]*)>", inner, re.S):
            yield own[1] if own else "ActionsBundle", tag


def named(text, imports):
    for start in (KOTLIN_SUPER, JAVA_SUPER, SETTER):
        for match in re.finditer(start + SUPPLIER + NAME, text):
            bundle = match[1] or imports.get("message") or imports.get("messagePointer")
            # One with arguments depends on what the action is made with (`SERIES`).
            if bundle and match[3] == ")":
                return bundle, match[2]
    return None


def main(upstream, descriptors):
    files = {}
    for file in subprocess.run(["git", "-C", upstream, "ls-files", "*.java", "*.kt"], capture_output=True, text=True).stdout.splitlines():
        if not re.search(r"/(test\w*|testSrc|testData|samples)/", file):
            files.setdefault(Path(file).stem, []).append(file)
    bundles = {}
    for file in Path(descriptors).rglob("*.properties"):
        keys = re.findall(r"^\s*([^#!\s=:][^\s=:]*)\s*[=:]", file.read_text(encoding="latin-1"), re.M)
        bundles.setdefault(file.stem, set()).update(keys)
    lines = set()
    for xml in Path(descriptors).rglob("*.xml"):
        for own_bundle, tag in actions(xml.read_text()):
            attributes = dict(re.findall(r'([\w-]+)="([^"]*)"', tag))
            name = attributes.get("class", "")
            id = attributes.get("id", name.rpartition(".")[2])
            if "text" in attributes or f"action.{id}.text" in bundles.get(own_bundle, ()):
                continue
            series = [row for row in SERIES if re.fullmatch(row[0] + "[0-9A-Z]", id)]
            if series:
                lines.add("\t".join((id, f"messages.{series[0][1]}", series[0][2], id[-1])))
                continue
            if id in JOINED:
                lines.add("\t".join((id, *JOINED[id])))
                continue
            package, _, classes = name.rpartition(".")
            classes = classes.split("$")
            for file in files.get(classes[0], []):
                text = Path(upstream, file).read_text(errors="replace")
                if not re.search(rf"^\s*package\s+{re.escape(package)}\b", text, re.M):
                    continue
                imports = dict((key, bundle) for bundle, key in re.findall(r"^import\s+(?:static\s+)?[\w.]*?(\w+Bundle)\.(message\w*)", text, re.M))
                found = named(body(text, classes[-1]), imports)
                if found and found[1] in bundles.get(found[0], ()):
                    prefix = [PREFIXES[id]] if id in PREFIXES else []
                    lines.add("\t".join((id, f"messages.{found[0]}", found[1], *prefix)))
    print("# The texts of the actions that name themselves in their constructor (generated by scripts/sync-upstream.sh).")
    print("\n".join(sorted(lines)))


main(*sys.argv[1:])
