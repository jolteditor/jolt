// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/customization/ActionUrl.java
// - platform/platform-impl/src/com/intellij/ide/ui/customization/CustomActionsSchema.kt
// - platform/platform-impl/src/com/intellij/ide/ui/customization/CustomizationUtil.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/ActionsTreeUtil.java

//! What the user changed in the groups of actions that toolbars show: what was added, removed or moved, and other icons.

mod editing;
#[cfg(test)]
mod tests;

pub use editing::{DropAt, EditedGroup, Node};

use std::collections::BTreeMap;

use crate::ActionSystem;
use crate::group::Child;
use crate::menu::MenuEntry;
use crate::registry::{ActionDef, ActionKind};

/// How deep groups may be in each other; one in itself would never end.
const DEEPEST: usize = 16;

/// What a change is about (`ActionUrl.getComponent`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Component {
    Separator,
    Action(String),
    Group {
        id: String,
        name: String,
        /// Whether it opens a popup, whatever it does by itself (`isForceShowAsPopup`).
        popup: bool,
    },
}

impl Component {
    /// The id of its action or group (`CustomizableActionsPanel.getActionId`).
    pub fn action_id(&self) -> Option<&str> {
        match self {
            Self::Separator => None,
            Self::Action(id) | Self::Group { id, .. } => Some(id),
        }
    }

    /// `ActionUrl.equals`: a group's name may have changed since.
    fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Group { id, popup, .. }, Self::Group { id: other_id, popup: other_popup, .. }) => (id, popup) == (other_id, other_popup),
            _ => self == other,
        }
    }
}

/// `ActionUrl.getActionType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Deleted,
    /// From this place among the group's children.
    Moved(usize),
}

/// One change of a group (`ActionUrl`).
#[derive(Clone, Debug)]
pub struct ActionUrl {
    /// The names of the groups down to the changed one.
    pub path: Vec<String>,
    pub component: Component,
    pub change: Change,
    /// Among the group's children.
    pub position: usize,
}

impl PartialEq for ActionUrl {
    fn eq(&self, other: &Self) -> bool {
        self.component.is_same(&other.component)
            && (self.change, self.position) == (other.change, other.position)
            && self.path == other.path
    }
}

impl ActionUrl {
    /// `getInverted`.
    fn inverted(&self) -> Self {
        let (change, position) = match self.change {
            Change::Added => (Change::Deleted, self.position),
            Change::Deleted => (Change::Added, self.position),
            Change::Moved(from) => (Change::Moved(self.position), from),
        };
        Self { change, position, ..self.clone() }
    }

    /// `ActionUrlComparator`: what is deleted first, from the end, then what is added, from the start.
    fn order(&self) -> (u8, isize) {
        let position = self.position as isize;
        match self.change {
            Change::Deleted => (1, -position),
            Change::Added => (2, position),
            Change::Moved(_) => (3, position),
        }
    }

    /// `ActionsTreeUtil.areEqual`: the changed group is at `path`, which may begin further down.
    fn is_at(&self, path: &[String]) -> bool {
        self.path.ends_with(path)
    }
}

/// A group, an action or a separator in the tree of a customized group.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub component: Component,
    /// Those of a group.
    pub children: Vec<Item>,
}

impl Item {
    fn name(&self) -> Option<&str> {
        match &self.component {
            Component::Group { name, .. } => Some(name),
            _ => None,
        }
    }

    /// As a group has it.
    pub(crate) fn child(&self) -> Child {
        self.component.action_id().map_or(Child::Separator(None), |id| Child::Action(id.to_owned()))
    }
}

/// `CustomActionsSchema`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CustomActionsSchema {
    actions: Vec<ActionUrl>,
    /// By an action's id: another action with an icon, or the path of a picture.
    icons: BTreeMap<String, String>,
}

impl CustomActionsSchema {
    pub fn new(actions: Vec<ActionUrl>, icons: BTreeMap<String, String>) -> Self {
        let mut schema = Self { actions: Vec::new(), icons };
        schema.set_actions(actions);
        schema
    }

    pub fn is_empty(&self) -> bool {
        self.actions.is_empty() && self.icons.is_empty()
    }

    pub fn actions(&self) -> &[ActionUrl] {
        &self.actions
    }

    /// `addAction`: one that undoes another takes it away instead.
    pub fn add(&mut self, url: ActionUrl) {
        if self.actions.contains(&url) {
            return;
        }
        let inverted = url.inverted();
        match self.actions.iter().position(|other| *other == inverted) {
            Some(index) => _ = self.actions.remove(index),
            None => self.actions.push(url),
        }
    }

    pub fn set_actions(&mut self, mut actions: Vec<ActionUrl>) {
        actions.sort_by_key(ActionUrl::order);
        self.actions = actions;
    }

    /// `getIconPath`.
    pub fn icon(&self, id: &str) -> Option<&str> {
        self.icons.get(id).map(String::as_str)
    }

    pub fn icons(&self) -> &BTreeMap<String, String> {
        &self.icons
    }

    /// `addIconCustomization`, or `removeIconCustomization` without a reference.
    pub fn set_icon(&mut self, id: &str, reference: Option<String>) {
        match reference {
            Some(reference) => _ = self.icons.insert(id.to_owned(), reference),
            None => _ = self.icons.remove(id),
        }
    }

    /// The changes of others than the group called `name` (`ToolbarCustomizableActionsPanel.updateLocalSchema`), and no icons.
    pub fn foreign_to(&self, name: &str) -> Vec<ActionUrl> {
        self.actions.iter().filter(|url| !url.path.iter().any(|group| group == name)).cloned().collect()
    }

    /// `CustomizationUtil.optimizeSchema`: the changes that make `tree` of what `default` was. Those of other groups stay.
    pub fn optimize(&mut self, default: &Item, tree: &Item, system: &ActionSystem) {
        let mut actions = self.foreign_to(tree.name().unwrap_or_default());
        compare(&mut Vec::new(), Some(default), tree, system, &mut actions);
        self.set_actions(actions);
    }
}

/// The changes of a group and those in it.
fn compare(path: &mut Vec<String>, default: Option<&Item>, tree: &Item, system: &ActionSystem, changes: &mut Vec<ActionUrl>) {
    let Some(name) = tree.name() else { return };
    // One at a new place: what it has by itself.
    let own;
    let default = match default {
        Some(default) => default,
        None => {
            let Some(def) = tree.component.action_id().and_then(|id| system.registry.get(id)) else { return };
            own = system.group_item(def, name.to_owned(), &mut Vec::new(), &[]);
            &own
        }
    };
    path.push(name.to_owned());
    let kept = common(&default.children, &tree.children);
    let change = |item: &Item, change, position| ActionUrl { path: path.clone(), component: item.component.clone(), change, position };
    let (mut before, mut after) = (0, 0);
    for (old, new) in kept.iter().copied().chain([(default.children.len(), tree.children.len())]) {
        changes.extend((before..old).map(|index| change(&default.children[index], Change::Deleted, index)));
        changes.extend((after..new).map(|index| change(&tree.children[index], Change::Added, index)));
        (before, after) = (old + 1, new + 1);
    }
    for child in &tree.children {
        // `getTreePath`: found by its name.
        let default = default.children.iter().find(|other| other.name().is_some() && other.name() == child.name());
        compare(path, default, child, system, changes);
    }
    path.pop();
}

/// The items that both have, in the same order: the longest such list (`Diff.buildChanges`).
fn common(old: &[Item], new: &[Item]) -> Vec<(usize, usize)> {
    let same = |a: usize, b: usize| old[a].component.is_same(&new[b].component);
    let mut lengths = vec![vec![0usize; new.len() + 1]; old.len() + 1];
    for a in (0..old.len()).rev() {
        for b in (0..new.len()).rev() {
            lengths[a][b] = if same(a, b) { lengths[a + 1][b + 1] + 1 } else { lengths[a + 1][b].max(lengths[a][b + 1]) };
        }
    }
    let (mut a, mut b, mut kept) = (0, 0, Vec::new());
    while a < old.len() && b < new.len() {
        if same(a, b) {
            kept.push((a, b));
            (a, b) = (a + 1, b + 1);
        } else if lengths[a + 1][b] >= lengths[a][b + 1] {
            a += 1;
        } else {
            b += 1;
        }
    }
    kept
}

impl ActionSystem {
    /// The group `id`, called `name`, with the changes made to it (`ActionsTreeUtil.createCorrectedGroup`).
    pub fn corrected_group(&self, id: &str, name: &str, schema: &CustomActionsSchema) -> Option<Item> {
        let def = self.registry.get(id).filter(|def| def.is_group())?;
        Some(self.group_item(def, name.to_owned(), &mut Vec::new(), schema.actions()))
    }

    /// The entries of the toolbar `id`, called `name`, with what the user has changed in it.
    pub fn customized_menu(&self, id: &str, name: &str, schema: &CustomActionsSchema, place: Option<&str>) -> Vec<MenuEntry> {
        self.corrected_group(id, name, schema).map_or_else(Vec::new, |group| self.registry.menu_of(&group, place))
    }

    /// The item for a component that is added to a group: a group has what it has by itself.
    pub fn item_of(&self, component: Component) -> Item {
        let def = component.action_id().and_then(|id| self.registry.get(id)).filter(|def| def.is_group());
        let children = match (&component, def) {
            (Component::Group { name, .. }, Some(def)) => self.group_item(def, name.clone(), &mut Vec::new(), &[]).children,
            _ => Vec::new(),
        };
        Item { component, children }
    }

    /// The text that the tree shows for it (`CustomizationUtil.acceptObjectIconAndText`).
    pub fn component_text(&self, component: &Component) -> String {
        match component {
            Component::Separator => "-------------".to_owned(),
            Component::Action(id) => self.action_name(id),
            Component::Group { name, .. } => name.clone(),
        }
    }

    fn group_item(&self, def: &ActionDef, name: String, path: &mut Vec<String>, changes: &[ActionUrl]) -> Item {
        path.push(name.clone());
        let id = def.id.clone();
        // `setForceShowAsPopup`: as in the changes that are about it.
        let popup = changes.iter().rev().find_map(|url| match &url.component {
            Component::Group { id: changed, popup, .. } if *changed == id => Some(*popup),
            _ => None,
        });
        let mut children: Vec<Component> = self.group_children(&def.id).iter().filter_map(|child| self.component_of(child)).collect();
        for url in changes.iter().filter(|url| url.is_at(path)) {
            if !self.is_known(&url.component) {
                continue;
            }
            match url.change {
                Change::Added => children.insert(url.position.min(children.len()), url.component.clone()),
                // Only what it was made for, as an action may be elsewhere by now.
                Change::Deleted => {
                    let removed = children.get(url.position);
                    if removed.is_some_and(|child| self.component_text(child) == self.component_text(&url.component)) {
                        children.remove(url.position);
                    }
                }
                Change::Moved(_) => {}
            }
        }
        let children = children
            .into_iter()
            .map(|component| {
                let group = match &component {
                    Component::Group { id, name, .. } if path.len() < DEEPEST => self.registry.get(id).map(|def| (def, name)),
                    _ => None,
                };
                match group {
                    Some((def, name)) => {
                        let mut item = self.group_item(def, name.clone(), path, changes);
                        if let (Component::Group { popup, .. }, Component::Group { popup: added, .. }) = (&mut item.component, &component) {
                            *popup |= *added;
                        }
                        item
                    }
                    None => Item { component, children: Vec::new() },
                }
            })
            .collect();
        path.pop();
        Item { component: Component::Group { id, name, popup: popup.unwrap_or(false) }, children }
    }

    fn group_children(&self, id: &str) -> Vec<Child> {
        match self.registry.get(id).map(|def| &def.kind) {
            Some(ActionKind::Group { children, .. }) => children.iter().cloned().collect(),
            _ => Vec::new(),
        }
    }

    fn component_of(&self, child: &Child) -> Option<Component> {
        let Child::Action(id) = child else { return Some(Component::Separator) };
        let def = self.registry.get(id)?;
        if self.is_fixed(def) {
            return None;
        }
        Some(if def.is_group() {
            Component::Group { id: id.clone(), name: self.group_name(def), popup: false }
        } else {
            Component::Action(id.clone())
        })
    }

    /// `NonCustomizableAction`.
    fn is_fixed(&self, def: &ActionDef) -> bool {
        def.class.as_deref() == Some("com.intellij.openapi.updateSettings.impl.IdeUpdateToolbarWidget")
    }

    /// `getComponentAction`: whether there is such an action. The id of a group declared without one is another's when there are
    /// more such groups than before.
    fn is_known(&self, component: &Component) -> bool {
        match component {
            Component::Separator => true,
            Component::Action(id) => self.registry.get(id).is_some(),
            Component::Group { id, name, .. } => {
                self.registry.get(id).is_some_and(|def| def.is_group() && (!def.is_anonymous() || self.group_name(def) == *name))
            }
        }
    }
}
