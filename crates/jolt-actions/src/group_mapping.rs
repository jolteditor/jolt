// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/GotoActionModel.java
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/GroupMapping.kt

//! The group each action is in, as Find Action names it ("View | Active Editor").

use std::collections::HashMap;

use crate::menu::strip_mnemonic;
use crate::registry::{ActionDef, ActionKind};
use crate::{ActionSystem, MAIN_MENU};

/// `getActionGroupName`: the group's text without the number of one of several (`INNER_GROUP_WITH_IDS`).
fn group_name(def: &ActionDef) -> Option<String> {
    let text = strip_mnemonic(def.text.as_deref()?);
    let number = text.strip_suffix(')').and_then(|text| text.rsplit_once(" ("));
    match number {
        Some((name, number)) if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) => Some(name.to_owned()),
        _ => Some(text),
    }
    .filter(|name| !name.trim().is_empty())
}

impl ActionSystem {
    /// `GotoActionModel.buildGroupMappings`: the groups around each action where it is first in the
    /// main menu, else in the keymap's Other groups. Which groups show now isn't looked at. Of the
    /// main menu's groups only the popups count.
    pub fn group_names(&self) -> HashMap<String, String> {
        let mut names = HashMap::new();
        self.collect_actions(MAIN_MENU, "", false, &mut names, 0);
        let mut others = HashMap::new();
        self.collect_actions("Other.KeymapGroup", "", true, &mut others, 0);
        for (id, name) in others {
            names.entry(id).or_insert(name);
        }
        names.retain(|_, name| !name.is_empty());
        names
    }

    /// `collectActions`.
    fn collect_actions(&self, group: &str, path: &str, non_popups: bool, names: &mut HashMap<String, String>, depth: usize) {
        let Some(def) = self.registry.get(group) else { return };
        let ActionKind::Group { children, popup, .. } = &def.kind else { return };
        if depth > 16 {
            return;
        }
        // `appendGroupName`.
        let path = match group_name(def).filter(|_| *popup || non_popups) {
            Some(name) if path.is_empty() => name,
            Some(name) => format!("{path} | {name}"),
            None => path.to_owned(),
        };
        for id in children.iter().filter_map(|child| child.id()) {
            match self.registry.get(id) {
                Some(child) if child.is_group() => self.collect_actions(id, &path, non_popups, names, depth + 1),
                Some(_) => _ = names.entry(id.to_owned()).or_insert_with(|| path.clone()),
                None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_groups_of_the_main_menu_and_the_others() {
        let system = ActionSystem::load_bundled(crate::MAC_KEYMAP);
        let names = system.group_names();
        assert_eq!(names["EditorToggleUseSoftWraps"], "View | Active Editor");
        assert_eq!(names["ProjectView.ShowMembers"], "Project View Options | Appearance");
        assert!(!names.contains_key("ToolWindowShowNamesAction"));
        assert!(system.is_toggle("EditorToggleUseSoftWraps"));
        assert!(system.is_toggle("ProjectView.ShowMembers"));
        assert!(!system.is_toggle("SplitVertically"));
    }
}
