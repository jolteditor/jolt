// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/codeInsight/template/impl/TemplateListPanel.java.

//! The groups of templates as the page has them, before they are applied.

use std::collections::{BTreeSet, HashMap, HashSet};

use jolt_editor::live_templates::{ExpandKey, LiveTemplate, LiveTemplates, sort_key};
use jolt_ui::tree::TreeNode;

/// `ABBREVIATION`: a new template's key.
pub(super) const ABBREVIATION: &str = "<abbreviation>";
/// `TemplateSettings.USER_GROUP_NAME`.
pub(super) const USER_GROUP: &str = "user";

/// A node of the tree, by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Node {
    Group(usize),
    Template(usize),
}

pub(super) struct Group {
    pub id: usize,
    /// The names of the groups that it is in and its own, with [`PATH_SEPARATOR`] between them.
    pub name: String,
    /// Whether it is a group of its own, not just there for the groups in it.
    pub is_listed: bool,
    /// In the tree's order.
    children: Vec<Node>,
}

impl Group {
    fn templates(&self) -> impl Iterator<Item = usize> {
        self.children.iter().filter_map(|node| if let Node::Template(id) = node { Some(*id) } else { None })
    }

    /// The name that the tree shows (`getPath`).
    pub fn own_name(&self) -> &str {
        self.name.rsplit(PATH_SEPARATOR).next().unwrap_or(&self.name)
    }

    /// Whether other groups are in it. It can't be renamed then.
    pub fn has_groups(&self) -> bool {
        self.children.iter().any(|node| matches!(node, Node::Group(_)))
    }
}

/// `TemplateGroup.PATH_SEPARATOR`.
pub(super) const PATH_SEPARATOR: &str = "//";

#[derive(Default)]
pub(super) struct Model {
    /// In the order they were added.
    groups: Vec<Group>,
    /// The groups that are in no other, in the tree's order.
    roots: Vec<Node>,
    templates: HashMap<usize, LiveTemplate>,
    last: usize,
}

/// Why the templates can't be applied.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Problem {
    NoKey { group: String },
    NoText { key: String, group: String },
    Twice { key: String, group: String },
}

fn is_after(name: &str, other: &str) -> bool {
    name.to_lowercase() > other.to_lowercase()
}

impl Model {
    pub fn of(templates: &LiveTemplates) -> Self {
        let mut model = Self::default();
        let mut all: Vec<_> = templates.all.iter().collect();
        all.sort_by_cached_key(|template| (template.group.to_lowercase(), sort_key(template)));
        for template in all {
            let group = model.group_or_new(&template.group);
            let id = model.next();
            model.templates.insert(id, template.clone());
            model.groups[group].children.push(Node::Template(id));
        }
        model
    }

    fn next(&mut self) -> usize {
        self.last += 1;
        self.last
    }

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn group(&self, id: usize) -> Option<&Group> {
        self.groups.iter().find(|group| group.id == id)
    }

    pub fn is_group(&self, name: &str) -> bool {
        self.groups.iter().any(|group| group.is_listed && group.name == name)
    }

    pub fn template(&self, id: usize) -> Option<&LiveTemplate> {
        self.templates.get(&id)
    }

    pub fn template_mut(&mut self, id: usize) -> Option<&mut LiveTemplate> {
        self.templates.get_mut(&id)
    }

    /// The place of the group of this name, which goes in the tree with those that it is in if it is new (`insertNewGroup`).
    fn group_or_new(&mut self, name: &str) -> usize {
        let mut parent: Option<usize> = None;
        let ends = name.match_indices(PATH_SEPARATOR).map(|(at, _)| at).chain([name.len()]);
        for end in ends {
            let path = &name[..end];
            if let Some(index) = self.groups.iter().position(|group| group.name == path) {
                parent = Some(index);
                continue;
            }
            let id = self.next();
            let siblings = parent.map_or(&self.roots, |parent| &self.groups[parent].children);
            // Before the templates, among the groups in the order of their names (`TemplateGroupOrderProvider`).
            let is_behind = |node: &Node| match node {
                Node::Group(id) => self.group(*id).is_some_and(|group| is_after(&group.name, path)),
                Node::Template(_) => true,
            };
            let place = siblings.iter().position(is_behind).unwrap_or(siblings.len());
            let siblings = parent.map_or(&mut self.roots, |parent| &mut self.groups[parent].children);
            siblings.insert(place, Node::Group(id));
            self.groups.push(Group { id, name: path.to_owned(), is_listed: false, children: Vec::new() });
            parent = Some(self.groups.len() - 1);
        }
        let index = parent.unwrap_or_default();
        self.groups[index].is_listed = true;
        index
    }

    pub fn add_group(&mut self, name: &str) -> usize {
        let index = self.group_or_new(name);
        self.groups[index].id
    }

    /// `registerTemplate`.
    pub fn add(&mut self, template: LiveTemplate) -> usize {
        let id = self.next();
        self.place(id, template);
        id
    }

    fn place(&mut self, id: usize, template: LiveTemplate) {
        let group = self.group_or_new(&template.group);
        // A group in the group counts by its whole name (`getIndexToInsert`).
        let is_behind = |node: &Node| match node {
            Node::Template(id) => is_after(&self.templates[id].key, &template.key),
            Node::Group(id) => self.group(*id).is_some_and(|group| is_after(&group.name, &template.key)),
        };
        let children = &self.groups[group].children;
        let index = children.iter().position(is_behind).unwrap_or(children.len());
        self.groups[group].children.insert(index, Node::Template(id));
        self.templates.insert(id, template);
    }

    /// The group that a new template goes in with `selected` alone selected (`addTemplate`).
    pub fn group_for_new(&self, selected: Option<Node>) -> String {
        let name = match selected {
            Some(Node::Template(id)) => self.template(id).map(|template| &template.group),
            Some(Node::Group(id)) => self.group(id).map(|group| &group.name),
            None => None,
        };
        name.map_or(USER_GROUP, |name| name).to_owned()
    }

    /// `renameGroup`: it stays where it is.
    pub fn rename(&mut self, id: usize, name: &str) {
        let Some(group) = self.groups.iter_mut().find(|group| group.id == id) else { return };
        let path = group.name.len() - group.own_name().len();
        group.name.replace_range(path.., name);
        for id in group.templates() {
            if let Some(template) = self.templates.get_mut(&id) {
                template.group.clone_from(&group.name);
            }
        }
    }

    /// `moveTemplates`.
    pub fn move_to(&mut self, templates: &[usize], group: &str) {
        for id in templates {
            let Some(template) = self.templates.get(id).cloned() else { continue };
            self.take(*id);
            self.place(*id, LiveTemplate { group: group.to_owned(), ..template });
        }
    }

    fn take(&mut self, id: usize) {
        self.detach(Node::Template(id));
        self.templates.remove(&id);
    }

    /// Takes a node out of the one that it is in.
    fn detach(&mut self, node: Node) {
        self.roots.retain(|other| *other != node);
        for group in &mut self.groups {
            group.children.retain(|other| *other != node);
        }
    }

    /// `removeRows`: what is to be selected after, the node behind the last template removed.
    pub fn remove(&mut self, nodes: &[Node]) -> Option<Node> {
        let mut next = None;
        for node in nodes {
            match node {
                Node::Group(_) => {
                    self.detach(*node);
                    let mut gone = vec![*node];
                    while let Some(node) = gone.pop() {
                        match node {
                            Node::Group(id) => {
                                let Some(index) = self.groups.iter().position(|group| group.id == id) else { continue };
                                gone.extend(self.groups.remove(index).children);
                            }
                            Node::Template(id) => _ = self.templates.remove(&id),
                        }
                    }
                }
                Node::Template(id) => {
                    let Some(group) = self.groups.iter().find(|group| group.children.contains(node)) else { continue };
                    next = group.children.iter().skip_while(|other| *other != node).nth(1).copied();
                    self.take(*id);
                }
            }
        }
        next
    }

    /// The keys of a group.
    pub fn has_key(&self, group: &str, key: &str) -> bool {
        self.templates.values().any(|template| template.group == group && template.key == key)
    }

    pub fn roots(&self) -> Vec<TreeNode<Node>> {
        self.roots.iter().map(|node| self.tree_node(*node)).collect()
    }

    fn tree_node(&self, id: Node) -> TreeNode<Node> {
        let group = if let Node::Group(id) = id { self.group(id) } else { None };
        let children: Vec<_> = group.map_or(&[][..], |group| &group.children).iter().map(|node| self.tree_node(*node)).collect();
        // A node without children is a leaf (`DefaultTreeModel.isLeaf`).
        TreeNode { id, leaf: children.is_empty(), children }
    }

    /// The node of a template, or of a group with no key (`selectTemplate`).
    pub fn find(&self, group: &str, key: Option<&str>) -> Option<Node> {
        let group = self.groups.iter().find(|other| other.name == group)?;
        let Some(key) = key else { return Some(Node::Group(group.id)) };
        group.templates().find(|id| self.templates[id].key == key).map(Node::Template)
    }

    /// Each template with its number.
    pub fn templates(&self) -> impl Iterator<Item = (usize, &LiveTemplate)> {
        self.templates.iter().map(|(id, template)| (*id, template))
    }

    pub fn problem(&self) -> Option<Problem> {
        for group in &self.groups {
            let mut keys = HashSet::new();
            let name = || group.name.clone();
            for template in group.templates().map(|id| &self.templates[&id]) {
                let key = template.key.clone();
                if key.trim().is_empty() {
                    return Some(Problem::NoKey { group: name() });
                }
                if template.text.trim().is_empty() {
                    return Some(Problem::NoText { key, group: name() });
                }
                if !keys.insert(&template.key) {
                    return Some(Problem::Twice { key, group: name() });
                }
            }
        }
        None
    }

    /// The templates in the order of their groups and keys.
    pub fn applied(&self, expands_with: ExpandKey) -> LiveTemplates {
        let mut all = Vec::new();
        for group in &self.groups {
            let mut templates: Vec<_> = group.templates().map(|id| self.templates[&id].clone()).collect();
            templates.sort_by_cached_key(sort_key);
            all.append(&mut templates);
        }
        LiveTemplates { all, expands_with }
    }

    /// Whether these aren't the templates that there are (`isModified`): the order doesn't count, nor do empty groups.
    pub fn is_modified(&self, templates: &LiveTemplates) -> bool {
        fn sorted<'a>(templates: impl Iterator<Item = &'a LiveTemplate>) -> Vec<&'a LiveTemplate> {
            let mut all: Vec<_> = templates.collect();
            all.sort_by_cached_key(|template| (template.group.to_lowercase(), template.key.to_lowercase(), template.key.clone()));
            all
        }
        let (new, old) = (sorted(self.templates.values()), sorted(templates.all.iter()));
        let names = |all: &[&LiveTemplate]| all.iter().map(|template| template.group.clone()).collect::<BTreeSet<_>>();
        new.len() != old.len() || names(&new) != names(&old) || new.iter().zip(&old).any(|(new, old)| !new.is_same_as(old))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(group: &str, key: &str) -> LiveTemplate {
        LiveTemplate::new(group, key, "text", "")
    }

    fn shown(model: &Model) -> String {
        fn write(model: &Model, nodes: &[Node], text: &mut String) {
            for node in nodes {
                match node {
                    Node::Template(id) => *text += &format!(" {}", model.templates[id].key),
                    Node::Group(id) => {
                        let group = model.group(*id).unwrap();
                        *text += &format!("{}:", group.own_name());
                        write(model, &group.children, text);
                        text.push(';');
                    }
                }
            }
        }
        let mut text = String::new();
        write(model, &model.roots, &mut text);
        text
    }

    fn two_groups() -> (LiveTemplates, Model) {
        let all = vec![template("b", "y"), template("b", "X"), template("A", "one")];
        let templates = LiveTemplates { all, expands_with: ExpandKey::Tab };
        let model = Model::of(&templates);
        (templates, model)
    }

    #[test]
    fn templates_go_in_order() {
        let (templates, mut model) = two_groups();
        assert_eq!(shown(&model), "A: one;b: X y;");
        assert!(!model.is_modified(&templates));
        assert_eq!(model.group_for_new(None), "user");
        assert_eq!(model.group_for_new(model.find("b", Some("y"))), "b");
        let added = model.add(template("b", "xx"));
        assert_eq!(shown(&model), "A: one;b: X xx y;");
        assert!(model.is_modified(&templates));
        model.move_to(&[added], "aa");
        assert_eq!(shown(&model), "A: one;aa: xx;b: X y;");
        assert_eq!(model.remove(&[Node::Template(added)]), None);
        // A group with nothing in it isn't a change.
        assert_eq!(shown(&model), "A: one;aa:;b: X y;");
        assert!(!model.is_modified(&templates));
    }

    #[test]
    fn groups_change() {
        let (templates, mut model) = two_groups();
        let Some(Node::Group(b)) = model.find("b", None) else { panic!() };
        model.rename(b, "0");
        assert_eq!(shown(&model), "A: one;0: X y;");
        assert!(model.is_modified(&templates) && model.has_key("0", "y"));
        let next = model.remove(&[model.find("0", Some("X")).unwrap()]);
        assert_eq!(next, model.find("0", Some("y")));
        model.remove(&[Node::Group(b)]);
        assert_eq!(shown(&model), "A: one;");
        assert_eq!(model.applied(ExpandKey::Tab).all.len(), 1);
    }

    #[test]
    fn groups_go_in_groups() {
        let all = vec![template("Java", "b"), template("Java//two", "x"), template("Java//One", "y")];
        let mut model = Model::of(&LiveTemplates { all, expands_with: ExpandKey::Tab });
        assert_eq!(shown(&model), "Java:One: y;two: x; b;");
        model.add_group("a//b//c");
        assert_eq!(shown(&model), "a:b:c:;;;Java:One: y;two: x; b;");
        assert!(model.is_group("a//b//c") && !model.is_group("a//b"));
        let Some(Node::Group(inner)) = model.find("a//b//c", None) else { panic!() };
        model.rename(inner, "d");
        model.add(template("a//b", "k"));
        assert_eq!(shown(&model), "a:b:d:; k;;Java:One: y;two: x; b;");
        assert!(model.is_group("a//b") && model.is_group("a//b//d"));
        // A template goes by the whole names of the groups.
        model.add(template("Java", "k"));
        assert_eq!(shown(&model), "a:b:d:; k;;Java:One: y;two: x; b k;");
        model.add(template("Java", "a"));
        assert_eq!(shown(&model), "a:b:d:; k;;Java: aOne: y;two: x; b k;");
        model.remove(&[model.find("Java", None).unwrap()]);
        assert_eq!(shown(&model), "a:b:d:; k;;");
        assert_eq!(model.templates.len(), 1);
    }

    #[test]
    fn problems_are_found() {
        let (_, mut model) = two_groups();
        assert_eq!(model.problem(), None);
        let added = model.add(template("A", "one"));
        assert_eq!(model.problem(), Some(Problem::Twice { key: "one".into(), group: "A".into() }));
        model.template_mut(added).unwrap().key = " ".into();
        assert_eq!(model.problem(), Some(Problem::NoKey { group: "A".into() }));
        *model.template_mut(added).unwrap() = LiveTemplate { text: " \n".into(), ..template("A", "two") };
        assert_eq!(model.problem(), Some(Problem::NoText { key: "two".into(), group: "A".into() }));
    }
}
