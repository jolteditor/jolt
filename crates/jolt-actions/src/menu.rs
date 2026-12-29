//! Menus built from action groups, the way IntelliJ expands a group into a menu: popup groups
//! become submenus, other groups are inlined, and separators are tidied.

use crate::customization::{Component, Item};
use crate::group::Child;
use crate::registry::{ActionKind, ActionRegistry};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    Action {
        id: String,
        text: String,
    },
    Submenu {
        id: String,
        text: String,
        children: Vec<MenuEntry>,
    },
    /// With a caption if it has a text.
    Separator(Option<String>),
}

impl ActionRegistry {
    /// The entries of the group `group_id`. Actions and groups with no text, unknown ids, and
    /// groups that only compute their children at runtime are left out, as are empty submenus.
    pub fn menu(&self, group_id: &str) -> Vec<MenuEntry> {
        self.menu_at(group_id, None)
    }

    /// The entries of the group `group_id` shown at `place` (an `ActionPlaces` value), with the
    /// texts the actions override there.
    pub fn menu_at(&self, group_id: &str, place: Option<&str>) -> Vec<MenuEntry> {
        let mut entries = Vec::new();
        self.expand(group_id, None, place, None, &mut entries, 0);
        tidy_separators(entries)
    }

    /// The entries of a group that the user has changed, with those in it (`CustomisedActionGroup.getChildren`).
    pub fn menu_of(&self, group: &Item, place: Option<&str>) -> Vec<MenuEntry> {
        let mut entries = Vec::new();
        self.expand(group.component.action_id().unwrap_or_default(), Some(group), place, None, &mut entries, 0);
        tidy_separators(entries)
    }

    /// The same without the groups that hide (`ActionGroup.update`), and with those that name themselves when they show, their
    /// text empty.
    pub fn menu_showing(&self, group_id: &str, place: Option<&str>, shows: &dyn Fn(&str) -> bool) -> Vec<MenuEntry> {
        let mut entries = Vec::new();
        self.expand(group_id, None, place, Some(shows), &mut entries, 0);
        tidy_separators(entries)
    }

    /// Adds a group's entries, as they are in `changed` if the user has changed it.
    fn expand(
        &self,
        group_id: &str,
        changed: Option<&Item>,
        place: Option<&str>,
        shows: Option<&dyn Fn(&str) -> bool>,
        out: &mut Vec<MenuEntry>,
        depth: usize,
    ) {
        let Some(ActionKind::Group { children, .. }) = self.get(group_id).map(|def| &def.kind) else { return };
        if depth > 16 {
            return;
        }
        let children: Vec<(Child, Option<&Item>)> = match changed {
            Some(changed) => changed.children.iter().map(|item| (item.child(), Some(item))).collect(),
            None => children.iter().map(|child| (child.clone(), None)).collect(),
        };
        for (child, changed) in &children {
            let id = match child {
                Child::Separator(text) => {
                    out.push(MenuEntry::Separator(text.clone()));
                    continue;
                }
                Child::Action(id) => id,
            };
            let Some(def) = self.get(id) else { continue };
            // An action registered with the `Separator` class (as Backup and Sync's separator in
            // the settings entry point is) is a separator where it is added.
            if def.class.as_deref() == Some("com.intellij.openapi.actionSystem.Separator") {
                out.push(MenuEntry::Separator(None));
                continue;
            }
            match &def.kind {
                // An action without a text gets one when it shows (`copyFrom`, `update`): it
                // stays, with an empty text, for whoever presents the menu.
                ActionKind::Action => {
                    out.push(MenuEntry::Action { id: id.clone(), text: def.text_at(place).map(strip_mnemonic).unwrap_or_default() });
                }
                ActionKind::Group { .. } if shows.is_some_and(|shows| !shows(id)) => {}
                ActionKind::Group { popup, children, .. } => {
                    let popup = *popup || changed.is_some_and(|item| matches!(item.component, Component::Group { popup: true, .. }));
                    if popup {
                        let mut children = Vec::new();
                        self.expand(id, *changed, place, shows, &mut children, depth + 1);
                        let children = tidy_separators(children);
                        match (def.text_at(place), children.is_empty()) {
                            (Some(text), false) => {
                                out.push(MenuEntry::Submenu { id: id.clone(), text: strip_mnemonic(text), children });
                            }
                            // A group with its own class computes its children (and maybe its text)
                            // when it shows (`ActionGroup.getChildren`): it stays for whoever
                            // presents the menu to fill.
                            (text, empty) if def.class.is_some() && (empty || shows.is_some()) => out.push(MenuEntry::Submenu {
                                id: id.clone(),
                                text: text.map(strip_mnemonic).unwrap_or_default(),
                                children,
                            }),
                            _ => {}
                        }
                    } else if def.class.is_some() && children.is_empty() {
                        // A group that computes its children, and whether it is a popup, when it
                        // shows (`GitIgnoreFileActionGroup`): it stays for whoever presents the
                        // menu to fill.
                        out.push(MenuEntry::Submenu {
                            id: id.clone(),
                            text: def.text_at(place).map(strip_mnemonic).unwrap_or_default(),
                            children: Vec::new(),
                        });
                    } else {
                        self.expand(id, *changed, place, shows, out, depth + 1);
                    }
                }
            }
        }
    }
}

/// Separators only between items: of several the last stays, and at the start one with a caption (`Utils.filterInvisible`).
fn tidy_separators(entries: Vec<MenuEntry>) -> Vec<MenuEntry> {
    let mut result: Vec<MenuEntry> = Vec::with_capacity(entries.len());
    for entry in entries {
        if matches!(entry, MenuEntry::Separator(_)) {
            result.pop_if(|last| matches!(last, MenuEntry::Separator(_)));
            if result.is_empty() && entry == MenuEntry::Separator(None) {
                continue;
            }
        }
        result.push(entry);
    }
    result.pop_if(|last| matches!(last, MenuEntry::Separator(_)));
    result
}

/// Removes the mnemonic marker from a text (`BundleBase.replaceMnemonicAmpersand`, then
/// `TextWithMnemonic.parse`): `_` or `&` before the mnemonic letter; `__`, `&&` or, in a message,
/// `\&` for the sign itself.
pub fn strip_mnemonic(text: &str) -> String {
    split_mnemonic(text).0
}

/// The text without its marker, and which of its characters is the mnemonic (`TextWithMnemonic.getMnemonicIndex`).
pub fn split_mnemonic(text: &str) -> (String, Option<usize>) {
    let text = text.replace("\\&", "&");
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    let mut mnemonic = None;
    while let Some(c) = chars.next() {
        if mnemonic.is_some() || !matches!(c, '_' | '&') {
            out.push(c);
            continue;
        }
        // The sign after a marker is the text's own; any other character is the mnemonic.
        let Some(next) = chars.next() else { break };
        if !matches!(next, '_' | '&') {
            mnemonic = Some(out.chars().count());
        }
        out.push(next);
    }
    (out, mnemonic)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_mnemonics() {
        assert_eq!(strip_mnemonic("_File"), "File");
        assert_eq!(strip_mnemonic("Save _All"), "Save All");
        assert_eq!(strip_mnemonic("snake__case"), "snake_case");
        assert_eq!(strip_mnemonic("Commit and &Push"), "Commit and Push");
        assert_eq!(strip_mnemonic(r"Diff \&\& Merge"), "Diff & Merge");
    }

    #[test]
    fn finds_the_mnemonic() {
        assert_eq!(split_mnemonic("_File"), ("File".into(), Some(0)));
        assert_eq!(split_mnemonic("Save _All"), ("Save All".into(), Some(5)));
        assert_eq!(split_mnemonic("R_un"), ("Run".into(), Some(1)));
        assert_eq!(split_mnemonic("snake__case _x"), ("snake_case x".into(), Some(11)));
        assert_eq!(split_mnemonic("Window"), ("Window".into(), None));
    }
}
