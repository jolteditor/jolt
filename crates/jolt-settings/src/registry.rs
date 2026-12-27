// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/options/ex/ConfigurableExtensionPointUtil.java
// - platform/platform-impl/src/com/intellij/openapi/options/ex/Weighted.java
// - platform/platform-impl/resources/intellij.platform.ide.impl.xml (the groupConfigurable and page declarations)
// - platform/lang-impl/resources/intellij.platform.lang.impl.xml (the page declarations)
// - platform/external-system-impl/resources/META-INF/ExternalSystemExtensions.xml (Build Tools)
// - platform/xdebugger-impl/ui/resources/intellij.platform.debugger.impl.ui.xml (Debugger)
// - platform/platform-impl/presentation-assistant/resources/intellij.platform.ide.presentationAssistant.xml
// - platform/settings-sync-core/resources/intellij.settingsSync.core.xml (Backup and Sync)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/configurable/VcsManagerConfigurable.java (its children)
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorAndFontOptions.java (its children)

//! The Settings dialog's pages: IntelliJ's groups (`groupConfigurable`) and the platform pages Jolt
//! shows, declared with IntelliJ's ids, parents, weights and message keys, and built into a tree as
//! `ConfigurableExtensionPointUtil` builds it: each group's children sorted by weight, highest
//! first, then by name (`Weighted.COMPARATOR`).
//!
//! Pages of IntelliJ's own plugins (Java, Kotlin, Gradle, ...) are left out; pages Jolt has not
//! ported yet are listed, so the dialog has IntelliJ's shape, and show an empty page.

use jolt_actions::Bundles;
use rust_embed::RustEmbed;

use crate::pages::color_scheme;

#[derive(RustEmbed)]
#[folder = "upstream/"]
pub(crate) struct Upstream;

/// A group (`groupConfigurable`): its name and description come from `OptionsBundle`
/// (`configurable.group.<id>.settings.display.name` and `.description`).
struct GroupDecl {
    id: &'static str,
    parent: &'static str,
    weight: i32,
}

/// A page: its parent (a group or page id), its `groupWeight` and its name's bundle and key.
#[derive(Clone, Copy)]
struct PageDecl {
    id: &'static str,
    parent: &'static str,
    weight: i32,
    bundle: &'static str,
    key: &'static str,
}

const fn page(id: &'static str, parent: &'static str, weight: i32, bundle: &'static str, key: &'static str) -> PageDecl {
    PageDecl { id, parent, weight, bundle, key }
}

/// The declared pages and those of the color scheme (`ColorAndFontOptions.buildConfigurables`).
fn pages() -> impl Iterator<Item = PageDecl> {
    let colors = color_scheme::PAGES.iter().map(|info| page(info.id, color_scheme::ID, info.weight, info.bundle, info.key));
    PAGES.iter().copied().chain(colors)
}

/// The pages the tree marks with the project icon (`SettingsTreeView.findConfigurableProject`): those
/// declared as `projectConfigurable`, and those that aren't declared but made by such a page (Version
/// Control's, `VcsManagerConfigurable.buildConfigurables`). A declared page doesn't take after its parent,
/// and Inlay Hints, File Status Colors and Code Style (unless its scheme is the project's) say they aren't
/// the project's (`VariableProjectAppLevel`).
const PROJECT_PAGES: &[&str] = &[
    "preferences.general",
    "reference.settings.ide.settings.file-colors",
    "project.scopes",
    "preferences.pathVariables",
    "preferences.externalDependencies",
    "build.tools",
    "Errors",
    "fileTemplates",
    "File.Encoding",
    "editor.reader.mode",
    "project.propVCSSupport.Mappings",
    "project.propVCSSupport.Confirmation",
    "project.propVCSSupport.DirectoryMappings",
    "project.propVCSSupport.Issue.Navigation",
    "project.propVCSSupport.ChangelistConflict",
    "project.propVCSSupport.CommitDialog",
    "Shelf.Project.Settings",
    "vcs.log",
    "vcs.Git",
    "actions.on.save",
];

/// The topics of the pages' help (`getHelpTopic`) where they aren't the pages' ids; some have none.
const HELP_TOPICS: &[(&str, Option<&str>)] = &[
    ("preferences.accessibility", Some("settings.accessibility")),
    ("consents", Some("preferences.usage.statistics")),
    ("ide.date.format", Some("reference.date.formats")),
    ("preferences.language.and.region", Some("language-region-settings")),
    ("http.certificates", Some("reference.idesettings.server.certificates")),
    ("preferences.externalDependencies", Some("Required_Plugin")),
    ("trusted.hosts", Some("Project_security")),
    ("com.intellij.platform.ide.impl.presentationAssistant.PresentationAssistantConfigurable", None),
    ("editor.preferences.appearance", Some("reference.settingsdialog.IDE.editor.appearance")),
    ("editor.breadcrumbs", Some("reference.settings.editor.general.breadcrumbs")),
    ("editor.preferences.completion", Some("reference.settingsdialog.IDE.editor.code.completion")),
    ("editor.preferences.completion.popup", Some("reference.settingsdialog.IDE.editor.code.completion")),
    ("editor.preferences.completion.inline", Some("reference.settingsdialog.IDE.editor.completion.inline")),
    ("editor.preferences.folding", Some("reference.settingsdialog.IDE.editor.code.folding")),
    ("editor.preferences.tabs", Some("reference.settingsdialog.IDE.editor.tabs")),
    ("editor.preferences.gutterIcons", Some("reference.settings.editor.gutter.icons")),
    ("editor.preferences.smartKeys", Some("reference.settingsdialog.IDE.editor.smartkey")),
    ("editor.preferences.webOptions", Some("reference.settings.editor.smart.keys.web")),
    ("editor.preferences.jsonOptions", Some("reference.settings.editor.smart.keys.json")),
    ("editor.preferences.yamlOptions", Some("reference.settings.editor.smart.keys.yaml")),
    ("Settings.Markdown.SmartKeys", Some("reference.settings.editor.smart.keys.markdown")),
    ("editor.stickyLines", None),
    ("editor.preferences.fonts.default", Some("reference.settingsdialog.IDE.editor.colors")),
    ("preferences.sourceCode", Some("reference.settingsdialog.IDE.globalcodestyle")),
    ("Errors", Some("preferences.inspections")),
    ("fileTemplates", Some("fileTemplates.templates")),
    ("File.Encoding", Some("reference.settingsdialog.project.file.encodings")),
    ("inlay.hints", Some("settings.inlays")),
    ("editor.reader.mode", Some("settings.reader.mode")),
    ("project.propVCSSupport.DirectoryMappings", Some("project.propVCSSupport.Mappings")),
    ("project.propVCSSupport.CommitDialog", Some("reference.settings.VCS.CommitDialog")),
    ("Shelf.Project.Settings", Some("project.propVCSSupport.Shelf")),
    ("file.status.colors", Some("reference.versionControl.highlight")),
    ("vcs.log", Some("reference.settings.VCS.Log")),
    ("vcs.Git", Some("project.propVCSSupport.VCSs.Git")),
    ("build.tools", Some("Settings_Build_Tools")),
    ("project.propDebugger", Some("reference.idesettings.debugger")),
    ("analysis.ignore.defaults", None),
    ("actions.on.save", Some("settings.actions.on.save")),
    ("settings.sync", None),
    ("advanced.settings", Some("Advanced_settings")),
];

const ROOT: &str = "root";
const IDE: &str = "messages.IdeBundle";
const APPLICATION: &str = "messages.ApplicationBundle";
const VCS: &str = "messages.VcsBundle";

/// `intellij.platform.ide.impl.xml`: the groups Jolt has pages in.
const GROUPS: &[GroupDecl] = &[
    GroupDecl { id: "appearance", parent: ROOT, weight: 70 },
    GroupDecl { id: "editor", parent: ROOT, weight: 60 },
    GroupDecl { id: "build", parent: ROOT, weight: 30 },
    GroupDecl { id: "language", parent: ROOT, weight: 20 },
    GroupDecl { id: "tools", parent: ROOT, weight: 10 },
];

/// The pages, from the platform's descriptors (`applicationConfigurable`, `projectConfigurable`,
/// `editorOptionsProvider`) and the children `VcsManagerConfigurable` adds.
const PAGES: &[PageDecl] = &[
    // Appearance & Behavior.
    page("preferences.lookFeel", "appearance", 150, IDE, "title.appearance"),
    page("preferences.accessibility", "appearance", 140, IDE, "configurable.AccessibilityConfigurable.display.name"),
    page("preferences.customizations", "appearance", 130, IDE, "title.customizations"),
    page("preferences.general", "appearance", 120, IDE, "title.general"),
    page("consents", "preferences.general", 0, IDE, "consent.configurable"),
    page("ide.date.format", "preferences.general", 0, IDE, "date.time.format.configurable"),
    page("http.proxy", "preferences.general", 0, IDE, "http.proxy.configurable"),
    page("preferences.language.and.region", "preferences.general", 0, IDE, "title.language.and.region"),
    page("http.certificates", "preferences.general", 0, "messages.UIBundle", "configurable.CertificateConfigurable.display.name"),
    page("preferences.updates", "preferences.general", 0, IDE, "updates.settings.title"),
    page("reference.settings.ide.settings.file-colors", "appearance", 112, IDE, "configurable.file.colors"),
    page("project.scopes", "appearance", 111, IDE, "scopes.display.name"),
    page("reference.settings.ide.settings.notifications", "appearance", 110, IDE, "configurable.notifications.name"),
    page("reference.idesettings.quicklists", "appearance", 0, IDE, "configurable.quick.lists.name"),
    page("preferences.externalDependencies", "appearance", 0, IDE, "configurable.ExternalDependenciesConfigurable.display.name"),
    page("trusted.hosts", "appearance", 0, IDE, "configurable.trusted.hosts.display.name"),
    page("preferences.pathVariables", "appearance", -10, APPLICATION, "title.path.variables"),
    page(
        "com.intellij.platform.ide.impl.presentationAssistant.PresentationAssistantConfigurable",
        "appearance",
        -15,
        IDE,
        "presentation.assistant.settings",
    ),
    // Keymap.
    page("preferences.keymap", ROOT, 65, "messages.KeyMapBundle", "keymap.display.name"),
    // Editor.
    page("preferences.editor", "editor", 190, APPLICATION, "title.editor"),
    page("editor.preferences.appearance", "preferences.editor", 0, APPLICATION, "tab.editor.settings.appearance"),
    page("editor.breadcrumbs", "preferences.editor", 0, APPLICATION, "configurable.breadcrumbs"),
    page("editor.preferences.completion", "preferences.editor", 0, APPLICATION, "title.code.completion"),
    // `CompletionConfigurable.getConfigurables`: in the order they are declared, not by name.
    page("editor.preferences.completion.popup", "editor.preferences.completion", 1, APPLICATION, "title.code.completion.popup"),
    page("editor.preferences.completion.inline", "editor.preferences.completion", 0, APPLICATION, "title.code.completion.inline"),
    page("editor.preferences.folding", "preferences.editor", 0, APPLICATION, "group.code.folding"),
    page("editor.preferences.tabs", "preferences.editor", 0, APPLICATION, "configurable.editor.tabs.display.name"),
    page("editor.preferences.gutterIcons", "preferences.editor", 0, IDE, "configurable.GutterIconsConfigurable.display.name"),
    page(
        "reference.settingsdialog.IDE.editor.postfix.templates",
        "preferences.editor",
        0,
        IDE,
        "configurable.Postfix.Completion.display.name",
    ),
    page("editor.preferences.smartKeys", "preferences.editor", 0, APPLICATION, "group.smart.keys"),
    page("editor.preferences.webOptions", "editor.preferences.smartKeys", 0, "messages.XmlBundle", "web.editor.configuration.title"),
    // `EditorSmartKeysConfigurable.getConfigurables`: in the order they are declared.
    page("editor.preferences.yamlOptions", "editor.preferences.smartKeys", 3, "messages.YAMLBundle", "yaml.smartkeys.option.title"),
    page(
        "editor.preferences.jsonOptions",
        "editor.preferences.smartKeys",
        2,
        "messages.JsonBundle",
        "configurable.JsonSmartKeysConfigurable.display.name",
    ),
    page(
        "Settings.Markdown.SmartKeys",
        "editor.preferences.smartKeys",
        1,
        "messages.MarkdownBundle",
        "markdown.smart.keys.configurable.name",
    ),
    page("editor.stickyLines", "preferences.editor", 0, APPLICATION, "configurable.sticky.lines"),
    page("preferences.editor.code.editing", "editor", 189, APPLICATION, "title.code.editing"),
    page("editor.preferences.fonts.default", "editor", 188, IDE, "configurable.font.name"),
    page("reference.settingsdialog.IDE.editor.colors", "editor", 180, APPLICATION, "title.colors.and.fonts"),
    page("preferences.sourceCode", "editor", 170, IDE, "configurable.CodeStyle.display.name"),
    page("Errors", "editor", 160, "messages.CodeInsightBundle", "configurable.InspectionToolsConfigurable.display.name"),
    page("fileTemplates", "editor", 150, IDE, "title.file.templates"),
    page("File.Encoding", "editor", 140, IDE, "file.encodings.configurable"),
    page("editing.templates", "editor", 130, "messages.CodeInsightBundle", "templates.settings.page.title"),
    page("preferences.fileTypes", "editor", 120, "messages.FileTypesBundle", "filetype.settings.title"),
    page("inlay.hints", "editor", 1, APPLICATION, "settings.hints"),
    page("preferences.intentionPowerPack", "editor", 0, "messages.CodeInsightBundle", "intention.settings"),
    page("editor.reader.mode", "editor", 0, "messages.LangBundle", "title.reader.mode"),
    page("preferences.toDoOptions", "editor", 0, IDE, "title.todo"),
    // Plugins.
    page("preferences.pluginManager", ROOT, 55, IDE, "title.plugins"),
    // Version Control.
    page("project.propVCSSupport.Mappings", ROOT, 45, VCS, "version.control.main.configurable.name"),
    page(
        "project.propVCSSupport.Confirmation",
        "project.propVCSSupport.Mappings",
        0,
        VCS,
        "configurable.VcsGeneralConfigurationConfigurable.display.name",
    ),
    page(
        "project.propVCSSupport.DirectoryMappings",
        "project.propVCSSupport.Mappings",
        0,
        VCS,
        "configurable.VcsDirectoryConfigurationPanel.display.name",
    ),
    page(
        "project.propVCSSupport.Issue.Navigation",
        "project.propVCSSupport.Mappings",
        0,
        VCS,
        "configurable.IssueNavigationConfigurationPanel.display.name",
    ),
    page(
        "project.propVCSSupport.ChangelistConflict",
        "project.propVCSSupport.Mappings",
        0,
        VCS,
        "configurable.ChangelistConflictConfigurable.display.name",
    ),
    page("project.propVCSSupport.CommitDialog", "project.propVCSSupport.Mappings", 0, VCS, "commit.dialog.configurable"),
    page("Shelf.Project.Settings", "project.propVCSSupport.Mappings", 0, VCS, "shelf.tab"),
    page("file.status.colors", "project.propVCSSupport.Mappings", 0, APPLICATION, "title.file.status.colors"),
    page("vcs.log", "project.propVCSSupport.Mappings", 0, "messages.VcsLogBundle", "vcs.log.settings.group.title"),
    page("vcs.Git", "project.propVCSSupport.Mappings", -500, "messages.GitBundle", "settings.git.option.group"),
    // Build, Execution, Deployment.
    page("build.tools", "build", 0, "messages.ExternalSystemBundle", "settings.build.tools.display.name"),
    page("project.propDebugger", "build", 0, "messages.XDebuggerBundle", "debugger.configurable.display.name"),
    // Languages & Frameworks.
    page("analysis.ignore.defaults", "language", 0, "messages.LangBundle", "analysis.ignore.settings.defaults.display.name"),
    // Tools.
    page("actions.on.save", "tools", 0, IDE, "actions.on.save.page.title"),
    page("diff.base", "tools", 0, "messages.DiffBundle", "configurable.DiffSettingsConfigurable.display.name"),
    page("preferences.externalTools", "tools", 0, "messages.ToolsBundle", "tools.settings.title"),
    page("reference.settings.ide.settings.web.browsers", "tools", 0, IDE, "browsers.settings"),
    // Backup and Sync.
    page("settings.sync", ROOT, 5, "messages.SettingsSyncBundle", "title.settings.sync"),
    // Advanced Settings.
    page("advanced.settings", ROOT, 0, APPLICATION, "title.advanced.settings"),
];

/// A node of the tree: a group, whose page lists its children, or a page.
#[derive(Clone, Debug)]
pub struct SettingsNode {
    pub id: &'static str,
    pub name: String,
    /// A group's description (`configurable.group.<id>.settings.description`).
    pub description: Option<String>,
    pub is_group: bool,
    /// Its settings belong to the project (`projectConfigurable`).
    pub project_level: bool,
    weight: i32,
    pub children: Vec<SettingsNode>,
}

impl SettingsNode {
    /// The node with `id` in this subtree, and the path of names to it.
    pub fn find(&self, id: &str) -> Option<&SettingsNode> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.find(id))
    }
}

/// The topic of the page's or the group's help, or of the first one above it that has any (`SettingsEditor.getHelpTopic`).
pub fn help_topic(id: &str) -> String {
    if GROUPS.iter().any(|group| group.id == id) {
        return format!("configurable.group.{id}.help.topic");
    }
    let Some(page) = pages().find(|page| page.id == id) else { return "preferences".to_owned() };
    let own = match HELP_TOPICS.iter().find(|(page, _)| *page == id) {
        Some((_, topic)) => *topic,
        None => Some(id).filter(|_| page.parent != color_scheme::ID),
    };
    own.map_or_else(|| help_topic(page.parent), str::to_owned)
}

/// The bundled message bundles the pages' names come from.
pub fn bundles() -> Bundles {
    let mut bundles = Bundles::default();
    for path in Upstream::iter() {
        if let Some(file) = Upstream::get(&path)
            && let Ok(text) = std::str::from_utf8(&file.data)
            && let Some((_, name)) = path.strip_suffix(".properties").and_then(|p| p.rsplit_once("/messages/"))
        {
            bundles.insert(format!("messages.{name}"), text);
        }
    }
    bundles
}

/// The tree's top level (`ConfigurableExtensionPointUtil.buildGroupTree`), its children sorted.
pub fn build_tree(bundles: &Bundles) -> Vec<SettingsNode> {
    build_children(ROOT, bundles)
}

/// The pages below `parent`, sorted.
pub fn children_of(parent: &str, bundles: &Bundles) -> Vec<SettingsNode> {
    build_children(parent, bundles)
}

fn build_children(parent: &str, bundles: &Bundles) -> Vec<SettingsNode> {
    let options = "messages.OptionsBundle";
    let mut children: Vec<SettingsNode> = GROUPS
        .iter()
        .filter(|group| group.parent == parent)
        .map(|group| SettingsNode {
            id: group.id,
            name: text(bundles, options, &format!("configurable.group.{}.settings.display.name", group.id)),
            description: bundles.get(options, &format!("configurable.group.{}.settings.description", group.id)).map(plain_text),
            is_group: true,
            project_level: false,
            weight: group.weight,
            children: build_children(group.id, bundles),
        })
        .chain(pages().filter(|page| page.parent == parent).map(|page| SettingsNode {
            id: page.id,
            name: text(bundles, page.bundle, page.key),
            description: None,
            is_group: false,
            project_level: PROJECT_PAGES.contains(&page.id),
            weight: page.weight,
            children: build_children(page.id, bundles),
        }))
        .collect();
    children.sort_by(|a, b| b.weight.cmp(&a.weight).then_with(|| natural_compare(&a.name, &b.name)));
    children
}

/// The bundle of a name that is no message, such as a language's.
pub(crate) const UNTRANSLATED: &str = "";

fn text(bundles: &Bundles, bundle: &str, key: &str) -> String {
    if bundle == UNTRANSLATED {
        return key.to_owned();
    }
    match bundles.get(bundle, key) {
        Some(value) => without_mnemonic(value),
        None => {
            log::warn!("no {key} in {bundle}");
            key.to_owned()
        }
    }
}

/// `BundleBase.replaceMnemonicAmpersand` for display: `\&` is a literal `&`; another `&` (or
/// `&&`) marks the mnemonic, which names do not show.
pub(crate) fn without_mnemonic(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'&') => {
                chars.next();
                out.push('&');
            }
            '&' => {
                if chars.peek() == Some(&'&') {
                    chars.next();
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// A description's text: its HTML tags left out and its whitespace collapsed.
fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub use jolt_ui::strings::natural_compare;

#[cfg(test)]
mod tests {
    use super::*;

    fn names(nodes: &[SettingsNode]) -> Vec<&str> {
        nodes.iter().map(|node| node.name.as_str()).collect()
    }

    /// The reference build's.
    #[test]
    fn pages_without_help_have_their_parents() {
        assert_eq!(help_topic("preferences.keymap"), "preferences.keymap");
        assert_eq!(help_topic("editor.preferences.tabs"), "reference.settingsdialog.IDE.editor.tabs");
        assert_eq!(help_topic("editor.stickyLines"), "preferences.editor");
        assert_eq!(help_topic(color_scheme::PAGES[0].id), color_scheme::ID);
        assert_eq!(help_topic("analysis.ignore.defaults"), "configurable.group.language.help.topic");
        assert_eq!(help_topic("settings.sync"), "preferences");
    }

    #[test]
    fn top_level_follows_weights() {
        let tree = build_tree(&bundles());
        assert_eq!(
            names(&tree),
            [
                "Appearance & Behavior",
                "Keymap",
                "Editor",
                "Plugins",
                "Version Control",
                "Build, Execution, Deployment",
                "Languages & Frameworks",
                "Tools",
                "Backup and Sync",
                "Advanced Settings"
            ]
        );
    }

    #[test]
    fn children_sort_by_weight_then_name() {
        let tree = build_tree(&bundles());
        let editor = tree.iter().find(|node| node.id == "editor").unwrap();
        assert_eq!(&names(&editor.children)[..4], ["General", "Code Editing", "Font", "Color Scheme"]);
        let general = editor.find("preferences.editor").unwrap();
        assert_eq!(
            names(&general.children),
            [
                "Appearance",
                "Breadcrumbs",
                "Code Completion",
                "Code Folding",
                "Editor Tabs",
                "Gutter Icons",
                "Postfix Completion",
                "Smart Keys",
                "Sticky Lines"
            ]
        );
        let vcs = tree.iter().find(|node| node.id == "project.propVCSSupport.Mappings").unwrap();
        assert_eq!(
            names(&vcs.children),
            [
                "Changelists",
                "Commit",
                "Confirmation",
                "Directory Mappings",
                "File Status Colors",
                "Issue Navigation",
                "Log",
                "Shelf",
                "Git"
            ]
        );
        // `FileStatusColorsConfigurable` isn't the project's.
        assert!(vcs.children.iter().all(|page| page.project_level != (page.id == "file.status.colors")));
        let colors = editor.find("reference.settingsdialog.IDE.editor.colors").unwrap();
        let languages = ["HTML", "JSON", "Markdown", "Python", "Shell Script", "TOML", "XML", "YAML"];
        assert_eq!(names(&colors.children), [&["General", "Language Defaults", "VCS"][..], &languages].concat());
        assert!(editor.description.as_deref().unwrap().starts_with("Personalize source code appearance"));
    }
}
