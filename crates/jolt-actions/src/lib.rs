//! The action system: IntelliJ's actions and groups, read from its action descriptors, with the
//! texts from its message bundles and the shortcuts from its keymaps.
//!
//! Actions are registered as data. Running them, and groups that compute their children at
//! runtime, come later.

mod action_tree;
mod bundle;
mod bundled_keymaps;
pub mod customization;
mod group;
mod group_mapping;
mod keymap;
mod menu;
mod properties;
mod registry;
mod restrictions;

use rust_embed::RustEmbed;

pub use action_tree::{Group, Node};
pub use bundle::Bundles;
pub use bundled_keymaps::{default_keymap_name, keymap_description_key, keymap_presentable_name};
pub use group::{Anchor, Child, GroupChildren};
pub use keymap::{KeyStroke, Keymap, MouseShortcut, ResolvedKeymap, Shortcut, sort_as_hash_map};
pub use menu::{MenuEntry, split_mnemonic, strip_mnemonic};
pub use registry::{ActionDef, ActionKind, ActionRegistry, KeymapOperation};
pub use restrictions::ShortcutRestrictions;

pub const DEFAULT_KEYMAP: &str = "$default";
/// The keymap IntelliJ uses by default on macOS.
pub const MAC_KEYMAP: &str = "Mac OS X 10.5+";

/// The root group of the main menu.
pub const MAIN_MENU: &str = "MainMenu";

#[derive(RustEmbed)]
#[folder = "upstream/"]
struct Upstream;

/// The actions that Jolt has beside IntelliJ's.
const JOLT_ACTIONS: &str = include_str!("jolt_actions.xml");
/// The terminal plugin's actions that Jolt has.
const TERMINAL_ACTIONS: &str = include_str!("terminal_actions.xml");

/// Descriptors read first, so their actions and groups take the first places: the core action sets
/// (`CoreActionsPrelude.CORE_ACTION_SET_PATHS`), then the modules the others depend on.
const CORE_DESCRIPTORS: &[&str] = &[
    "platform/lang-impl/resources/idea/PriorityEditorLangActions.xml",
    "platform/platform-impl/resources/idea/PlatformActions.xml",
    "platform/platform-impl/resources/idea/LangActions.xml",
    "platform/platform-api/resources/intellij.platform.ide.actions.xml",
    "platform/platform-impl/resources/intellij.platform.ide.impl.actions.xml",
    "platform/lang-impl/resources/intellij.platform.lang.impl.actions.xml",
    // Before Local History's (`intellij.platform.lvcs.impl`).
    "platform/recentFiles/frontend/resources/intellij.platform.recentFiles.frontend.xml",
];

/// The plugin each bundled descriptor belongs to, by scripts/plugin-descriptors.py; the others are
/// the platform's own.
const PLUGINS: &str = "plugins.txt";
/// The actions that are toggles (`ToggleAction`), by scripts/toggle-actions.py.
const TOGGLES: &str = "toggles.txt";
/// The texts of the actions that name themselves in their constructor, by scripts/action-texts.py.
const TEXTS: &str = "texts.txt";

#[derive(Clone)]
pub struct ActionSystem {
    pub registry: std::rc::Rc<ActionRegistry>,
    /// The keymap's shortcuts by the actions it lists itself or inherits.
    pub own: ResolvedKeymap,
    /// The same with those of the actions that use another's shortcuts.
    pub keymap: ResolvedKeymap,
    /// The message bundles the descriptors' texts came from, for texts actions set in code.
    pub bundles: std::rc::Rc<Bundles>,
    toggles: std::rc::Rc<std::collections::HashSet<String>>,
    /// Every bundled keymap, with the shortcuts the descriptors add to it.
    keymaps: std::rc::Rc<Vec<Keymap>>,
}

impl ActionSystem {
    /// Loads the bundled descriptors, bundles and keymaps, and resolves the keymap `keymap_name`.
    pub fn load_bundled(keymap_name: &str) -> Self {
        let mut bundles = Bundles::default();
        let mut descriptors = Vec::new();
        let mut keymaps = Vec::new();
        for path in Upstream::iter() {
            let Some(file) = Upstream::get(&path) else { continue };
            let Ok(text) = std::str::from_utf8(&file.data) else { continue };
            if let Some(name) = path.strip_suffix(".properties").and_then(|p| p.rsplit_once("/messages/")) {
                bundles.insert(format!("messages.{}", name.1), text);
            } else if path.contains("/keymaps/") && path.ends_with(".xml") {
                match Keymap::parse(text) {
                    Ok(keymap) => keymaps.push(keymap),
                    Err(error) => log::warn!("cannot read keymap {path}: {error}"),
                }
            } else if path.ends_with(".xml") {
                descriptors.push((path.to_string(), text.to_owned()));
            }
        }
        descriptors.sort_by_key(|(path, _)| {
            (CORE_DESCRIPTORS.iter().position(|core| core == path).unwrap_or(CORE_DESCRIPTORS.len()), path.clone())
        });

        let plugins = Upstream::get(PLUGINS).map(|file| String::from_utf8_lossy(&file.data).into_owned()).unwrap_or_default();
        let mut registry = ActionRegistry::default();
        for (path, xml) in &descriptors {
            let plugin = plugins.lines().filter_map(|line| line.split_once('\t')).find(|(of, _)| of == path).map(|(_, name)| name);
            if let Err(error) = registry.load_descriptor(xml, plugin, &bundles) {
                log::warn!("cannot read action descriptor {path}: {error}");
            }
        }
        for plugin in jolt_plugin_catalog::PLUGINS {
            if let Some(xml) = plugin.actions {
                registry
                    .load_descriptor(xml, Some(plugin.name), &bundles)
                    .unwrap_or_else(|error| panic!("invalid actions for {}: {error}", plugin.id));
            }
        }
        for (xml, plugin) in
            [(TERMINAL_ACTIONS, Some("Terminal")), (include_str!("image_actions.xml"), Some("Images")), (JOLT_ACTIONS, None)]
        {
            if let Err(error) = registry.load_descriptor(xml, plugin, &bundles) {
                log::warn!("cannot read the actions in jolt-actions: {error}");
            }
        }
        registry.apply_placements();
        let texts = Upstream::get(TEXTS).map(|file| String::from_utf8_lossy(&file.data).into_owned()).unwrap_or_default();
        for line in texts.lines().filter(|line| !line.starts_with('#')) {
            let mut columns = line.split('\t');
            if let (Some(id), Some(bundle), Some(key)) = (columns.next(), columns.next(), columns.next())
                && let Some(text) = bundles.get(bundle, key)
            {
                let argument = columns.next().unwrap_or_default();
                let text = if text.contains("{0}") { text.replace("{0}", argument) } else { format!("{argument}{text}") };
                registry.name(id, text);
            }
        }

        apply_keymap_operations(&mut keymaps, &registry.keymap_operations, &registry.shortcut_bindings);
        let toggles = Upstream::get(TOGGLES).map(|file| String::from_utf8_lossy(&file.data).into_owned()).unwrap_or_default();
        let toggles: std::collections::HashSet<_> = toggles.lines().filter(|line| !line.starts_with('#')).map(str::to_owned).collect();
        let system = Self {
            registry: registry.into(),
            own: ResolvedKeymap::default(),
            keymap: ResolvedKeymap::default(),
            bundles: bundles.into(),
            toggles: toggles.into(),
            keymaps: keymaps.into(),
        };
        system.with_keymap(keymap_name)
    }

    /// The same actions with the bundled keymap `name`.
    pub fn with_keymap(&self, name: &str) -> Self {
        let own = ResolvedKeymap::resolve(name, &self.keymaps).unwrap_or_else(|| {
            log::warn!("no keymap {name}");
            ResolvedKeymap::default()
        });
        Self { keymap: own.bound(&self.registry.shortcut_bindings), own, ..self.clone() }
    }

    pub fn has_keymap(&self, name: &str) -> bool {
        self.keymaps.iter().any(|keymap| keymap.name == name)
    }

    /// The names of the bundled keymaps to choose from (`KeymapManagerImpl.getKeymaps` with
    /// `KeymapSchemeManager.FILTER`).
    pub fn keymap_names(&self) -> impl Iterator<Item = &str> {
        self.keymaps.iter().map(|keymap| keymap.name.as_str()).filter(|name| bundled_keymaps::is_offered(name))
    }

    /// Whether the action is a `ToggleAction`.
    pub fn is_toggle(&self, id: &str) -> bool {
        self.toggles.contains(id)
    }

    /// Gives actions shortcuts of their own in place of the keymap's (a keymap edited by the user).
    pub fn set_shortcuts<'a>(&mut self, shortcuts: impl IntoIterator<Item = (&'a String, &'a Vec<Shortcut>)>) {
        for (id, shortcuts) in shortcuts {
            self.own.replace_shortcuts(id, shortcuts.clone());
        }
        self.keymap = self.own.bound(&self.registry.shortcut_bindings);
    }

    /// `KeymapImpl.getActionIds`: the actions with a shortcut that starts with `stroke`, in the order
    /// they were registered in; those in `edited`, the actions the user gave other shortcuts, first
    /// if the bundled keymap `bundled` has them without it.
    pub fn action_ids_with<'a>(&'a self, stroke: &KeyStroke, bundled: &ActionSystem, edited: &dyn Fn(&str) -> bool) -> Vec<&'a str> {
        let has = |system: &ActionSystem, id: &str| system.keymap.shortcuts(id).iter().any(|shortcut| shortcut.first == *stroke);
        let mut ids: Vec<&str> = self.keymap.action_ids().filter(|id| has(self, id)).collect();
        self.registry.sort_in_registration_order(&mut ids);
        ids.sort_by_key(|id| !(edited(id) && !has(bundled, id)));
        ids
    }

    /// `Keymap.getConflicts`: the other actions that a shortcut would clash with if `action_id` had
    /// it, and which of theirs do. A shortcut of one stroke clashes with any that starts with it.
    pub fn conflicts(&self, action_id: &str, shortcut: &Shortcut) -> Vec<(String, Vec<Shortcut>)> {
        let mut ids: Vec<&str> = self.keymap.action_ids().filter(|id| self.is_conflict_action(action_id, id)).collect();
        ids.sort_unstable();
        let mut conflicts: Vec<(String, Vec<Shortcut>)> = ids
            .into_iter()
            .filter_map(|id| {
                let clashing = |other: &&Shortcut| {
                    other.first == shortcut.first
                        && (shortcut.second.is_none() || other.second.is_none() || other.second == shortcut.second)
                };
                let own: Vec<_> = self.keymap.shortcuts(id).iter().filter(clashing).cloned().collect();
                (!own.is_empty()).then(|| (id.to_owned(), own))
            })
            .collect();
        keymap::sort_as_hash_map(&mut conflicts, |(id, _)| id);
        conflicts
    }

    /// `KeymapPanel.isShortcutConflictAction`: not the action itself, the action an editor action
    /// stands for, or one that uses its shortcuts.
    fn is_conflict_action(&self, action_id: &str, other: &str) -> bool {
        other != action_id
            && !action_id.strip_prefix("Editor").is_some_and(|name| other.strip_prefix('$') == Some(name))
            && !self.registry.shortcut_bindings.iter().any(|(id, source)| id == other && source == action_id)
    }
}

/// Applies the shortcuts action descriptors add to keymaps. When a keymap does not list the
/// action yet, it starts from those the keymap itself has for the action whose shortcuts it takes (`bindings`), else from
/// what it inherits, as `KeymapImpl.addShortcut` does: its parent's
/// shortcuts as the keymap sees them (`getParentShortcuts`), Control and Command swapped for a
/// macOS keymap (`MacOSDefaultKeymap.convertShortcutFromParent`), so that a removal there matches.
fn apply_keymap_operations(keymaps: &mut [Keymap], operations: &[KeymapOperation], bindings: &[(String, String)]) {
    for operation in operations {
        let Some(index) = keymaps.iter().position(|keymap| keymap.name == operation.keymap) else { continue };
        if !keymaps[index].shortcuts.contains_key(&operation.action_id) {
            let bound = bindings.iter().find(|(id, _)| *id == operation.action_id);
            let shortcuts = bound.and_then(|(_, source)| keymaps[index].shortcuts.get(source).cloned()).or_else(|| {
                // The keymap doesn't list the action, so what it resolves to is what it inherits.
                Some(ResolvedKeymap::resolve(&operation.keymap, keymaps)?.shortcuts(&operation.action_id).to_vec())
            });
            keymaps[index].shortcuts.insert(operation.action_id.clone(), shortcuts.unwrap_or_default());
        }
        let shortcuts = keymaps[index].shortcuts.get_mut(&operation.action_id).expect("inserted above");
        match (&operation.shortcut, operation.remove, operation.replace_all) {
            (Some(shortcut), true, _) => shortcuts.retain(|s| s != shortcut),
            (Some(shortcut), false, true) => *shortcuts = vec![shortcut.clone()],
            (Some(shortcut), false, false) => {
                if !shortcuts.contains(shortcut) {
                    shortcuts.push(shortcut.clone());
                }
            }
            (None, _, _) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(entries: &[MenuEntry]) -> Vec<&str> {
        entries
            .iter()
            .filter_map(|entry| match entry {
                MenuEntry::Submenu { text, .. } | MenuEntry::Action { text, .. } => Some(text.as_str()),
                MenuEntry::Separator(_) => None,
            })
            .collect()
    }

    /// As the reference's keymap for macOS has them.
    #[test]
    fn own_shortcuts_join_the_borrowed_ones() {
        let system = ActionSystem::load_bundled(MAC_KEYMAP);
        for (id, expected) in [
            ("Table-selectFirstRow", "cmd-home cmd-up"),
            ("Table-selectLastRowExtendSelection", "shift-cmd-end shift-cmd-down"),
            ("Table-selectNextRow", "down ctrl-n"),
            ("Table-selectLastColumn", "alt-right ctrl-alt-f"),
            ("List-selectLastRow", "alt-down"),
            ("List-scrollDown", "pagedown"),
            ("Tree-selectLast", "cmd-end"),
            ("Tree-selectNextSibling", ""),
        ] {
            let shortcuts = system.keymap.shortcuts(id).iter().map(|shortcut| shortcut.first.to_string()).collect::<Vec<_>>();
            assert_eq!(shortcuts.join(" "), expected, "{id}");
        }
    }

    #[test]
    fn markdown_contributes_its_toolbar_in_order() {
        let system = ActionSystem::load_bundled(MAC_KEYMAP);
        let menu = system.registry.menu("Markdown.Toolbar.Floating");
        let ids: Vec<_> = menu
            .iter()
            .map(|entry| match entry {
                MenuEntry::Action { id, .. } => id.rsplit('.').next().unwrap(),
                MenuEntry::Separator(_) => "-",
                MenuEntry::Submenu { .. } => panic!("unexpected submenu"),
            })
            .collect();
        assert_eq!(
            ids,
            [
                "SetHeaderLevel",
                "-",
                "ToggleBoldAction",
                "ToggleItalicAction",
                "ToggleStrikethroughAction",
                "ToggleCodeSpanAction",
                "CreateLink",
                "-",
                "CreateOrChangeList"
            ]
        );
        for entry in &menu[2..6] {
            let MenuEntry::Action { id, .. } = entry else { unreachable!() };
            assert!(!system.keymap.shortcuts(id).is_empty(), "{id}");
        }
    }

    #[test]
    fn main_menu_has_intellij_top_level_menus() {
        let system = ActionSystem::load_bundled(MAC_KEYMAP);
        let menu = system.registry.menu(MAIN_MENU);
        let top = titles(&menu);
        for expected in ["File", "Edit", "View", "Navigate", "Code", "Refactor", "Run", "Tools", "Window", "Help"] {
            assert!(top.contains(&expected), "{expected} missing from {top:?}");
        }
        assert!(top.iter().position(|t| *t == "File") < top.iter().position(|t| *t == "Edit"));
    }

    #[test]
    fn actions_that_name_themselves_have_their_texts() {
        let system = ActionSystem::load_bundled(MAC_KEYMAP);
        let text = |id: &str| system.registry.get(id).and_then(|action| action.text.as_deref());
        assert_eq!(text("GotoBookmark3"), Some("Go to Bookmark 3"));
        assert_eq!(text("ToggleBookmarkQ"), Some("Toggle Bookmark Q"));
        assert_eq!(text("ConvertToUnixLineSeparators"), Some("LF - Unix and macOS (\\n)"));
        assert_eq!(text("GoToTab2"), Some("Select Tab #2"));
        assert_eq!(text("EditorSearchSession.ToggleRegex"), Some("Rege&x"));
    }

    #[test]
    fn file_menu_has_save_all_with_its_mac_shortcut() {
        let system = ActionSystem::load_bundled(MAC_KEYMAP);
        let menu = system.registry.menu("FileMenu");
        assert!(menu.iter().any(|entry| matches!(entry, MenuEntry::Action { id, text } if id == "SaveAll" && text == "Save All")));
        let shortcuts: Vec<String> = system.keymap.shortcuts("SaveAll").iter().map(ToString::to_string).collect();
        assert!(shortcuts.contains(&"cmd-s".to_owned()), "{shortcuts:?}");
    }

    #[test]
    fn mac_keymaps_remove_the_shortcuts_they_inherit() {
        // `intellij.vcs.git.backend.xml` gives Git.Branches `control shift BACK_QUOTE` and removes
        // `meta shift BACK_QUOTE`, the macOS keymaps' conversion of it, from them.
        assert!(ActionSystem::load_bundled(MAC_KEYMAP).keymap.shortcuts("Git.Branches").is_empty());
        assert!(!ActionSystem::load_bundled(DEFAULT_KEYMAP).keymap.shortcuts("Git.Branches").is_empty());
    }
}
