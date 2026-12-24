// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixTemplateCheckedTreeNode.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixTemplatesCheckboxTree.java

//! The templates as the page has them, until they are applied.

use std::rc::Rc;

use jolt_editor::postfix::{Form, GROUPS, OwnTemplate, PostfixSettings, bundled};
use jolt_ui::tree::TreeNode;

/// A row of the tree: a language, or one of its templates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Node {
    Group(&'static str),
    Template(usize),
}

/// `PostfixTemplateCheckedTreeNode`.
pub(super) struct Template {
    id: usize,
    pub form: Rc<Form>,
    /// As it comes with Jolt, if it does.
    bundled: Option<Rc<Form>>,
    /// The user's change of that, or the whole template.
    pub own: Option<OwnTemplate>,
    is_new: bool,
}

impl Template {
    pub fn is_bundled(&self) -> bool {
        self.bundled.is_some()
    }

    /// Whether its name is in another color: it was changed, or added since the page was opened.
    pub fn stands_out(&self) -> bool {
        self.is_new || self.own.is_some() && self.is_bundled()
    }
}

#[derive(Default)]
pub(super) struct Model {
    groups: Vec<(&'static str, Vec<Template>)>,
    next: usize,
}

impl Model {
    pub fn of(settings: &PostfixSettings) -> Self {
        let mut model = Self::default();
        for (group, _) in GROUPS {
            let own = |id: &str| settings.own.iter().find(|own| own.group == group && own.id == id);
            let bundled = bundled(group);
            let changed = bundled.iter().map(|form| {
                let changed = own(&form.id).and_then(|own| Some((Rc::new(Form::of(own, Some(form))?), own.clone())));
                let (now, own) = changed.unzip();
                (now.unwrap_or_else(|| form.clone()), Some(form.clone()), own)
            });
            let is_added = |own: &&OwnTemplate| own.group == group && bundled.iter().all(|form| form.id != own.id);
            let added = settings.own.iter().filter(is_added);
            let added = added.filter_map(|own| Some((Rc::new(Form::of(own, None)?), None, Some(own.clone()))));
            let mut templates: Vec<_> = changed
                .chain(added)
                .map(|(form, bundled, own)| Template { id: model.new_id(), form, bundled, own, is_new: false })
                .collect();
            templates.sort_by(|a, b| (&a.form.key, &a.form.id).cmp(&(&b.form.key, &b.form.id)));
            model.groups.push((group, templates));
        }
        model
    }

    fn new_id(&mut self) -> usize {
        self.next += 1;
        self.next
    }

    pub fn roots(&self) -> Vec<TreeNode<Node>> {
        let leaves = |templates: &[Template]| templates.iter().map(|template| TreeNode::leaf(Node::Template(template.id))).collect();
        self.groups.iter().map(|(group, templates)| TreeNode::branch(Node::Group(group), leaves(templates))).collect()
    }

    pub fn templates(&self) -> impl Iterator<Item = (&'static str, usize, &Template)> {
        self.groups.iter().flat_map(|(group, templates)| templates.iter().map(move |template| (*group, template.id, template)))
    }

    /// A template, with its group.
    pub fn template(&self, id: usize) -> Option<(&'static str, &Template)> {
        self.templates().find(|(_, other, _)| *other == id).map(|(group, _, template)| (group, template))
    }

    /// The node of the template with a key.
    pub fn find(&self, group: &str, key: &str) -> Option<usize> {
        self.templates().find(|(other, _, template)| *other == group && template.form.key == key).map(|(_, id, _)| id)
    }

    pub fn is_taken(&self, group: &str, id: &str) -> bool {
        self.templates().any(|(other, _, template)| other == group && template.form.id == id)
    }

    /// Adds a template of the user's at the end of its group, or after another.
    pub fn add(&mut self, own: OwnTemplate, after: Option<usize>) -> Option<usize> {
        let id = self.new_id();
        let form = Rc::new(Form::of(&own, None)?);
        let (_, templates) = self.groups.iter_mut().find(|(group, _)| *group == own.group)?;
        let after = after.and_then(|after| templates.iter().position(|template| template.id == after));
        let at = after.map_or(templates.len(), |after| after + 1);
        templates.insert(at, Template { id, form, bundled: None, own: Some(own), is_new: true });
        Some(id)
    }

    /// Changes a template to what the user made of it.
    pub fn change(&mut self, id: usize, own: OwnTemplate) {
        let Some(template) = self.groups.iter_mut().flat_map(|(_, templates)| templates).find(|template| template.id == id) else { return };
        // Its own key again is no change.
        if let Some(bundled) = template.bundled.as_ref().filter(|bundled| bundled.key == own.key) {
            (template.form, template.own) = (bundled.clone(), None);
        } else if let Some(form) = Form::of(&own, template.bundled.as_deref()) {
            (template.form, template.own) = (Rc::new(form), Some(own));
        }
    }

    /// `removeSelectedTemplates`: removes the user's templates, and undoes changes of the others. The node to select
    /// instead of the last one that is gone, if any is (`TreeUtil.IndexTreePathState`).
    pub fn remove(&mut self, ids: &[usize]) -> Option<Node> {
        let mut next = None;
        for id in ids {
            for (group, templates) in &mut self.groups {
                let Some(at) = templates.iter().position(|template| template.id == *id) else { continue };
                let template = &mut templates[at];
                if let Some(bundled) = &template.bundled {
                    (template.form, template.own) = (bundled.clone(), None);
                } else {
                    templates.remove(at);
                    let instead = templates.get(at.min(templates.len().saturating_sub(1)));
                    next = Some(instead.map_or(Node::Group(group), |template| Node::Template(template.id)));
                }
            }
        }
        next
    }

    /// The user's templates and changes, in an order that only depends on them.
    pub fn own(&self) -> Vec<OwnTemplate> {
        let mut own: Vec<_> = self.templates().filter_map(|(.., template)| template.own.clone()).collect();
        own.sort_by(|a, b| (&a.group, &a.id).cmp(&(&b.group, &b.id)));
        own
    }
}

#[cfg(test)]
mod tests {
    use jolt_editor::postfix::{Body, new_id};

    use super::*;

    fn own(group: &str, id: &str, key: &str, text: Option<&str>) -> OwnTemplate {
        let body = text.map(|text| Body { text: text.to_owned(), conditions: Vec::new(), topmost: false });
        OwnTemplate { group: group.to_owned(), id: id.to_owned(), key: key.to_owned(), body }
    }

    #[test]
    fn changes_can_be_undone() {
        let mut model = Model::of(&PostfixSettings::default());
        let id = model.find("java", "else").unwrap();
        model.change(id, own("java", "else", "otherwise", None));
        assert!(model.template(id).unwrap().1.stands_out());
        assert_eq!((model.own().len(), model.find("java", "else"), model.find("java", "otherwise")), (1, None, Some(id)));
        // They are there when the page opens again.
        let settings = PostfixSettings { own: model.own(), ..Default::default() };
        assert_eq!(Model::of(&settings).own(), model.own());
        assert_eq!(model.remove(&[id]), None);
        assert_eq!((model.own().len(), model.find("java", "else")), (0, Some(id)));
        model.change(id, own("java", "else", "else", None));
        assert_eq!(model.own(), []);
    }

    #[test]
    fn templates_are_added_and_removed() {
        let mut model = Model::of(&PostfixSettings::default());
        let after = model.find("rust", "dbg").unwrap();
        let first = model.add(own("rust", "log@userDefined", "log", Some("log!($EXPR$)")), None).unwrap();
        let id = new_id("log", |id| model.is_taken("rust", id));
        assert_eq!(id, "log@userDefined1");
        let second = model.add(own("rust", &id, "log", Some("log2!($EXPR$)")), Some(after)).unwrap();
        let rust: Vec<_> = model.templates().filter(|(group, ..)| *group == "rust").map(|(_, id, _)| id).collect();
        assert_eq!(rust.last(), Some(&first));
        let at = rust.iter().position(|id| *id == after).unwrap();
        assert_eq!(rust[at + 1], second);
        assert_eq!(model.remove(&[second]), Some(Node::Template(rust[at + 2])));
        assert_eq!(model.remove(&[first]), Some(Node::Template(rust[rust.len() - 2])));
        assert_eq!(model.own(), []);
    }
}
