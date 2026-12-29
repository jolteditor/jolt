// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/customization/CustomizableActionsPanel.java
// - platform/platform-impl/src/com/intellij/ide/ui/customization/CustomizationUtil.java

//! A group while the user changes it: the tree that shows it, and the changes that made it.

use crate::ActionSystem;
use crate::customization::{ActionUrl, Change, Component, CustomActionsSchema, Item};

/// Groups whose children can be changed but not they themselves (`ActionGroupCustomizationExtension`: `MainToolbar`'s).
const READ_ONLY: [&str; 1] = ["MainToolbarNewUI"];

/// A row of the tree.
#[derive(Clone, Debug)]
pub struct Node {
    /// Its own as long as the group is edited.
    pub key: u64,
    pub component: Component,
    pub children: Vec<Node>,
}

/// Where rows are dropped at another (`RowsDnDSupport.RefinedDropSupport.Position`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropAt {
    Above,
    Into,
    Below,
}

/// `ToolbarCustomizableActionsPanel`, without its looks.
pub struct EditedGroup {
    id: String,
    root: Node,
    next_key: u64,
    schema: CustomActionsSchema,
}

impl Node {
    fn name(&self) -> &str {
        match &self.component {
            Component::Group { name, .. } => name,
            _ => "",
        }
    }

    pub fn is_group(&self) -> bool {
        matches!(self.component, Component::Group { .. })
    }

    fn item(&self) -> Item {
        Item { component: self.component.clone(), children: self.children.iter().map(Self::item).collect() }
    }

    /// The nodes from this one down to `key`.
    fn path_to(&self, key: u64) -> Option<Vec<&Node>> {
        if self.key == key {
            return Some(vec![self]);
        }
        self.children.iter().find_map(|child| {
            let mut path = child.path_to(key)?;
            path.insert(0, self);
            Some(path)
        })
    }

    fn find_mut(&mut self, key: u64) -> Option<&mut Node> {
        if self.key == key { Some(self) } else { self.children.iter_mut().find_map(|child| child.find_mut(key)) }
    }
}

impl EditedGroup {
    /// The group `id` as `saved` has it, called `name`.
    pub fn new(id: &str, name: &str, saved: &CustomActionsSchema, system: &ActionSystem) -> Option<Self> {
        let component = Component::Group { id: id.to_owned(), name: name.to_owned(), popup: false };
        let root = Node { key: 0, component, children: Vec::new() };
        let mut edited = Self { id: id.to_owned(), root, next_key: 0, schema: CustomActionsSchema::default() };
        edited.show(saved.clone(), system).then_some(edited)
    }

    /// `patchActionsTreeCorrespondingToSchema`. Whether there is such a group.
    fn show(&mut self, schema: CustomActionsSchema, system: &ActionSystem) -> bool {
        self.schema = schema;
        let item = system.corrected_group(&self.id, self.root.name(), &self.schema);
        item.map(|item| self.root = self.node_of(item)).is_some()
    }

    /// `reset`: back to what is saved, or without it to what the group is by itself.
    pub fn reset(&mut self, saved: &CustomActionsSchema, to_defaults: bool, system: &ActionSystem) {
        let schema = if to_defaults { self.defaults(saved) } else { saved.clone() };
        self.show(schema, system);
    }

    /// What is saved without the changes of this group, and without other icons (`resetToDefaults`).
    pub fn defaults(&self, saved: &CustomActionsSchema) -> CustomActionsSchema {
        CustomActionsSchema::new(saved.foreign_to(self.root.name()), Default::default())
    }

    fn node_of(&mut self, item: Item) -> Node {
        self.next_key += 1;
        let key = self.next_key;
        Node { key, component: item.component, children: item.children.into_iter().map(|child| self.node_of(child)).collect() }
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    pub fn schema(&self) -> &CustomActionsSchema {
        &self.schema
    }

    pub fn set_icon(&mut self, id: &str, reference: Option<String>) {
        self.schema.set_icon(id, reference);
    }

    /// The changes as they are saved (`CustomizationUtil.optimizeSchema`), which the group has from now on.
    pub fn optimize(&mut self, system: &ActionSystem) -> CustomActionsSchema {
        if let Some(default) = system.corrected_group(&self.id, self.root.name(), &CustomActionsSchema::default()) {
            self.schema.optimize(&default, &self.root.item(), system);
        }
        self.schema.clone()
    }

    pub fn node(&self, key: u64) -> Option<&Node> {
        self.root.path_to(key)?.pop()
    }

    fn is_read_only(node: &Node) -> bool {
        node.component.action_id().is_some_and(|id| READ_ONLY.contains(&id))
    }

    /// `CustomizationRoots.isUnderCustomizationRoot`: in a group that can be changed, and none itself.
    pub fn can_change(&self, keys: &[u64]) -> bool {
        let is_under = |key: u64| {
            let path = self.root.path_to(key)?;
            let read_only = path.iter().take_while(|node| Self::is_read_only(node)).count();
            Some(path.len() > read_only + 1)
        };
        !keys.is_empty() && keys.iter().all(|key| is_under(*key) == Some(true))
    }

    /// Whether actions can be added in or below it (`AddActionActionBase.isNotApplicableForPath`).
    pub fn can_add_at(&self, key: u64) -> bool {
        self.node(key).is_some_and(|node| !Self::is_read_only(node))
    }

    /// The key of the node's group, the names of the groups down to it, and the node's place there.
    fn place_of(&self, key: u64) -> Option<(u64, Vec<String>, usize)> {
        let path = self.root.path_to(key)?;
        let (_, groups) = path.split_last()?;
        let parent = groups.last()?;
        let index = parent.children.iter().position(|child| child.key == key)?;
        Some((parent.key, groups.iter().map(|group| group.name().to_owned()).collect(), index))
    }

    /// `isMoveSupported`: all in one group, and none at its end.
    pub fn can_move(&self, keys: &[u64], down: bool) -> bool {
        let places: Vec<_> = keys.iter().filter_map(|key| self.place_of(*key)).collect();
        let Some((group, ..)) = places.first() else { return false };
        let end = if down { self.node(*group).map_or(0, |group| group.children.len()) - 1 } else { 0 };
        self.can_change(keys) && places.len() == keys.len() && places.iter().all(|(parent, _, index)| parent == group && *index != end)
    }

    /// `MoveUpAction` and `MoveDownAction`: each one place on. They must be in the tree's order.
    pub fn move_by_one(&mut self, keys: &[u64], down: bool) {
        let keys: Vec<u64> = if down { keys.iter().rev().copied().collect() } else { keys.to_vec() };
        for key in keys {
            if let Some((_, _, index)) = self.place_of(key) {
                self.move_to(key, if down { index + 1 } else { index.saturating_sub(1) });
            }
        }
    }

    /// `movePathInActionsTree`.
    fn move_to(&mut self, key: u64, index: usize) {
        let Some((group, path, from)) = self.place_of(key) else { return };
        let Some(group) = self.root.find_mut(group).filter(|group| index < group.children.len()) else { return };
        let node = group.children.remove(from);
        let component = node.component.clone();
        group.children.insert(index, node);
        self.schema.add(ActionUrl { path, component, change: Change::Moved(from), position: index });
    }

    /// `removePaths`.
    pub fn remove(&mut self, keys: &[u64]) {
        for key in keys {
            self.take(*key);
        }
    }

    fn take(&mut self, key: u64) -> Option<Node> {
        let (group, path, position) = self.place_of(key)?;
        let node = self.root.find_mut(group)?.children.remove(position);
        self.schema.add(ActionUrl { path, component: node.component.clone(), change: Change::Deleted, position });
        Some(node)
    }

    /// Puts it in the group `key`, at the place `position` there.
    fn insert(&mut self, key: u64, position: usize, node: Node) {
        let Some(path) = self.root.path_to(key) else { return };
        let path = path.iter().map(|group| group.name().to_owned()).collect();
        let component = node.component.clone();
        if let Some(group) = self.root.find_mut(key) {
            group.children.insert(position, node);
            self.schema.add(ActionUrl { path, component, change: Change::Added, position });
        }
    }

    /// `AddActionActionBase.actionPerformed`: at the end of the group `key`, or below the action. Groups become popups. The key
    /// of the last one added.
    pub fn add(&mut self, key: u64, components: Vec<Component>, system: &ActionSystem) -> Option<u64> {
        let node = self.node(key)?;
        let (group, position) = if node.is_group() {
            (key, node.children.len())
        } else {
            let (group, _, index) = self.place_of(key)?;
            (group, index + 1)
        };
        let mut last = None;
        for (index, mut component) in components.into_iter().enumerate() {
            if let Component::Group { popup, .. } = &mut component {
                *popup = true;
            }
            let node = self.node_of(system.item_of(component));
            last = Some(node.key);
            self.insert(group, position + index, node);
        }
        last
    }

    /// `AddSeparatorAction`: below the row, in its group.
    pub fn add_separator(&mut self, key: u64) -> Option<u64> {
        let (group, _, index) = self.place_of(key)?;
        let node = self.node_of(Item { component: Component::Separator, children: Vec::new() });
        let key = node.key;
        self.insert(group, index + 1, node);
        Some(key)
    }

    /// `MyActionsTreeModel.canDrop`. IntelliJ also lets a group that can't be changed be dragged.
    pub fn can_drop(&self, dragged: u64, target: u64, at: DropAt) -> bool {
        let (Some(from), Some(target_node)) = (self.place_of(dragged), self.node(target)) else { return false };
        if !self.can_change(&[dragged]) || self.node(dragged).is_some_and(|node| node.path_to(target).is_some()) {
            return false;
        }
        if at == DropAt::Into {
            return target_node.is_group() && from.0 != target && !Self::is_read_only(target_node);
        }
        let Some(to) = self.place_of(target) else { return false };
        let stays = from.0 == to.0 && ((at == DropAt::Above && from.2 + 1 == to.2) || (at == DropAt::Below && from.2 == to.2 + 1));
        !stays && self.can_change(&[target])
    }

    /// `MyActionsTreeModel.drop`.
    pub fn drop(&mut self, dragged: u64, target: u64, at: DropAt) {
        if !self.can_drop(dragged, target, at) {
            return;
        }
        if at == DropAt::Into {
            let Some(node) = self.take(dragged) else { return };
            let end = self.node(target).map_or(0, |group| group.children.len());
            return self.insert(target, end, node);
        }
        let (Some(from), Some(to)) = (self.place_of(dragged), self.place_of(target)) else { return };
        let position = to.2 + usize::from(at == DropAt::Below);
        if from.0 == to.0 {
            // Without the dragged one, those after it are one place further up.
            return self.move_to(dragged, position - usize::from(from.2 < position));
        }
        if let Some(node) = self.take(dragged) {
            self.insert(to.0, position, node);
        }
    }
}
