//! The action system: IntelliJ's actions and groups, read from its action descriptors, with the
//! texts from its message bundles and the shortcuts from its keymaps.
//!
//! Actions are registered as data. Running them, and groups that compute their children at
//! runtime, come later.

mod bundle;
mod group;
mod keymap;
mod menu;
mod properties;
mod registry;

use rust_embed::RustEmbed;

pub use bundle::Bundles;
pub use group::{Anchor, Child, GroupChildren};
pub use keymap::{KeyStroke, Keymap, ResolvedKeymap, Shortcut};
pub use menu::{MenuEntry, strip_mnemonic};
pub use registry::{ActionDef, ActionKind, ActionRegistry, KeymapOperation};

pub const DEFAULT_KEYMAP: &str = "$default";
/// The keymap IntelliJ uses by default on macOS.
pub const MAC_KEYMAP: &str = "Mac OS X 10.5+";

/// The root group of the main menu.
pub const MAIN_MENU: &str = "MainMenu";

#[derive(RustEmbed)]
#[folder = "upstream/"]
struct Upstream;

/// Descriptors read first, so their groups take the first places, as the core plugin's do.
const CORE_DESCRIPTORS: &[&str] =
    &["platform/platform-impl/resources/idea/PlatformActions.xml", "platform/platform-impl/resources/idea/LangActions.xml"];

pub struct ActionSystem {
    pub registry: ActionRegistry,
    pub keymap: ResolvedKeymap,
    /// The message bundles the descriptors' texts came from, for texts actions set in code.
    pub bundles: Bundles,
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

        let mut registry = ActionRegistry::default();
        for (path, xml) in &descriptors {
            if let Err(error) = registry.load_descriptor(xml, &bundles) {
                log::warn!("cannot read action descriptor {path}: {error}");
            }
        }
        registry.apply_placements();

        apply_keymap_operations(&mut keymaps, &registry.keymap_operations);
        let mut keymap = ResolvedKeymap::resolve(keymap_name, &keymaps).unwrap_or_else(|| {
            log::warn!("no keymap {keymap_name}");
            ResolvedKeymap::default()
        });
        keymap.bind(&registry.shortcut_bindings);
        Self { registry, keymap, bundles }
    }
}

/// Applies the shortcuts action descriptors add to keymaps. When a keymap does not list the
/// action yet, it starts from what it inherits, as `KeymapImpl.addShortcut` does: its parent's
/// shortcuts as the keymap sees them (`getParentShortcuts`), Control and Command swapped for a
/// macOS keymap (`MacOSDefaultKeymap.convertShortcutFromParent`), so that a removal there matches.
fn apply_keymap_operations(keymaps: &mut [Keymap], operations: &[KeymapOperation]) {
    for operation in operations {
        let Some(index) = keymaps.iter().position(|keymap| keymap.name == operation.keymap) else { continue };
        if !keymaps[index].shortcuts.contains_key(&operation.action_id) {
            // The keymap doesn't list the action, so what it resolves to is what it inherits.
            let inherited = ResolvedKeymap::resolve(&operation.keymap, keymaps)
                .map(|keymap| keymap.shortcuts(&operation.action_id).to_vec())
                .unwrap_or_default();
            keymaps[index].shortcuts.insert(operation.action_id.clone(), inherited);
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
                MenuEntry::Separator => None,
            })
            .collect()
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
