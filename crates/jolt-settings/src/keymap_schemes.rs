// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/KeymapManagerImpl.kt
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeymapScheme.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeymapSchemeManager.java

//! The keymaps to choose from: the bundled ones, which can't be changed, and the user's, each the
//! changes made to a bundled one.

use std::cmp::Ordering;

use gpui::{App, Global, SharedString};
use jolt_actions::{ActionSystem, default_keymap_name, keymap_description_key, keymap_presentable_name};
use jolt_ui::strings::natural_compare;
use serde_json::{Value, json};

use crate::Overrides;
use crate::keyboard_shortcut_dialog::message;

/// A keymap of the user's: a bundled keymap's shortcuts with changes.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomKeymap {
    pub name: String,
    pub parent: String,
    pub edits: Overrides,
}

/// The user's keymaps, and the name of the active one, which may be a bundled one.
#[derive(Clone, Debug, PartialEq)]
pub struct KeymapSchemes {
    pub custom: Vec<CustomKeymap>,
    pub active: String,
}

impl Global for KeymapSchemes {}

impl Default for KeymapSchemes {
    fn default() -> Self {
        Self { custom: Vec::new(), active: default_keymap_name().to_owned() }
    }
}

impl KeymapSchemes {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    pub fn custom(&self, name: &str) -> Option<&CustomKeymap> {
        self.custom.iter().find(|keymap| keymap.name == name)
    }

    /// The active keymap if it is the user's.
    pub fn active_custom(&self) -> Option<&CustomKeymap> {
        self.custom(&self.active)
    }

    /// The bundled keymap the active one is or is based on.
    pub fn active_parent(&self) -> &str {
        self.active_custom().map_or(&self.active, |keymap| &keymap.parent)
    }

    /// The active keymap's changes to its parent.
    pub fn edits(&self) -> Overrides {
        self.active_custom().map(|keymap| keymap.edits.clone()).unwrap_or_default()
    }

    /// A keymap's name as shown (`getPresentableName`).
    pub fn presentable_name(&self, name: &str) -> String {
        if self.custom(name).is_some() { name.to_owned() } else { keymap_presentable_name(name) }
    }

    /// The keymaps' names in the order they are listed (`keymapComparator`): the system's default
    /// first, the others by name, and the user's after those they are based on.
    pub fn names(&self, system: &ActionSystem) -> Vec<String> {
        let mut names: Vec<String> =
            system.keymap_names().map(str::to_owned).chain(self.custom.iter().map(|keymap| keymap.name.clone())).collect();
        let by_name = |a: &str, b: &str| {
            let default = default_keymap_name();
            if a == b {
                Ordering::Equal
            } else if a == default {
                Ordering::Less
            } else if b == default {
                Ordering::Greater
            } else {
                natural_compare(&self.presentable_name(a), &self.presentable_name(b))
            }
        };
        names.sort_by(|a, b| {
            let (custom_a, custom_b) = (self.custom(a), self.custom(b));
            let parent = |name: &'_ String, custom: Option<&CustomKeymap>| custom.map_or(name.clone(), |keymap| keymap.parent.clone());
            by_name(&parent(a, custom_a), &parent(b, custom_b))
                .then_with(|| custom_a.is_some().cmp(&custom_b.is_some()))
                .then_with(|| by_name(a, b))
        });
        names
    }

    /// `containsScheme`: whether a keymap has the name, or shows it.
    fn contains(&self, name: &str, system: &ActionSystem) -> bool {
        self.names(system).iter().any(|other| other == name || self.presentable_name(other) == name)
    }

    /// `getMutableKeymap`: the active keymap to change; a bundled one is copied first, and the copy
    /// becomes the active one.
    pub fn mutable(&mut self, system: &ActionSystem) -> &mut CustomKeymap {
        if self.active_custom().is_none() {
            // `new.keymap.name`, `new.indexed.keymap.name`.
            let copy = format!("{} copy", self.presentable_name(&self.active));
            let mut name = copy.clone();
            for index in 1.. {
                if !self.contains(&name, system) {
                    break;
                }
                name = format!("{copy} {index}");
            }
            self.duplicate(&name);
        }
        let active = &self.active;
        self.custom.iter_mut().find(|keymap| keymap.name == *active).expect("the active keymap is the user's")
    }

    /// `copyScheme`: a copy of the active keymap under another name, which becomes the active one.
    pub fn duplicate(&mut self, name: &str) {
        let copy = CustomKeymap { name: name.to_owned(), parent: self.active_parent().to_owned(), edits: self.edits() };
        self.custom.push(copy);
        self.active = name.to_owned();
    }

    /// `renameScheme`.
    pub fn rename(&mut self, name: &str) {
        let active = &self.active;
        if let Some(keymap) = self.custom.iter_mut().find(|keymap| keymap.name == *active) {
            keymap.name = name.to_owned();
            self.active = name.to_owned();
        }
    }

    /// `removeScheme`: the one it is based on becomes the active one, or the default one where
    /// that isn't offered (`getSchemeToSelect`).
    pub fn remove(&mut self, system: &ActionSystem) {
        let Some(removed) = self.active_custom() else { return };
        let (name, parent) = (removed.name.clone(), removed.parent.clone());
        self.custom.retain(|keymap| keymap.name != name);
        self.active = if system.keymap_names().any(|name| name == parent) { parent } else { default_keymap_name().to_owned() };
    }

    pub(crate) fn to_json(&self) -> Value {
        let custom: Vec<Value> = self
            .custom
            .iter()
            .map(|keymap| json!({ "name": keymap.name, "parent": keymap.parent, "actions": keymap.edits.to_json() }))
            .collect();
        json!({ "active_keymap": self.active, "keymaps": custom })
    }

    /// Reads [`Self::to_json`]'s form, and the older one that held changes to the macOS keymap alone,
    /// which become a copy of it.
    pub(crate) fn from_json(value: &Value) -> Self {
        let Some(keymaps) = value.get("keymaps").and_then(Value::as_array) else {
            let edits = Overrides::from_json(value);
            let mut schemes = Self::default();
            if !edits.0.is_empty() {
                let name = format!("{} copy", keymap_presentable_name(&schemes.active));
                schemes.duplicate(&name);
                schemes.custom[0].edits = edits;
            }
            return schemes;
        };
        let custom = keymaps
            .iter()
            .filter_map(|keymap| {
                Some(CustomKeymap {
                    name: keymap.get("name")?.as_str()?.to_owned(),
                    parent: keymap.get("parent")?.as_str()?.to_owned(),
                    edits: Overrides::from_json(keymap.get("actions")?),
                })
            })
            .collect();
        let active = value.get("active_keymap").and_then(Value::as_str).unwrap_or(default_keymap_name()).to_owned();
        Self { custom, active }
    }

    /// The default keymap in place of an active one, or one it is based on, that isn't there
    /// (`getActiveKeymap`).
    pub fn checked(mut self, system: &ActionSystem) -> Self {
        if !system.has_keymap(self.active_parent()) {
            log::warn!("cannot find keymap {}", self.active);
            self.active = default_keymap_name().to_owned();
        }
        self
    }
}

/// `DefaultKeymap.getKeymapDescription`, without the name of the IDE the keymaps come from.
pub(crate) fn description(name: &str, cx: &App) -> SharedString {
    let text = message(&keymap_description_key(name), cx);
    text.replace("IntelliJ-style ", "").replace("IntelliJ IDEA ", "").replace("IntelliJ ", "").into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolt_actions::{MAC_KEYMAP, Shortcut};

    fn schemes() -> (KeymapSchemes, ActionSystem) {
        (KeymapSchemes { custom: Vec::new(), active: MAC_KEYMAP.into() }, ActionSystem::load_bundled(MAC_KEYMAP))
    }

    #[test]
    fn a_bundled_keymap_is_copied_before_a_change() {
        let (mut schemes, system) = schemes();
        assert_eq!(schemes.mutable(&system).name, "macOS copy");
        // The copy itself needs no other.
        assert_eq!(schemes.mutable(&system).name, "macOS copy");
        schemes.active = MAC_KEYMAP.into();
        assert_eq!(schemes.mutable(&system).name, "macOS copy 1");
        assert_eq!(schemes.custom.len(), 2);
        schemes.remove(&system);
        // The macOS keymap is only listed on macOS, so the system's own takes over elsewhere.
        assert_eq!((schemes.active.as_str(), schemes.custom.len()), (default_keymap_name(), 1));
    }

    #[test]
    fn a_copy_of_a_copy_has_the_same_parent_and_changes() {
        let (mut schemes, system) = schemes();
        schemes.mutable(&system).edits.0.insert("Find".into(), Vec::new());
        schemes.duplicate("Mine");
        assert_eq!(schemes.active_custom().unwrap().parent, MAC_KEYMAP);
        assert!(schemes.edits().0.contains_key("Find"));
        schemes.rename("Ours");
        assert_eq!(schemes.active, "Ours");
        assert!(schemes.custom("Mine").is_none());
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn lists_the_default_first_and_copies_after_their_parents() {
        let (mut schemes, system) = schemes();
        schemes.duplicate("b10");
        schemes.duplicate("b9");
        schemes.active = "Emacs".into();
        schemes.duplicate("A");
        let names = schemes.names(&system);
        assert_eq!(names[..4], [MAC_KEYMAP, "b9", "b10", "Mac OS X"]);
        assert_eq!(names.iter().position(|name| name == "A"), names.iter().position(|name| name == "Emacs").map(|index| index + 1));
        assert!(!names.iter().any(|name| name == "$default" || name == "Default for KDE"));
    }

    #[test]
    fn saves_keymaps_and_reads_the_older_form() {
        let (mut schemes, system) = schemes();
        schemes.mutable(&system).edits.0.insert("SaveAll".into(), vec![Shortcut::parse("meta K", Some("meta S")).unwrap()]);
        assert_eq!(KeymapSchemes::from_json(&schemes.to_json()), schemes);
        assert_eq!(KeymapSchemes::from_json(&Value::Null), KeymapSchemes::default());
        let old = KeymapSchemes::from_json(&schemes.edits().to_json());
        assert_eq!(old.custom.len(), 1);
        assert_eq!(old.edits(), schemes.edits());
        let missing = KeymapSchemes { custom: Vec::new(), active: "Gone".into() };
        assert_eq!(missing.checked(&system), KeymapSchemes::default());
    }
}
