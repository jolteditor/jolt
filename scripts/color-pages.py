#!/usr/bin/env python3
"""Writes the color settings pages' options, and what each color key falls back to, from the reference
checkout (upstream/intellij-community):

- crates/jolt-settings/src/pages/color_scheme/options.rs
- crates/jolt-settings/src/pages/color_scheme/samples.rs
- crates/jolt-theme/src/fallback_keys.rs

Run it from the repository's root after updating the checkout, then `cargo fmt`."""

import re
import subprocess
import sys
import textwrap

UPSTREAM = "upstream/intellij-community"

# Jolt's pages: the constant's name, the page's source and the module its messages are in.
PAGES = [
    ("GENERAL", "platform/platform-impl/src/com/intellij/openapi/options/colors/pages/GeneralColorsPage.kt"),
    ("LANGUAGE_DEFAULTS", "platform/lang-impl/src/com/intellij/openapi/options/colors/pages/DefaultLanguageColorsPage.java"),
    ("VCS", "platform/vcs-impl/src/com/intellij/openapi/vcs/actions/VcsColorsPageFactory.java"),
    ("HTML", "xml/xml-common/src/com/intellij/openapi/options/colors/pages/HTMLColorsPage.java"),
    ("JSON", "json/src/com/intellij/json/highlighting/JsonColorsPage.java"),
    ("MARKDOWN", "plugins/markdown/core/src/org/intellij/plugins/markdown/highlighting/MarkdownColorSettingsPage.java"),
    ("PYTHON", "python/python-syntax/src/com/jetbrains/python/highlighting/PythonColorsPage.java"),
    ("SHELL", "plugins/sh/core/src/com/intellij/sh/highlighter/ShColorPage.java"),
    ("TOML", None),
    ("XML", "xml/xml-common/src/com/intellij/openapi/options/colors/pages/XMLColorsPage.java"),
    ("YAML", "plugins/yaml/src/YAMLColorsPage.java"),
]
# TOML's page is Jolt's own: the plugin's is under another license. The keys' names are those that schemes have for it.
TOML_KEYS = [
    ("Keys", "KEY", "KEYWORD"),
    ("Comments", "COMMENT", "LINE_COMMENT"),
    ("Boolean", "BOOLEAN", "KEYWORD"),
    ("Number", "NUMBER", "NUMBER"),
    ("Date", "DATE", "NUMBER"),
    ("String//String text", "STRING", "STRING"),
    ("String//Escape sequence//Valid", "VALID_STRING_ESCAPE", "VALID_STRING_ESCAPE"),
    ("String//Escape sequence//Invalid", "INVALID_STRING_ESCAPE", "INVALID_STRING_ESCAPE"),
]
TOML_TEXT = """# How the garden is watered
[garden]
name = "Kitchen garden\\tnorth side"
planted = 2024-04-12T08:30:00Z
is-indoor = false
"wild flowers" = ['poppy', 'cornflower']

[garden.water]
liters = 12.5
days = [1, 3, 5]
at = 06:45:00

[[bed]]
soil = { kind = "clay", depth = 0x1E }
label = "bad \\escape"
"""
# `ColorSettingsUtil.getErrorTextAttributes`, which the first page for inspections (General) has too.
ERRORS = "platform/platform-impl/src/com/intellij/application/options/colors/ColorSettingsUtil.java"

# The pages whose text is in a language, and the name of a file in it.
LANGUAGES = {
    "HTML": "a.html",
    "JSON": "a.json",
    "MARKDOWN": "a.md",
    "PYTHON": "a.py",
    "SHELL": "a.sh",
    "TOML": "a.toml",
    "XML": "a.xml",
    "YAML": "a.yaml",
}
MARKDOWN_TEXT = "plugins/markdown/core/resources/org/intellij/plugins/markdown/highlighting/SampleDocument.md"
# `ApplicationNamesInfo.getFullProductName`.
PRODUCT = "Jolt"
# The samples name no one's sites.
SITES = [("JetBrains ", ""), ("JB ", ""), ("jetbrains.com", "example.com")]

DECLARES = r"create(?:TempTextAttributesKey|TextAttributesKey|ColorKeyWithFallback|ColorKey)"


def git(*arguments):
    return subprocess.run(["git", "-C", UPSTREAM, *arguments], capture_output=True, text=True, check=True).stdout


def read(path):
    with open(f"{UPSTREAM}/{path}", encoding="utf-8") as file:
        return file.read()


def class_name(path):
    return re.sub(r"\.\w+$", "", path.rsplit("/", 1)[-1])


# Named by the system (`ScrollBarPainter`): for macOS and for the others.
BY_SYSTEM = {
    "ScrollBarPainter.THUMB_OPAQUE_BACKGROUND": ("ScrollBar.Mac.thumbColor", "ScrollBar.thumbColor"),
    "ScrollBarPainter.THUMB_OPAQUE_HOVERED_BACKGROUND": ("ScrollBar.Mac.hoverThumbColor", "ScrollBar.hoverThumbColor"),
}


def declarations():
    """Each key's constant (`Class.NAME`) with its external name and its fallback's constant."""
    found, own = {}, {}
    paths = git("grep", "-lE", DECLARES.replace("?:", ""), "--", "*.java", "*.kt", ":!*/test*", ":!*Test*").split()
    declared = re.compile(
        rf"\b([A-Za-z][A-Za-z0-9_]*)(?:\s*:\s*[\w.]+)?\s*=\s*(?:[\w.]+\s*\.\s*)?({DECLARES})\(\s*(\"[^\"]+\"|[A-Z_]+)\s*(?:,\s*([\w.]+))?", re.S
    )
    for path in sorted(paths):
        name, source = class_name(path), read(path)
        # `YAMLHighlighter` names its keys by constants.
        texts = dict(re.findall(r'\bString (\w+) = "([^"]+)";', source))
        for constant, kind, external, fallback in declared.findall(source):
            external = external.strip('"') if external.startswith('"') else texts.get(external)
            if external is None:
                continue
            found[f"{name}.{constant}"] = (external, fallback or None, path, kind)
            own.setdefault(constant, []).append(f"{name}.{constant}")
    injected = re.compile(r"\b(\w+)\s*=\s*EditorColors\s*\.createInjectedLanguageFragmentKey\((\w+)Language\.INSTANCE\)")
    for path in git("grep", "-l", "createInjectedLanguageFragmentKey", "--", "*.java").split():
        for name, language in injected.findall(read(path)):
            external = f"{language}:INJECTED_LANGUAGE_FRAGMENT"
            # HTML is an XML language.
            base = "XmlHighlighterColors.XML" if language == "HTML" else "EditorColors."
            found[f"{class_name(path)}.{name}"] = (external, f"{base}_INJECTED_LANGUAGE_FRAGMENT".replace("._", "."), path, "")
    for name, (_, external) in BY_SYSTEM.items():
        found[name] = (external, None, None, "createColorKey")
    for _, name, base in TOML_KEYS:
        found[f"Toml.{name}"] = (f"org.toml.{name}", f"DefaultLanguageHighlighterColors.{base}", None, "")
    return found, own


FOUND, OWN = declarations()


def constant(name, owner):
    """The full name of a constant as `owner` names it."""
    parts = name.split(".")
    if len(parts) > 1:
        return ".".join(parts[-2:])
    if f"{owner}.{name}" in FOUND:
        return f"{owner}.{name}"
    # A static import.
    candidates = OWN.get(name, [])
    if len(candidates) != 1:
        sys.exit(f"{owner}: which {name}? {candidates}")
    return candidates[0]


def messages(bundle):
    text = {}
    for path in git("ls-files", f"*/{bundle}.properties").split():
        if "/test" in path.lower():
            continue
        lines = re.sub(r"\\\n\s*", "", read(path))
        for key, value in re.findall(r"^([^=\s#]+)\s*=\s*(.*)$", lines, re.M):
            text.setdefault(key, value.replace("''", "'").encode("latin-1", "backslashreplace").decode("unicode_escape"))
    return text


BUNDLES = {}


def message(bundle, key):
    text = BUNDLES.setdefault(bundle, messages(bundle)).get(key)
    return text if text is not None else sys.exit(f"no {key} in {bundle}")


def imported(name, path):
    """The constant `name` that the file imports statically."""
    source = read(path)
    if match := re.search(rf"import static [\w.]*?(\w+)\.{name};", source):
        return f"{match[1]}.{name}"
    everything = re.findall(r"import static [\w.]*?(\w+)\.\*;", source)
    return next((f"{owner}.{name}" for owner in everything if f"{owner}.{name}" in FOUND), None)


def options(path):
    if path is None:
        return [("Attributes", name, f"Toml.{key}", "") for name, key, _ in TOML_KEYS]
    source, owner, found = read(path), class_name(path), []
    pattern = re.compile(
        r"\b(Attributes|Color)Descriptor\(\s*(\w+)\.message(?:Pointer)?\(\s*\"([^\"]+)\"\s*\)\s*,\s*([\w.]+)\s*(?:,\s*(?:ColorDescriptor\.)?Kind\.(\w+))?\s*\)"
    )
    for kind, bundle, key, name, color in pattern.findall(source):
        full = name if "." in name else imported(name, path) or constant(name, owner)
        full = ".".join(full.split(".")[-2:])
        if full not in FOUND:
            sys.exit(f"{path}: no {full}")
        found.append((kind, message(bundle, key), full, color))
    # The new UI's page has another gutter background (`patchDescriptorsForNewUI`).
    found = [option for option in found if option[2] != "EditorColors.GUTTER_BACKGROUND"]
    # The Markdown page gathers its options in a map.
    for key, name in re.findall(r'^\s*put\("([\w.]+)", (MarkdownHighlighterColors\.\w+)\);', source, re.M):
        found.append(("Attributes", message("MarkdownBundle", key), name, ""))
    # `AnnotationsSettings.ANCHOR_COLOR_KEYS`.
    if "ANCHOR_COLOR_KEYS" in source:
        settings = read(path.replace("VcsColorsPageFactory", "AnnotationsSettings"))
        for number in range(1, int(re.search(r"ANCHORS_COUNT = (\d+)", settings)[1]) + 1):
            name = f"AnnotationsSettings.{number}"
            FOUND[name] = (f"VCS_ANNOTATIONS_COLOR_{number}", None, None, "createColorKey")
            text = message("OptionsBundle", "options.general.color.descriptor.vcs.annotations.color.n").replace("{0}", str(number))
            found.append(("Color", text, name, "BACKGROUND"))
    return found


def errors():
    found = []
    for name, key in re.findall(r"new Pair<>\((CodeInsightColors\.\w+),\s*OptionsBundle\.message\(\"([^\"]+)\"\)", read(ERRORS)):
        found.append(("Attributes", message("OptionsBundle", key), name, ""))
    reassigned = message("OptionsBundle", "options.language.defaults.reassigned.local.variable")
    found.append(("Attributes", reassigned, "DefaultLanguageHighlighterColors.REASSIGNED_LOCAL_VARIABLE", ""))
    return found


def fallback(full):
    _, name, path, _ = FOUND[full]
    # A fallback has a constant's name; anything else is the key's own default value.
    if name is None or not re.fullmatch(r"[A-Z][A-Z0-9_]*", name.split(".")[-1]):
        return None
    full = name if "." in name else imported(name, path) or constant(name, class_name(path))
    full = ".".join(full.split(".")[-2:])
    if full not in FOUND:
        # `new JBColor(…)`'s and the like: a color's own constant.
        print(f"{class_name(path)}: no fallback {name}", file=sys.stderr)
        return None
    return full


def default_colors(keys):
    """The colors that keys have where no scheme gives them one, for light and dark themes, as ARGB, and their files."""
    named = re.compile(r'createColorKey\("([^"]+)",\s*new JBColor\((0x\w+),\s*(0x\w+)\)')
    scroll_bar = re.compile(r'\bkey\((0x\w+),\s*(0x\w+),\s*"([^"]+)"\)')
    found, sources = {}, set()
    for path in git("grep", "-lE", "createColorKey", "--", "*.java", "*.kt", ":!*/test*").split():
        source = read(path)
        colors = [(key, int(light, 16) | 0xFF000000, int(dark, 16) | 0xFF000000) for key, light, dark in named.findall(source)]
        colors += [(key, int(light, 16), int(dark, 16)) for light, dark, key in scroll_bar.findall(source)]
        for key, light, dark in colors:
            if key in keys:
                found[key] = (light, dark)
                sources.add(path)
    return found, sources


ESCAPES = {"n": "\n", "t": "\t", "r": "\r", "s": " ", "\n": ""}


def unescaped(text):
    character = lambda match: chr(int(match[1], 16)) if match[1] else ESCAPES.get(match[2], match[2])
    return re.sub(r"\\(?:u([0-9a-fA-F]{4})|(.))", character, text, flags=re.S)


def java_text(expression):
    """The value of string literals and text blocks added up."""
    text = ""
    token = re.compile(
        r'"""[ \t]*\n(?P<block>.*?)(?<!\\)"""'
        r'|FULL_PRODUCT_NAME\.replaceAll\("(?P<from>[^"]*)", "(?P<to>[^"]*)"\)'
        r'|(?P<product>FULL_PRODUCT_NAME)'
        # Jolt has no semantic highlighting with many colors.
        r'|(?P<rainbow>RainbowHighlighter\.generatePaletteExample\("[^"]*"\))'
        r'|"(?P<string>(?:[^"\\]|\\.)*)"',
        re.S,
    )
    for match in token.finditer(expression):
        if match["block"] is not None:
            text += unescaped("\n".join(line.rstrip() for line in textwrap.dedent(match["block"]).split("\n")))
        elif match["from"] is not None:
            text += PRODUCT.replace(match["from"], match["to"])
        elif match["product"]:
            text += PRODUCT
        elif match["string"] is not None:
            text += unescaped(match["string"])
    return text


def demo_text(page, path):
    source = read(path)
    if page == "MARKDOWN":
        return read(MARKDOWN_TEXT)
    if path.endswith(".kt"):
        text = re.search(r'BASE_DEMO_TEXT = """(.*?)"""', source, re.S)[1]
        folded = re.search(r'STRING_TO_FOLD = (\w+)\.message\("([^"]+)"\)', source)
        text = text.replace("$STRING_TO_FOLD", message(folded[1], folded[2])).replace('${"$"}', "$")
        text = re.sub(r'\$\{(\w+)\.message\("([^"]+)"\)\}', lambda match: message(match[1], match[2]), text)
        for name, other in SITES:
            text = text.replace(name, other)
        return text
    constant_text = re.search(r"\bDEMO_TEXT\s*=(.*?);\n", source, re.S)
    return java_text(constant_text[1] if constant_text else re.search(r"String getDemoText\(\) \{(.*?);\n  \}", source, re.S)[1])


def sample(page, path):
    """The text that shows a page's options, the keys of its tags and hints, and the colors that tags stand for."""
    if page == "VCS":
        return None
    if page == "TOML":
        return TOML_TEXT, {}, {}, {}
    source, owner = read(path), class_name(path)

    def key(name):
        full = name if "." in name else imported(name, path) or constant(name, owner)
        full = ".".join(full.split(".")[-2:])
        return full if full in FOUND else sys.exit(f"{path}: no {full}")

    tags, hints = {}, {}
    for before, tag, name in re.findall(r'(\w*(?:\.put)?\(\s*|,\s*)"(\w+)",\s*(\w+\.[A-Z]\w+|[A-Z][A-Z_]+)\b', source):
        if not before.rstrip().endswith("Key("):
            (hints if before.startswith("INLINE_ELEMENTS") else tags)[tag] = key(name)
    tags |= {tag: key(name) for tag, name in re.findall(r'\bdescriptors\["(\w+)"\] = (\w+\.\w+)', source)}
    colors = {tag: key(name) for tag, name in re.findall(r'COLOR_KEY_MAPPING\["(\w+)"\] = ([\w.]+)', source)}
    return demo_text(page, path), tags, hints, colors


def raw(text):
    hashes = "#"
    while f'"{hashes}' in text:
        hashes += "#"
    return f'r{hashes}"{text}"{hashes}'


def quoted(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def header(sources, about):
    lines = ["// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license."]
    lines += ["// Modified by the Jolt authors: ported to Rust from these files in intellij-community:"]
    lines += [f"// - {source}" for source in sources]
    return "\n".join(lines) + f"\n\n//! {about}\n//! Written by `scripts/color-pages.py`.\n\n"


def main():
    pages = {}
    for page, path in PAGES:
        pages[page] = options(path) + (errors() if page == "GENERAL" else [])
        print(f"{page}: {len(pages[page])}", file=sys.stderr)
    text = header([path for _, path in PAGES if path] + [ERRORS], "The options of the color pages: their names, with their groups, and keys.")
    text += "use super::model::{ColorKind, SchemeOption, attributes, color};\n\n"
    for page, found in pages.items():
        text += f"pub const {page}: &[SchemeOption] = &[\n"
        for kind, name, full, color in found:
            external = FOUND[full][0]
            if kind == "Attributes":
                text += f"    attributes({quoted(name)}, {quoted(external)}),\n"
            else:
                kinds = "".join(part.capitalize() for part in color.split("_"))
                if full in BY_SYSTEM:
                    mac, other = BY_SYSTEM[full]
                    key = f"if cfg!(target_os = \"macos\") {{ {quoted(mac)} }} else {{ {quoted(other)} }}"
                else:
                    key = quoted(external)
                text += f"    color({quoted(name)}, {key}, ColorKind::{kinds}),\n"
        text += "];\n\n"
    with open("crates/jolt-settings/src/pages/color_scheme/options.rs", "w", encoding="utf-8") as file:
        file.write(text.rstrip("\n") + "\n")

    samples = {page: sample(page, path) for page, path in PAGES}
    about = "The texts that show the options of the color pages: with tags around the places that have a key's attributes."
    paths = [path for page, path in PAGES if path and samples[page]] + [MARKDOWN_TEXT]
    text = header(paths, about) + "use super::preview::SampleText;\n\n"
    for page, found in samples.items():
        if found is None:
            continue
        demo, *maps = found
        file = f"Some({quoted(LANGUAGES[page])})" if page in LANGUAGES else "None"
        text += f"pub const {page}: SampleText = SampleText {{\n    file: {file},\n"
        for name, known in zip(("tags", "hints", "colors"), maps):
            entries = "".join(f"({quoted(tag)}, {quoted(FOUND[full][0])}), " for tag, full in known.items())
            text += f"    {name}: &[{entries}],\n"
        text += f"    text: {raw(demo)},\n}};\n\n"
    with open("crates/jolt-settings/src/pages/color_scheme/samples.rs", "w", encoding="utf-8") as file:
        file.write(text.rstrip("\n") + "\n")

    tables, sources = {"ATTRIBUTES": {}, "COLORS": {}}, set()
    marked = [[("Attributes", None, full, None) for keys in found[1:3] for full in keys.values()] for found in samples.values() if found]
    for found in [*pages.values(), *marked]:
        for kind, _, full, _ in found:
            table = tables["ATTRIBUTES" if kind == "Attributes" else "COLORS"]
            while (after := fallback(full)) is not None:
                table[FOUND[full][0]] = FOUND[after][0]
                if FOUND[full][2]:
                    sources.add(FOUND[full][2])
                full = after
    keys = {FOUND[full][0] for found in pages.values() for kind, _, full, _ in found if kind == "Color"}
    keys |= {name for names in BY_SYSTEM.values() for name in names}
    colors, files = default_colors(keys)
    about = "What a color key takes its value from where a scheme has none for it (`getFallbackAttributeKey`, `getDefaultColor`)."
    text = header(sorted(sources | files), about)
    for name, table in tables.items():
        text += f"/// By key, sorted.\npub(crate) const {name}: &[(&str, &str)] = &[\n"
        text += "".join(f"    ({quoted(key)}, {quoted(value)}),\n" for key, value in sorted(table.items())) + "];\n\n"
    text += "/// The colors of keys without a fallback, for light and for dark themes, as ARGB. By key, sorted.\n"
    text += "pub(crate) const DEFAULT_COLORS: &[(&str, u32, u32)] = &[\n"
    text += "".join(f"    ({quoted(key)}, 0x{light:08X}, 0x{dark:08X}),\n" for key, (light, dark) in sorted(colors.items())) + "];\n"
    with open("crates/jolt-theme/src/fallback_keys.rs", "w", encoding="utf-8") as file:
        file.write(text.rstrip("\n") + "\n")


main()
