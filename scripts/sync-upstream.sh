#!/usr/bin/env bash
# Copies the upstream intellij-community files that Jolt bundles verbatim (theme JSON and SVG icons)
# out of the checkout in upstream/intellij-community. Files are read with `git show`, so paths outside
# the sparse checkout work too. Run it again after updating the checkout to pick up upstream changes.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
upstream="$root/upstream/intellij-community"

if [[ ! -d "$upstream/.git" ]]; then
  echo "error: $upstream is missing; clone it first (see docs/architecture.md)" >&2
  exit 1
fi

copy() { # copy <upstream path> <destination>; fails if the file does not exist upstream
  mkdir -p "$(dirname "$2")"
  git -C "$upstream" show "HEAD:$1" > "$2"
}

# Deletes earlier copies in a destination folder, keeping its README.md.
clear_copies() {
  mkdir -p "$1"
  find "$1" -type f ! -path "$1/README.md" -delete
  find "$1" -mindepth 1 -type d -empty -delete
}

# Copies an icon with its _dark variant and those for sharp screens.
copy_icon() {
  copy "$1" "$2"
  local variant
  for variant in _dark @2x @2x_dark; do
    copy_if_present "${1%.svg}$variant.svg" "${2%.svg}$variant.svg"
  done
}

copy_if_present() {
  if git -C "$upstream" cat-file -e "HEAD:$1" 2>/dev/null; then copy "$1" "$2"; fi
}

# Themes: the New UI and Islands chains, light and dark, with the classic parents they inherit from.
themes_dst="$root/crates/jolt-theme/themes"
clear_copies "$themes_dst"
for path in \
  platform/platform-resources/src/themes/darcula.theme.json \
  platform/platform-resources/src/themes/intellijlaf.theme.json \
  platform/platform-resources/src/themes/expUI/expUI_dark.theme.json \
  platform/platform-resources/src/themes/expUI/expUI_light.theme.json \
  platform/platform-resources/src/themes/expUI/expUI_light_with_light_header.theme.json \
  platform/platform-resources/src/themes/islands/ManyIslandsDark.theme.json \
  platform/platform-resources/src/themes/islands/ManyIslandsLight.theme.json \
  platform/platform-resources/src/themes/islands/ManyIslandsDarcula.theme.json \
  platform/platform-resources/src/themes/islands/HighContrast.theme.json
do
  copy "$path" "$themes_dst/$(basename "$path")"
done

# Editor color schemes: the bundled Default and Darcula schemes and the New UI and Islands schemes.
schemes_dst="$root/crates/jolt-theme/schemes"
clear_copies "$schemes_dst"
for path in \
  platform/platform-resources/src/DefaultColorSchemesManager.xml \
  platform/platform-resources/src/themes/expUI/expUI_darkScheme.xml \
  platform/platform-resources/src/themes/expUI/expUI_lightScheme.xml \
  platform/platform-resources/src/themes/expUI/expUI_darculaContrastScheme.xml \
  platform/platform-resources/src/themes/islands/IslandSchemeDark.xml \
  platform/platform-resources/src/themes/islands/highContrastScheme.xml \
  plugins/markdown/core/resources/colorSchemes/MarkdownDefault.xml \
  plugins/markdown/core/resources/colorSchemes/MarkdownDarcula.xml \
  plugins/sh/core/resources/colors/ShDefault.xml \
  plugins/sh/core/resources/colors/ShDarcula.xml \
  plugins/yaml/backend/resources/colorSchemes/YAMLDefault.xml \
  plugins/yaml/backend/resources/colorSchemes/YAMLDarcula.xml \
  xml/xml-common/resources/colorSchemes/XmlDarcula.xml \
  xml/xml-common/resources/colorSchemes/XmlHighContrast.xml \
  python/python-syntax/resources/colorSchemes/PythonDefault.xml \
  python/python-syntax/resources/colorSchemes/PythonDarcula.xml
do
  copy "$path" "$schemes_dst/$(basename "$path")"
done

# The icons that crates/jolt-icons/icons.txt lists, most of them as whole folders.
icons_dst="$root/crates/jolt-icons/icons"
clear_copies "$icons_dst"
python3 "$root/scripts/sync-icons.py" "$upstream" "$root/crates/jolt-icons/icons.txt" "$icons_dst" > /dev/null

# Action descriptors: every file with an <actions> section in the platform and in the Git plugin
# (git4idea, whose features Jolt ports), those of IntelliJ IDEA's own customization of the platform,
# the message bundles that hold their texts, and the keymaps.
# Copied under crates/jolt-actions/upstream/ at their upstream paths.
actions_dst="$root/crates/jolt-actions/upstream"
action_roots="platform plugins/git4idea"
clear_copies "$actions_dst"
descriptors="$(git -C "$upstream" grep -l '<actions' HEAD -- 'platform/*.xml' 'plugins/git4idea/*.xml' | sed 's/^HEAD://' \
  | grep -v -E '/(test|tests|testData|testSrc|testResources|jewel|build)/|Test')
idea/customization/min/resources/intellij.platform.customization.min.xml"
for path in $descriptors; do
  copy "$path" "$actions_dst/$path"
done
# UIBundle, IdeBundle, ExecutionBundle, CodeStyleBundle, DvcsBundle, FindBundle, ApplicationBundle,
# DiffBundle, InspectionsBundle, KeyMapBundle, LspBundle, OptionsBundle, PlatformEditorBundle, ProblemsViewBundle, ProjectConceptBundle, BookmarkBundle
# and SmRunnerBundle hold texts the UI's code sets (tooltips, widget names) beside the descriptors' own bundles.
bundles="BookmarkBundle SmRunnerBundle ActionsBundle UIBundle IdeBundle ExecutionBundle CodeStyleBundle DvcsBundle FindBundle ApplicationBundle DiffBundle InspectionsBundle KeyMapBundle LspBundle OptionsBundle PlatformEditorBundle ProblemsViewBundle ProjectConceptBundle $(for path in $descriptors; do git -C "$upstream" show "HEAD:$path"; done \
  | grep -o 'resource-bundle="messages\.[A-Za-z0-9_]*"' | sed 's/.*messages\.\(.*\)"/\1/' | sort -u)"
bundles="$(tr ' ' '\n' <<< "$bundles" | sort -u | tr '\n' ' ')"
all_files="$(git -C "$upstream" ls-tree -r HEAD --name-only -- $action_roots)"
for bundle in $bundles; do
  path="$(grep -E "/messages/$bundle\.properties$" <<< "$all_files" | grep -v -E '/(test|testData)/' | head -1)"
  if [[ -n "$path" ]]; then copy "$path" "$actions_dst/$path"; else echo "warning: no bundle $bundle" >&2; fi
done
# The texts of the Markdown plugin's actions in crates/jolt-actions/src/markdown_actions.xml.
markdown_bundle=plugins/markdown/core/resources/messages/MarkdownBundle.properties
copy "$markdown_bundle" "$actions_dst/$markdown_bundle"
images_bundle=images/resources/messages/ImagesBundle.properties
copy "$images_bundle" "$actions_dst/$images_bundle"

# The texts of the terminal, and of its actions in crates/jolt-actions/src/terminal_actions.xml.
terminal_bundle=plugins/terminal/resources/messages/TerminalBundle.properties
copy "$terminal_bundle" "$actions_dst/$terminal_bundle"
# The keymaps of the platform and of the keymap plugins IntelliJ IDEA Community bundles.
for keymaps in platform/platform-resources/src/keymaps plugins/keymaps/{eclipse,netbeans5.6,visual-studio}-keymap/resources/keymaps; do
  git -C "$upstream" ls-tree HEAD --name-only -- "$keymaps/" | while read -r keymap; do
    copy "$keymap" "$actions_dst/$keymap"
  done
done
# The plugin each descriptor belongs to, which the keymap groups its actions by.
python3 "$root/scripts/plugin-descriptors.py" "$upstream" "$actions_dst" > "$actions_dst/plugins.txt"
# The actions that are toggles, which lists of actions show with a switch.
python3 "$root/scripts/toggle-actions.py" "$upstream" "$actions_dst" "$root/crates/jolt-actions/src" > "$actions_dst/toggles.txt"
# The texts of the actions that name themselves in their constructor.
python3 "$root/scripts/action-texts.py" "$upstream" "$actions_dst" > "$actions_dst/texts.txt"
echo "synced $(wc -w <<< "$descriptors" | tr -d ' ') action descriptors and $(wc -w <<< "$bundles" | tr -d ' ') bundles"

# The icons the action descriptors name (AllIcons and the modules' own icon classes), which popup
# menus show: each field's New UI icon (the first path its class loads) with its _dark variant,
# and the map from the field to the icon in crates/jolt-icons/action-icons.txt. What icons.txt leaves out has no line in it.
action_icons="$root/crates/jolt-icons/action-icons.txt"
action_icon_list="$(grep -rhoE 'icon="[A-Za-z0-9_.]+"' "$actions_dst" "$root"/crates/jolt-actions/src/*.xml | sed 's/^icon="//; s/"$//; s/^com\.intellij\.icons\.//' | sort -u \
  | python3 -c '
import fnmatch, re, subprocess, sys
upstream = sys.argv[1]
left_out = [line[1:].strip() for line in open(sys.argv[2]) if line.startswith("-")]
files = subprocess.run(["git", "-C", upstream, "ls-files"], capture_output=True, text=True, check=True).stdout.split()
def show(path):
    return subprocess.run(["git", "-C", upstream, "show", "HEAD:" + path], capture_output=True, text=True, check=True).stdout
def fields_of(path, name):
    """Each icon field of an icon class file, by its name under the class, and the path it loads first."""
    fields, classes = {}, []
    for line in show(path).splitlines():
        opened = re.search(r"public (?:static )?final class (\w+)", line)
        if opened:
            classes.append(opened.group(1))
            continue
        field = re.search(r"public static final @NotNull Icon (\w+) = load\(\"([^\"]+)\"", line)
        if field:
            nested = classes[1:] if classes and classes[0] == name else classes
            fields[".".join(nested + [field.group(1)])] = field.group(2)
        elif line.strip() == "}" and classes:
            classes.pop()
    return fields
def local_path(source):
    """Where an icon goes under crates/jolt-icons/icons: from platform/icons/src, else from its icons folder."""
    rel = source.split("/icons/src/", 1)
    return rel[1] if len(rel) == 2 else source.split("/icons/", 1)[1] if "/icons/" in source else source
classes = {}
for reference in sys.stdin.read().split():
    owner, _, field = reference.rpartition(".")
    # The class after its packages, and those in it.
    parts = owner.split(".")
    at = next((i for i, part in enumerate(parts) if part[:1].isupper()), len(parts) - 1)
    name, nested = parts[at], ".".join(parts[at + 1:])
    if name not in classes:
        sources = [f for f in files if re.search(r"/" + name + r"\.(java|kt)$", f)]
        classes[name] = (sources[0], fields_of(sources[0], name)) if sources else None
    if classes[name] is None:
        continue
    class_file, fields = classes[name]
    loaded = fields.get(nested + "." + field if nested else field)
    if loaded is None:
        continue
    if name == "AllIcons":
        source = "platform/icons/src/" + loaded
    else:
        module = re.split(r"/(?:src|gen)/", class_file)[0]
        matches = [f for f in files if f.startswith(module + "/") and f.endswith("/" + loaded)]
        if not matches:
            continue
        source = matches[0]
    if not any(fnmatch.fnmatchcase(source, pattern) for pattern in left_out):
        print(reference, local_path(source), source, sep="\t")
' "$upstream" "$root/crates/jolt-icons/icons.txt")"
{
  echo "# The icons the action descriptors name, and their New UI icons (generated by scripts/sync-upstream.sh)."
  cut -f1,2 <<< "$action_icon_list" | tr '\t' '='
} > "$action_icons"
while IFS=$'\t' read -r reference rel source; do
  copy_icon "$source" "$icons_dst/$rel"
done <<< "$action_icon_list"
echo "synced $(wc -l <<< "$action_icon_list" | tr -d ' ') action icons"

# The message bundles that hold the Settings dialog's page names and descriptions, listed in
# crates/jolt-settings/bundles.txt. Copied under crates/jolt-settings/upstream/ at their upstream paths.
settings_dst="$root/crates/jolt-settings/upstream"
clear_copies "$settings_dst"
# Git's pages come from the git4idea plugin, Code Folding has options of the XML and Markdown ones, and Color Scheme has a page
# for each language.
settings_files="$(git -C "$upstream" ls-tree -r HEAD --name-only -- platform plugins/git4idea plugins/markdown plugins/yaml xml json \
  python/python-syntax)"
grep -v -e '^#' -e '^\s*$' "$root/crates/jolt-settings/bundles.txt" | while read -r bundle; do
  path="$(grep -E "/messages/$bundle\.properties$" <<< "$settings_files" | grep -v -E '/(test|testData)/' | head -1 || true)"
  if [[ -n "$path" ]]; then copy "$path" "$settings_dst/$path"; else echo "warning: no bundle $bundle" >&2; fi
done
# The settings search's stop words (`SearchableOptionsRegistrarImpl.loadStopWords`).
copy "platform/platform-resources-en/src/search/ignore.txt" "$settings_dst/platform/platform-resources-en/src/search/ignore.txt"

# JetBrains Mono (SIL Open Font License 1.1), every weight, as the editor's font settings offer
# them. OFL.txt and README.md next to the fonts are kept: OFL.txt comes from each font's own
# repository.
fonts_dst="$root/crates/jolt-ui/fonts/jetbrains-mono"
for weight in Thin ThinItalic ExtraLight ExtraLightItalic Light LightItalic Regular Italic Medium MediumItalic \
  SemiBold SemiBoldItalic Bold BoldItalic ExtraBold ExtraBoldItalic; do
  copy "platform/jewel/int-ui/int-ui-standalone/src/main/resources/fonts/jetbrains-mono/JetBrainsMono-$weight.ttf" \
    "$fonts_dst/JetBrainsMono-$weight.ttf"
done

# Inter (SIL Open Font License 1.1), the New UI's UI font: the copy in the JetBrains Runtime that
# IntelliJ renders its UI with (Inter 3.019; jewel's copy in intellij-community is Inter 4, whose
# glyphs and advances differ). The runtime is the one the intellij-community build downloads; build
# it first (see docs/architecture.md). Kept as they are when no build is found.
fonts_dst="$root/crates/jolt-ui/fonts/inter"
jbr_fonts="$(find "$HOME/Library/Caches/JetBrains/MonorepoBazel" "$HOME/.cache/JetBrains/MonorepoBazel" \
  -path '*jbr*/lib/fonts/Inter-Regular.otf' 2>/dev/null | head -1 | xargs -I{} dirname {} 2>/dev/null || true)"
if [[ -n "$jbr_fonts" ]]; then
  for weight in Regular Italic SemiBold SemiBoldItalic; do
    cp "$jbr_fonts/Inter-$weight.otf" "$fonts_dst/Inter-$weight.otf"
  done
else
  echo "no JetBrains Runtime from an intellij-community build found: Inter not updated" >&2
fi

commit="$(git -C "$upstream" rev-parse HEAD)"
echo "$commit" > "$root/upstream.lock"
echo "synced themes and $(find "$icons_dst" -name '*.svg' | wc -l | tr -d ' ') icon files from intellij-community $commit"
