// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/KeymapImpl.kt (addShortcut, removeShortcut)
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeymapPanel.java (addKeyboardShortcut, SafeKeymapAccessor)

//! The user's changes to the keymap, and giving an action a shortcut.

use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use gpui::{AnyWindowHandle, App, Global, SharedString, Window};
use jolt_actions::{ActionSystem, KeyStroke, Shortcut, ShortcutRestrictions};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::popup_menu::ActionTexts;
use serde_json::{Value, json};

use crate::system_shortcuts::SystemShortcuts;
use crate::{KeymapSchemes, keyboard_shortcut_dialog};

/// The shortcuts of the actions whose shortcuts a keymap of the user's changes, in place of those of
/// the bundled keymap it is based on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overrides(pub BTreeMap<String, Vec<Shortcut>>);

/// The active keymap, and the bundled one it is or is based on.
#[derive(Clone)]
pub struct Keymaps {
    pub bundled: Rc<ActionSystem>,
    pub active: Rc<ActionSystem>,
}

impl Global for Keymaps {}

impl Overrides {
    /// `bundled` with these changes.
    pub fn applied_to(&self, bundled: &ActionSystem) -> ActionSystem {
        let mut system = bundled.clone();
        system.set_shortcuts(&self.0);
        system
    }

    /// `addShortcut`: after those the action has, unless it is one of them.
    pub fn add(&mut self, id: &str, shortcut: Shortcut, bundled: &ActionSystem) {
        let mut shortcuts = self.applied_to(bundled).keymap.shortcuts(id).to_vec();
        if !shortcuts.contains(&shortcut) {
            shortcuts.push(shortcut);
            self.set(id, shortcuts, bundled);
        }
    }

    /// `removeShortcut`.
    pub fn remove(&mut self, id: &str, shortcut: &Shortcut, bundled: &ActionSystem) {
        let mut shortcuts = self.applied_to(bundled).keymap.shortcuts(id).to_vec();
        if shortcuts.contains(shortcut) {
            shortcuts.retain(|other| other != shortcut);
            self.set(id, shortcuts, bundled);
        }
    }

    /// Sets the action's shortcuts; no change when they are the bundled keymap's
    /// (`areShortcutsEqualToParent`).
    pub fn set(&mut self, id: &str, shortcuts: Vec<Shortcut>, bundled: &ActionSystem) {
        let own = bundled.keymap.shortcuts(id);
        if own.len() == shortcuts.len() && own.iter().all(|shortcut| shortcuts.contains(shortcut)) {
            self.0.remove(id);
        } else {
            self.0.insert(id.to_owned(), shortcuts);
        }
    }

    /// `SafeKeymapAccessor.add`: an editor action's shortcut goes to its twin too (`$Copy` and
    /// `EditorCopy`).
    pub fn add_to_action(&mut self, id: &str, shortcut: Shortcut, bundled: &ActionSystem) {
        if !self.applied_to(bundled).keymap.shortcuts(id).contains(&shortcut) {
            if let Some(twin) = editor_twin(id) {
                self.add(&twin, shortcut.clone(), bundled);
            }
            self.add(id, shortcut, bundled);
        }
    }

    /// `RemoveShortcutAction`: from the action and its twin.
    pub fn remove_from_action(&mut self, id: &str, shortcut: &Shortcut, bundled: &ActionSystem) {
        self.remove(id, shortcut, bundled);
        if let Some(twin) = editor_twin(id) {
            self.remove(&twin, shortcut, bundled);
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        let stroke = |stroke: &KeyStroke| json!([stroke.ctrl, stroke.alt, stroke.shift, stroke.meta, stroke.key]);
        let shortcut = |shortcut: &Shortcut| Value::Array(std::iter::once(&shortcut.first).chain(&shortcut.second).map(stroke).collect());
        Value::Object(self.0.iter().map(|(id, list)| (id.clone(), Value::Array(list.iter().map(shortcut).collect()))).collect())
    }

    /// Reads [`Self::to_json`]'s form, and the older one that held one stroke or null for an action.
    pub(crate) fn from_json(value: &Value) -> Self {
        fn stroke(value: &Value) -> Option<KeyStroke> {
            let [ctrl, alt, shift, meta, key] = value.as_array()?.as_slice() else { return None };
            Some(KeyStroke {
                ctrl: ctrl.as_bool()?,
                alt: alt.as_bool()?,
                shift: shift.as_bool()?,
                meta: meta.as_bool()?,
                key: key.as_str()?.to_owned(),
            })
        }
        fn shortcut(value: &Value) -> Option<Shortcut> {
            let strokes = value.as_array()?;
            Some(Shortcut {
                first: stroke(strokes.first()?)?,
                second: match strokes.get(1) {
                    Some(second) => Some(stroke(second)?),
                    None => None,
                },
            })
        }
        let shortcuts = |value: &Value| match stroke(value) {
            Some(first) => vec![Shortcut { first, second: None }],
            None => value.as_array().into_iter().flatten().filter_map(shortcut).collect(),
        };
        Self(value.as_object().into_iter().flatten().map(|(id, value)| (id.clone(), shortcuts(value))).collect())
    }
}

/// The `EditorX` that an action `$X` shares its shortcuts with (`editor.shortcut`).
fn editor_twin(id: &str) -> Option<String> {
    id.strip_prefix('$').map(|name| format!("Editor{name}"))
}

/// `KeymapUtil.getShortcutText`.
pub fn shortcut_text(shortcut: &Shortcut) -> String {
    jolt_ui::popup_menu::mac_shortcut_text(&strokes(shortcut))
}

/// A shortcut's strokes, as jolt-ui takes them.
pub(crate) fn strokes(shortcut: &Shortcut) -> Vec<(bool, bool, bool, bool, &str)> {
    let stroke = |stroke| {
        let KeyStroke { ctrl, alt, shift, meta, key }: &KeyStroke = stroke;
        (*ctrl, *alt, *shift, *meta, key.as_str())
    };
    std::iter::once(&shortcut.first).chain(&shortcut.second).map(stroke).collect()
}

/// `KeymapPanel.addKeyboardShortcut`: asks for a shortcut for the action `id` over `parent`, and
/// what to do with the other actions that have it; `apply` gets `overrides` with the change.
/// `selected` is the shortcut to start with; `system_shortcuts` those to warn of.
pub fn add_keyboard_shortcut(
    id: &str,
    overrides: Overrides,
    bundled: Rc<ActionSystem>,
    selected: Option<Shortcut>,
    system_shortcuts: Option<Rc<SystemShortcuts>>,
    parent: &Window,
    apply: impl FnOnce(Overrides, &mut App) + 'static,
    cx: &mut App,
) {
    let restrictions = ShortcutRestrictions::for_action(id);
    if !restrictions.allow_keyboard_shortcut {
        return;
    }
    let system = Rc::new(overrides.applied_to(&bundled));
    let window = parent.window_handle();
    let action = id.to_owned();
    let system_conflicts = system_shortcuts.clone();
    let chosen = move |chosen: keyboard_shortcut_dialog::Chosen, cx: &mut App| {
        let keyboard_shortcut_dialog::Chosen { shortcut, conflicts, system } = chosen;
        let assign = move |remove: bool, cx: &mut App| {
            let mut overrides = overrides;
            if remove {
                // `removeConflictingShortcuts`.
                for (id, shortcuts) in system.conflicts(&action, &shortcut) {
                    for shortcut in shortcuts {
                        overrides.remove(&id, &shortcut, &bundled);
                    }
                }
            }
            // `calculateConflicts`: before the action gets the new shortcut.
            let of_system = system_conflicts.map(|shortcuts| shortcuts.conflicts_of(&action, &overrides.applied_to(&bundled)));
            let add = move |remove: Vec<Shortcut>, cx: &mut App| {
                for shortcut in remove {
                    overrides.remove(&action, &shortcut, &bundled);
                }
                overrides.add_to_action(&action, shortcut, &bundled);
                apply(overrides, cx);
            };
            ask_to_remove(of_system.unwrap_or_default().into(), Vec::new(), window, Box::new(add), cx);
        };
        if !conflicts {
            assign(false, cx);
            return;
        }
        // `showConfirmationDialog`: Yes, No and Cancel.
        let options = conflict_alert(keyboard_shortcut_dialog::message("conflict.shortcut.dialog.message", cx), cx);
        let answered = move |choice: Option<usize>, cx: &mut App| match choice {
            Some(0) => assign(true, cx),
            Some(1) => assign(false, cx),
            _ => {}
        };
        window.update(cx, |_, window, cx| AlertDialog::show(options, window, answered, cx)).ok();
    };
    keyboard_shortcut_dialog::show(id, selected, restrictions, system, system_shortcuts, parent, chosen, cx);
}

/// The question about a shortcut that is taken: whether to remove it, keep it or cancel.
fn conflict_alert(message: SharedString, cx: &App) -> AlertOptions {
    let text = |key: &str| keyboard_shortcut_dialog::message(&format!("conflict.shortcut.dialog.{key}"), cx);
    AlertOptions {
        title: text("title"),
        message,
        options: ["remove.button", "keep.button", "cancel.button"].map(text).into(),
        default: 0,
        icon: AlertIcon::Warning,
        do_not_ask: None,
        help: false,
    }
}

/// Asks for each of an action's shortcuts that the system has too whether to remove it, then calls
/// `done` with those to remove. Cancel keeps the shortcut, as Keep does.
fn ask_to_remove(
    mut conflicts: VecDeque<(Shortcut, String)>,
    mut removed: Vec<Shortcut>,
    window: AnyWindowHandle,
    done: Box<dyn FnOnce(Vec<Shortcut>, &mut App)>,
    cx: &mut App,
) {
    let Some((shortcut, action)) = conflicts.pop_front() else {
        done(removed, cx);
        return;
    };
    let text = "message.action.remove.system.assigned.shortcut";
    let message = ActionTexts::message("messages.IdeBundle", text, &[&shortcut_text(&shortcut), &action], cx).unwrap_or_default();
    let options = conflict_alert(message, cx);
    let answered = move |choice: Option<usize>, cx: &mut App| {
        if choice == Some(0) {
            removed.push(shortcut);
        }
        ask_to_remove(conflicts, removed, window, done, cx);
    };
    window.update(cx, |_, window, cx| AlertDialog::show(options, window, answered, cx)).ok();
}

/// `SeAssignShortcutAction`: gives an action a shortcut in the active keymap, at once.
pub fn assign_shortcut(id: &str, parent: &Window, cx: &mut App) {
    let Some(keymaps) = cx.try_global::<Keymaps>().cloned() else { return };
    let system = keymaps.bundled.clone();
    let apply = move |overrides: Overrides, cx: &mut App| {
        // `SafeKeymapAccessor`: in a copy of the active keymap if it is a bundled one.
        let mut schemes = KeymapSchemes::get(cx);
        schemes.mutable(&system).edits = overrides;
        cx.set_global(schemes);
        crate::save(cx);
    };
    add_keyboard_shortcut(id, KeymapSchemes::get(cx).edits(), keymaps.bundled, None, None, parent, apply, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolt_actions::MAC_KEYMAP;

    fn shortcut(first: &str, second: Option<&str>) -> Shortcut {
        Shortcut::parse(first, second).unwrap()
    }

    #[test]
    fn adds_and_removes_shortcuts() {
        let bundled = ActionSystem::load_bundled(MAC_KEYMAP);
        let mut overrides = Overrides::default();
        let own = bundled.keymap.shortcuts("SaveAll").to_vec();
        let new = shortcut("meta K", Some("meta S"));
        overrides.add("SaveAll", new.clone(), &bundled);
        assert_eq!(overrides.0["SaveAll"], [own.clone(), vec![new.clone()]].concat());
        assert_eq!(overrides.applied_to(&bundled).keymap.shortcuts("SaveAll").last(), Some(&new));
        // Back to the keymap's own: no change is kept.
        overrides.remove("SaveAll", &new, &bundled);
        assert_eq!(overrides, Overrides::default());
        for shortcut in &own {
            overrides.remove("SaveAll", shortcut, &bundled);
        }
        assert!(overrides.applied_to(&bundled).keymap.shortcuts("SaveAll").is_empty());
    }

    #[test]
    fn an_editor_action_shares_its_shortcuts() {
        let bundled = ActionSystem::load_bundled(MAC_KEYMAP);
        let mut overrides = Overrides::default();
        let new = shortcut("meta K", Some("meta C"));
        overrides.add_to_action("$Copy", new.clone(), &bundled);
        for id in ["$Copy", "EditorCopy"] {
            assert!(overrides.applied_to(&bundled).keymap.shortcuts(id).contains(&new), "{id}");
        }
        overrides.remove_from_action("$Copy", &new, &bundled);
        for id in ["$Copy", "EditorCopy"] {
            assert!(!overrides.applied_to(&bundled).keymap.shortcuts(id).contains(&new), "{id}");
        }
    }

    #[test]
    fn finds_conflicts() {
        let bundled = ActionSystem::load_bundled(MAC_KEYMAP);
        let ids = |id: &str, shortcut: &Shortcut| bundled.conflicts(id, shortcut).into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        assert!(ids("Find", &shortcut("meta S", None)).contains(&"SaveAll".to_owned()));
        assert!(!ids("SaveAll", &shortcut("meta S", None)).contains(&"SaveAll".to_owned()));
        // A second stroke still clashes with an action that has the first alone.
        assert!(ids("Find", &shortcut("meta S", Some("meta K"))).contains(&"SaveAll".to_owned()));
    }

    #[test]
    fn reads_both_forms_of_the_saved_keymap() {
        let mut overrides = Overrides::default();
        overrides.0.insert("SaveAll".into(), vec![shortcut("meta S", None), shortcut("meta K", Some("shift F1"))]);
        overrides.0.insert("Find".into(), Vec::new());
        assert_eq!(Overrides::from_json(&overrides.to_json()), overrides);
        let old = json!({ "SaveAll": [false, false, true, true, "s"], "Find": null });
        let read = Overrides::from_json(&old);
        assert_eq!(read.0["SaveAll"], [shortcut("shift meta S", None)]);
        assert!(read.0["Find"].is_empty());
    }
}
