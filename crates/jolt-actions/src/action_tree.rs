// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/Group.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/ActionsTreeUtil.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/ActionTreeGroupUtil.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/VcsKeymapExtension.java

//! The tree of all actions as the keymap settings group them, and an action's path in it
//! ("Main Menu | File | Save All"), which the shortcut dialog shows.

use std::collections::{BTreeSet, HashSet};

use crate::group::Child;
use crate::menu::strip_mnemonic;
use crate::registry::{ActionDef, ActionKind};
use crate::{ActionSystem, MAIN_MENU};

/// `Group.SETTINGS_GROUP_SEPARATOR`.
const PATH_SEPARATOR: &str = " | ";
/// `IdeActions.GROUP_EDITOR`.
const EDITOR_GROUP: &str = "EditorActions";
/// `ActionTreeGroupUtil`'s `EDITOR_PREFIX`.
const EDITOR_PREFIX: &str = "Editor";
/// `IdeActions.GROUP_GENERATE`, `GROUP_NEW` and `GROUP_CHANGE_SCHEME`.
const OTHER_EXCLUDED_GROUPS: [&str; 3] = ["GenerateGroup", "NewGroup", "ChangeScheme"];

/// A node of the tree.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Group(Group),
    Action(String),
    Separator,
}

/// A group of the tree (`Group`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    pub name: String,
    pub id: Option<String>,
    pub children: Vec<Node>,
}

impl Group {
    fn new(name: impl Into<String>, id: Option<&str>) -> Self {
        Self { name: name.into(), id: id.map(str::to_owned), children: Vec::new() }
    }

    /// `normalizeSeparators`: none at the end and no two in a row.
    fn normalize_separators(&mut self) {
        while self.children.last() == Some(&Node::Separator) {
            self.children.pop();
        }
        self.children.dedup_by(|a, b| *a == Node::Separator && *b == Node::Separator);
    }

    /// `initIds`: the actions and groups under this one.
    fn collect_ids<'a>(&'a self, ids: &mut HashSet<&'a str>) {
        for child in &self.children {
            match child {
                Node::Action(id) => _ = ids.insert(id),
                Node::Group(group) => {
                    group.collect_ids(ids);
                    ids.extend(group.id.as_deref());
                }
                Node::Separator => {}
            }
        }
    }

    /// Whether an action or a group with an id is under this one (`initIds`).
    pub fn has_ids(&self) -> bool {
        let mut ids = HashSet::new();
        self.collect_ids(&mut ids);
        !ids.is_empty()
    }

    /// `getActionQualifiedPath` on the root: the names of the groups around the action `id` where
    /// it first is, then its own.
    pub fn action_path(&self, id: &str, system: &ActionSystem) -> Option<String> {
        self.children.iter().find_map(|child| match child {
            Node::Action(action) if action == id => Some(system.action_name(id)),
            Node::Group(group) if group.id.as_deref() == Some(id) => Some(group.name.clone()),
            Node::Group(group) => Some(format!("{}{PATH_SEPARATOR}{}", group.name, group.action_path(id, system)?)),
            _ => None,
        })
    }
}

/// `GroupPopupMode`, without its forced popups.
#[derive(Clone, Copy, PartialEq)]
enum PopupMode {
    /// A group is a node of its own when it has a text or is a popup; else its actions join the
    /// group it is in.
    Default,
    ForceNonPopup,
}

impl ActionSystem {
    /// The text of the action `id` without its mnemonic, else its id (`getTextToCompare`).
    pub fn action_name(&self, id: &str) -> String {
        self.registry.get(id).and_then(text_of).unwrap_or_else(|| id.to_owned())
    }

    /// `ActionsTreeUtil.getName`: the text, the id, or for a nameless group its first child's name.
    pub(crate) fn group_name(&self, def: &ActionDef) -> String {
        if let Some(text) = text_of(def) {
            return text;
        }
        if !def.is_anonymous() {
            return def.id.clone();
        }
        let first = match &def.kind {
            ActionKind::Group { children, .. } => children.iter().find_map(|child| self.registry.get(child.id()?)),
            ActionKind::Action => None,
        };
        first.map_or_else(|| "Empty unnamed group".to_owned(), |child| format!("group.{}", self.group_name(child)))
    }

    /// `ActionTreeGroupUtil.createMainGroup`, without a filter.
    pub fn main_group(&self) -> Group {
        Builder { system: self, filter: None }.main_group()
    }

    /// `createMainGroup` with a filter: the actions and groups `accepts` takes and the groups
    /// around them, of the top groups those left with something or that `keeps` names
    /// (`removeEmptyFilteredGroups`).
    pub fn filtered_main_group(&self, accepts: &dyn Fn(&ActionDef) -> bool, keeps: &dyn Fn(&str) -> bool) -> Group {
        let mut main = Builder { system: self, filter: Some(accepts) }.main_group();
        main.children.retain(|child| !matches!(child, Node::Group(group) if group.children.is_empty() && !keeps(&group.name)));
        main
    }
}

/// Builds the tree of the actions a filter takes, or of all.
struct Builder<'a> {
    system: &'a ActionSystem,
    filter: Option<&'a dyn Fn(&ActionDef) -> bool>,
}

impl std::ops::Deref for Builder<'_> {
    type Target = ActionSystem;
    fn deref(&self) -> &ActionSystem {
        self.system
    }
}

impl Builder<'_> {
    fn main_group(&self) -> Group {
        let message = |key: &str| self.bundles.get("messages.KeyMapBundle", key).unwrap_or_default().to_owned();
        let mut main = Group::new(message("all.actions.group.title"), None);
        main.children.push(Node::Group(self.editor_group(message("editor.actions.group.title"))));
        main.children.push(Node::Group(self.main_menu_group(message("main.menu.action.title"))));
        main.children.push(Node::Group(self.version_control_group(message("version.control.group.title"))));
        for key in ["macros.group.title", "intentions.group.title", "quick.lists.group.title"] {
            main.children.push(Node::Group(Group::new(message(key), None)));
        }
        main.children.push(Node::Group(self.plugins_group(message("plugins.group.title"))));
        let other = self.other_group(message("other.group.title"), &main);
        main.children.push(Node::Group(other));
        main
    }

    /// `wrapFilter`: leaves out an action whose shortcuts can't change, then what the filter does.
    /// Those that take another's shortcuts stay, as `keymap.show.alias.actions` is on.
    fn listed(&self, id: &str) -> bool {
        crate::ShortcutRestrictions::for_action(id).allow_changing
            && self.filter.is_none_or(|filter| self.registry.get(id).is_some_and(filter))
    }

    fn children_of(&self, group: &str) -> Vec<&Child> {
        match self.registry.get(group).map(|def| &def.kind) {
            Some(ActionKind::Group { children, .. }) => children.iter().collect(),
            _ => Vec::new(),
        }
    }

    /// `ActionsTreeUtil.createGroup`.
    fn create_group(&self, def: &ActionDef, mode: PopupMode, depth: usize) -> Group {
        let mut group = Group::new(self.group_name(def), (!def.is_anonymous()).then_some(def.id.as_str()));
        // A group added to itself, however deep, would never end.
        if depth < 16 {
            for child in self.children_of(&def.id) {
                self.add_action(&mut group, child, mode, depth + 1);
            }
        }
        group.normalize_separators();
        group
    }

    /// `ActionsTreeUtil.addActionImpl`.
    fn add_action(&self, group: &mut Group, child: &Child, mode: PopupMode, depth: usize) {
        let Some(id) = child.id() else {
            // A separator has no text for a filter to find.
            if self.filter.is_none() {
                group.children.push(Node::Separator);
            }
            return;
        };
        let Some(def) = self.registry.get(id) else { return };
        match &def.kind {
            ActionKind::Group { popup, .. } => {
                let child = self.create_group(def, mode, depth);
                if mode == PopupMode::Default && (*popup || text_of(def).is_some()) {
                    if !child.children.is_empty() || self.listed(id) {
                        group.children.push(Node::Group(child));
                    }
                } else {
                    group.children.extend(child.children);
                }
            }
            ActionKind::Action if self.listed(id) => group.children.push(Node::Action(id.to_owned())),
            ActionKind::Action => {}
        }
    }

    /// `createEditorActionsGroup`: the actions of the editor group and those in it, by id.
    fn editor_group(&self, title: String) -> Group {
        fn add(system: &Builder, group: &str, ids: &mut Vec<String>, depth: usize) {
            for id in system.children_of(group).into_iter().filter_map(Child::id) {
                match system.registry.get(id) {
                    Some(def) if def.is_group() && depth < 16 => add(system, id, ids, depth + 1),
                    Some(def) if !def.is_group() && system.listed(id) => ids.push(id.to_owned()),
                    _ => {}
                }
            }
        }
        let mut ids = Vec::new();
        add(self, EDITOR_GROUP, &mut ids, 0);
        ids.sort();
        let mut group = Group::new(title, Some(EDITOR_GROUP));
        group.children = ids.into_iter().map(Node::Action).collect();
        group
    }

    /// `createMainMenuGroup`.
    fn main_menu_group(&self, title: String) -> Group {
        let mut group = Group::new(title, Some(MAIN_MENU));
        for def in self.children_of(MAIN_MENU).into_iter().filter_map(|child| self.registry.get(child.id()?)) {
            if def.is_group() {
                let menu = self.create_group(def, PopupMode::Default, 0);
                if !menu.children.is_empty() {
                    group.children.push(Node::Group(menu));
                }
            }
        }
        group
    }

    /// `VcsKeymapExtension.createGroup`.
    fn version_control_group(&self, title: String) -> Group {
        let mut group = Group::new(title, None);
        for (id, mode) in [
            ("VcsGroup", PopupMode::Default),
            ("Vcs.KeymapGroup", PopupMode::Default),
            ("VcsGeneral.KeymapGroup", PopupMode::ForceNonPopup),
        ] {
            for child in self.children_of(id) {
                self.add_action(&mut group, child, mode, 0);
            }
        }
        group.normalize_separators();
        group
    }

    /// `createPluginsActionsGroup`: each plugin's actions by name, whether or not they are in
    /// another group too.
    fn plugins_group(&self, title: String) -> Group {
        let mut group = Group::new(title, None);
        let plugins: BTreeSet<&str> = self.registry.actions().filter_map(|def| def.plugin.as_deref()).collect();
        for plugin in plugins {
            let ids = self.registry.actions().filter(|def| def.plugin.as_deref() == Some(plugin) && !self.non_executable_group(def));
            let mut actions = Group::new(plugin, None);
            actions.children = self.sorted_by_name(ids.map(|def| def.id.clone()).filter(|id| self.listed(id)));
            if !actions.children.is_empty() {
                group.children.push(Node::Group(actions));
            }
        }
        group
    }

    /// `createOtherGroup`: its own group's subgroups by name, then every action no other group has.
    fn other_group(&self, title: String, main: &Group) -> Group {
        let mut other = Group::new(title, None);
        for child in self.children_of("Other.KeymapGroup") {
            self.add_action(&mut other, child, PopupMode::Default, 0);
        }
        other.children.sort_by_cached_key(|child| match child {
            Node::Group(group) => group.name.clone(),
            _ => String::new(),
        });
        let mut ids = HashSet::new();
        main.collect_ids(&mut ids);
        other.collect_ids(&mut ids);
        let mut rest: BTreeSet<&str> = self
            .own
            .action_ids()
            .filter(|id| {
                let editor = id.strip_prefix(EDITOR_PREFIX);
                editor.is_none_or(|name| self.registry.get(&format!("${name}")).is_none())
            })
            .chain(self.registry.actions().filter(|def| !def.is_group()).map(|def| def.id.as_str()))
            .filter(|id| !ids.contains(id))
            .collect();
        fn exclude(system: &Builder, group: &str, rest: &mut BTreeSet<&str>, depth: usize) {
            for id in system.children_of(group).into_iter().filter_map(Child::id) {
                if system.registry.get(id).is_some_and(ActionDef::is_group) && depth < 16 {
                    exclude(system, id, rest, depth + 1);
                } else {
                    rest.remove(id);
                }
            }
        }
        for group in OTHER_EXCLUDED_GROUPS {
            exclude(self, group, &mut rest, 0);
        }
        // A group that can run itself and is in no listed group.
        rest.extend(
            self.registry
                .actions()
                .filter(|def| def.is_group() && !def.is_anonymous() && !self.non_executable_group(def))
                .map(|def| def.id.as_str())
                .filter(|id| !ids.contains(id) && self.listed(id) && !self.parents_listed(id, &ids)),
        );
        // `filtered(actionOrStub)`: an id of the keymap without an action isn't listed.
        let listed = rest.into_iter().filter(|id| self.registry.get(id).is_some() && self.listed(id)).map(str::to_owned);
        other.children.extend(self.sorted_by_name(listed));
        other
    }

    /// Whether a group around `id`, at any depth, is in `listed`.
    fn parents_listed(&self, id: &str, listed: &HashSet<&str>) -> bool {
        let (mut seen, mut next) = (HashSet::new(), vec![id.to_owned()]);
        while let Some(id) = next.pop() {
            for def in self.registry.actions() {
                if self.children_of(&def.id).iter().any(|child| child.id() == Some(&id)) && seen.insert(def.id.clone()) {
                    if listed.contains(def.id.as_str()) {
                        return true;
                    }
                    next.push(def.id.clone());
                }
            }
        }
        false
    }

    /// `isNonExecutableActionGroup`.
    fn non_executable_group(&self, def: &ActionDef) -> bool {
        let id = def.id.to_lowercase();
        matches!(def.kind, ActionKind::Group { popup, .. } if popup || text_of(def).is_none() || id.contains("popup") || id.contains("toolbar"))
    }

    /// `sortByTextToCompare`.
    fn sorted_by_name(&self, ids: impl Iterator<Item = String>) -> Vec<Node> {
        let mut named: Vec<(String, String)> = ids.map(|id| (self.action_name(&id), id)).collect();
        named.sort();
        named.into_iter().map(|(_, id)| Node::Action(id)).collect()
    }
}

/// An action's text without its mnemonic, if it has one.
fn text_of(def: &ActionDef) -> Option<String> {
    def.text.as_deref().map(strip_mnemonic).filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use crate::{ActionSystem, MAC_KEYMAP};

    #[test]
    fn finds_the_path_of_an_action() {
        let system = ActionSystem::load_bundled(MAC_KEYMAP);
        let tree = system.main_group();
        let path = |id: &str| tree.action_path(id, &system);
        assert_eq!(path("SaveAll").as_deref(), Some("Main Menu | File | Save All"));
        assert_eq!(path("EditorSelectWord").as_deref(), Some("Editor Actions | Extend Selection"));
        assert_eq!(path("NoSuchAction"), None);
        // An action that takes another's shortcuts, one of a platform plugin and a text's own sign.
        assert_eq!(path("PopupMenu-return").as_deref(), Some("Other | Popup Menu Actions | Invoke Selected Action"));
        assert_eq!(path("NavBar-return").as_deref(), Some("Plugins | Navigation Bar | Perform Action on Selected Item"));
        assert_eq!(path("DirDiffMenu.SynchronizeDiff").as_deref(), Some("Version Control Systems | Diff & Merge | Synchronize Selected"));
        assert_eq!(path("ExpandLiveTemplateByTab"), None);
    }

    #[test]
    fn a_filter_keeps_the_groups_around_what_it_takes() {
        let system = ActionSystem::load_bundled(MAC_KEYMAP);
        let tree = system.filtered_main_group(&|def| def.id == "SaveAll", &|_| false);
        assert_eq!(tree.action_path("SaveAll", &system).as_deref(), Some("Main Menu | File | Save All"));
        assert_eq!(tree.action_path("CloseProject", &system), None);
        assert_eq!(tree.children.len(), 1);
        assert!(!system.filtered_main_group(&|_| false, &|name| name == "Macros").has_ids());
    }
}
