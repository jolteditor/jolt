// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionPluginRegistrar.kt
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionManagerXmlSupport.kt

//! Reads the `<actions>` sections of module descriptors into a registry of actions and groups.
//!
//! Like IntelliJ's deferred registrations, `<add-to-group>` placements are applied after every
//! descriptor is read, so a descriptor may place an action into a group another one declares.

use std::collections::HashMap;

use roxmltree::Node;

use crate::bundle::Bundles;
use crate::group::{Anchor, Child, GroupChildren};
use crate::keymap::Shortcut;

#[derive(Clone, Debug)]
pub enum ActionKind {
    Action,
    Group {
        children: GroupChildren,
        /// Shown as a submenu rather than inline.
        popup: bool,
        /// Leaves out its disabled actions, and those of the groups in it (`ActionUtil.HIDE_DISABLED_CHILDREN`).
        compact: bool,
    },
}

/// An action or group as declared in XML (`ActionStub`/`ActionGroupStub`).
#[derive(Clone, Debug)]
pub struct ActionDef {
    pub id: String,
    /// The name of the plugin that declares it; none for the platform's own.
    pub plugin: Option<String>,
    /// The implementing class in IntelliJ. Groups with a custom class compute children at
    /// runtime, which Jolt cannot do yet.
    pub class: Option<String>,
    pub kind: ActionKind,
    /// Text with its mnemonic marker (`_`), from the message bundle or the `text` attribute.
    pub text: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    /// Texts for particular places (`<override-text place>`, `AnAction.addTextOverride`), with
    /// their mnemonic markers.
    pub text_overrides: Vec<(String, String)>,
}

impl ActionDef {
    pub fn is_group(&self) -> bool {
        matches!(self.kind, ActionKind::Group { .. })
    }

    /// Whether it is a group declared without an id.
    pub fn is_anonymous(&self) -> bool {
        self.id.starts_with(ANONYMOUS_PREFIX)
    }

    /// The text at `place` (`AnAction.applyTextOverride`): its override there, else its text.
    pub fn text_at(&self, place: Option<&str>) -> Option<&str> {
        place.and_then(|place| self.text_overrides.iter().find(|(p, _)| p == place).map(|(_, text)| text.as_str())).or(self.text.as_deref())
    }
}

/// A shortcut an action descriptor adds to a keymap (`<keyboard-shortcut keymap="...">`).
#[derive(Clone, Debug)]
pub struct KeymapOperation {
    pub keymap: String,
    pub action_id: String,
    pub shortcut: Option<Shortcut>,
    pub remove: bool,
    pub replace_all: bool,
}

struct Placement {
    child: Child,
    group_id: String,
    anchor: Anchor,
}

/// The ids given to groups declared without one.
const ANONYMOUS_PREFIX: &str = "<anonymous-group-";

const DEFAULT_BUNDLE: &str = "messages.ActionsBundle";

/// Group classes that behave like a plain `DefaultActionGroup` for building menus.
const DEFAULT_GROUP_CLASSES: &[&str] = &[
    "com.intellij.openapi.actionSystem.DefaultActionGroup",
    "com.intellij.openapi.actionSystem.DefaultCompactActionGroup",
    "com.intellij.ide.actions.NonEmptyActionGroup",
    "com.intellij.ide.actions.NonTrivialActionGroup",
    "com.intellij.ide.actions.SmartPopupActionGroup",
];

#[derive(Default)]
pub struct ActionRegistry {
    actions: HashMap<String, ActionDef>,
    /// The actions' places in the order they were first registered in.
    order: HashMap<String, usize>,
    placements: Vec<Placement>,
    pub keymap_operations: Vec<KeymapOperation>,
    /// Actions that take another's shortcuts (`use-shortcut-of`, `KeymapManagerEx.bindShortcuts`):
    /// the action and the one whose shortcuts it uses.
    pub shortcut_bindings: Vec<(String, String)>,
    anonymous_groups: usize,
    /// The plugin of the descriptor being read.
    plugin: Option<String>,
}

impl ActionRegistry {
    pub fn get(&self, id: &str) -> Option<&ActionDef> {
        self.actions.get(id)
    }

    /// Gives action `id` the text its constructor does, unless its descriptor has one.
    pub fn name(&mut self, id: &str, text: String) {
        if let Some(action) = self.actions.get_mut(id) {
            action.text.get_or_insert(text);
        }
    }

    /// `ActionManagerImpl.registrationOrderComparator`. Ids no action has come last:
    /// they are of modules Jolt doesn't bundle, which IntelliJ registers after its core ones.
    pub fn sort_in_registration_order(&self, ids: &mut [&str]) {
        ids.sort_by_key(|id| (self.order.get(*id).copied().unwrap_or(usize::MAX), *id));
    }

    /// Whether the group leaves out its disabled actions.
    pub fn is_compact(&self, id: &str) -> bool {
        matches!(self.get(id).map(|def| &def.kind), Some(ActionKind::Group { compact: true, .. }))
    }

    /// Every action and group, in no order.
    pub fn actions(&self) -> impl Iterator<Item = &ActionDef> {
        self.actions.values()
    }

    pub fn len(&self) -> usize {
        self.actions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.actions.is_empty()
    }

    /// Reads the `<actions>` sections of one module descriptor (`registerPluginActions`), of the
    /// plugin named `plugin` unless it is the platform's.
    pub fn load_descriptor(&mut self, xml: &str, plugin: Option<&str>, bundles: &Bundles) -> Result<(), roxmltree::Error> {
        self.plugin = plugin.map(str::to_owned);
        let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
        let document = roxmltree::Document::parse_with_options(xml, options)?;
        let root = document.root_element();
        let module_bundle = root.children().find(|node| node.has_tag_name("resource-bundle")).and_then(|node| node.text()).map(str::trim);
        for actions in root.descendants().filter(|node| node.has_tag_name("actions")) {
            let bundle = actions.attribute("resource-bundle").or(module_bundle).unwrap_or(DEFAULT_BUNDLE);
            let context = Context { bundles, bundle };
            for element in actions.children().filter(Node::is_element) {
                match element.tag_name().name() {
                    "action" => {
                        self.process_action(element, &context);
                    }
                    "group" => {
                        self.process_group(element, &context);
                    }
                    "reference" => self.process_reference(element),
                    "separator" => self.process_separator(element, None, &context),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Applies the `<add-to-group>` placements of every loaded descriptor, in order.
    pub fn apply_placements(&mut self) {
        for placement in std::mem::take(&mut self.placements) {
            match self.actions.get_mut(&placement.group_id).map(|def| &mut def.kind) {
                Some(ActionKind::Group { children, .. }) => children.add(placement.child, placement.anchor),
                Some(ActionKind::Action) => log::debug!("{} is not a group", placement.group_id),
                None => log::debug!("group {} isn't registered", placement.group_id),
            }
        }
    }

    /// Registers `def`. A second registration of an id is ignored unless it `overrides` the first;
    /// with `keep-content` an overriding group keeps the children, popup flag and text it replaces.
    fn register(&mut self, mut def: ActionDef, element: Node) -> bool {
        let overrides = element.attribute("overrides") == Some("true");
        let place = self.order.len();
        self.order.entry(def.id.clone()).or_insert(place);
        let Some(existing) = self.actions.get(&def.id) else {
            self.actions.insert(def.id.clone(), def);
            return true;
        };
        if !overrides {
            log::debug!("action with id {} is already registered", def.id);
            return false;
        }
        if element.attribute("keep-content") == Some("true") {
            if let (
                ActionKind::Group { children: old, popup: old_popup, compact: old_compact },
                ActionKind::Group { children, popup, compact },
            ) = (&existing.kind, &mut def.kind)
            {
                *children = old.clone();
                if element.attribute("popup").is_none() {
                    *popup = *old_popup;
                }
                if element.attribute("compact").is_none() {
                    *compact = *old_compact;
                }
            }
            if def.text.is_none() {
                def.text = existing.text.clone();
            }
        }
        self.actions.insert(def.id.clone(), def);
        true
    }

    fn process_action(&mut self, element: Node, context: &Context) -> Option<String> {
        if element.attribute("internal") == Some("true") {
            return None;
        }
        let class = element.attribute("class").map(str::to_owned);
        let id = element
            .attribute("id")
            .map(str::to_owned)
            .or_else(|| class.as_deref().map(|c| c.rsplit('.').next().unwrap_or(c).to_owned()))?;
        let def = ActionDef {
            id: id.clone(),
            plugin: self.plugin.clone(),
            class,
            kind: ActionKind::Action,
            text: context.text("action", &id, element.attribute("text")),
            description: context.description("action", &id, element.attribute("description")),
            icon: element.attribute("icon").map(str::to_owned),
            text_overrides: context.text_overrides("action", &id, element),
        };
        if !self.register(def, element) {
            return Some(id);
        }
        if let Some(source) = element.attribute("use-shortcut-of") {
            self.shortcut_bindings.push((id.clone(), source.to_owned()));
        }
        for child in element.children().filter(Node::is_element) {
            match child.tag_name().name() {
                "add-to-group" => self.process_add_to_group(Child::Action(id.clone()), child),
                "keyboard-shortcut" => self.process_keyboard_shortcut(&id, child),
                _ => {}
            }
        }
        Some(id)
    }

    fn process_group(&mut self, element: Node, context: &Context) -> Option<String> {
        if element.attribute("internal") == Some("true") {
            return None;
        }
        let class = element.attribute("class").map(str::to_owned);
        let id = match element.attribute("id") {
            Some(id) => id.to_owned(),
            None => {
                self.anonymous_groups += 1;
                format!("{ANONYMOUS_PREFIX}{}>", self.anonymous_groups)
            }
        };
        let popup = element.attribute("popup") == Some("true");
        let compact = element.attribute("compact") == Some("true");
        let def = ActionDef {
            id: id.clone(),
            plugin: self.plugin.clone(),
            class: class.filter(|c| !DEFAULT_GROUP_CLASSES.contains(&c.as_str())),
            kind: ActionKind::Group { children: GroupChildren::default(), popup, compact },
            text: context.text("group", &id, element.attribute("text")),
            description: context.description("group", &id, element.attribute("description")),
            icon: element.attribute("icon").map(str::to_owned),
            text_overrides: context.text_overrides("group", &id, element),
        };
        if !self.register(def, element) {
            return Some(id);
        }

        for child in element.children().filter(Node::is_element) {
            let added = match child.tag_name().name() {
                "action" => self.process_action(child, context).map(Child::Action),
                "group" => self.process_group(child, context).map(Child::Action),
                "reference" => {
                    let referenced = child.attribute("ref").or_else(|| child.attribute("id"));
                    self.process_reference(child);
                    referenced.map(|r| Child::Action(r.to_owned()))
                }
                "separator" => {
                    self.process_separator(child, Some(&id), context);
                    None
                }
                "add-to-group" => {
                    self.process_add_to_group(Child::Action(id.clone()), child);
                    None
                }
                _ => None,
            };
            if let Some(added) = added {
                self.add_child(&id, added, Anchor::Last);
            }
        }
        Some(id)
    }

    fn add_child(&mut self, group_id: &str, child: Child, anchor: Anchor) {
        if let Some(ActionKind::Group { children, .. }) = self.actions.get_mut(group_id).map(|def| &mut def.kind) {
            children.add(child, anchor);
        }
    }

    /// `<reference ref="...">`: its `<add-to-group>` children place the referenced action.
    fn process_reference(&mut self, element: Node) {
        let Some(id) = element.attribute("ref").or_else(|| element.attribute("id")) else { return };
        for child in element.children().filter(|node| node.has_tag_name("add-to-group")) {
            self.process_add_to_group(Child::Action(id.to_owned()), child);
        }
    }

    /// A separator inside a group, or with `<add-to-group>` children placing it elsewhere.
    fn process_separator(&mut self, element: Node, group_id: Option<&str>, context: &Context) {
        // The run toolbar's texts of its own tell how wide a separator is ("type.large").
        let text = element.attribute("text").filter(|text| !text.starts_with("type."));
        let text = text.or_else(|| context.bundles.get(context.bundle, element.attribute("key")?)).map(str::to_owned);
        if let Some(group_id) = group_id {
            self.add_child(group_id, Child::Separator(text.clone()), Anchor::Last);
        }
        for child in element.children().filter(|node| node.has_tag_name("add-to-group")) {
            self.process_add_to_group(Child::Separator(text.clone()), child);
        }
    }

    /// Records an `<add-to-group group-id anchor relative-to-action>` placement (`addToGroupByXmlElement`).
    fn process_add_to_group(&mut self, child: Child, element: Node) {
        let Some(group_id) = element.attribute("group-id").filter(|id| !id.is_empty()) else { return };
        let relative = element.attribute("relative-to-action").map(str::to_owned);
        let anchor = match (element.attribute("anchor").map(str::to_lowercase).as_deref(), relative) {
            (None | Some("last"), _) => Anchor::Last,
            (Some("first"), _) => Anchor::First,
            (Some("before"), Some(relative)) => Anchor::Before(relative),
            (Some("after"), Some(relative)) => Anchor::After(relative),
            (anchor, _) => {
                log::debug!("invalid anchor {anchor:?} for group {group_id}");
                return;
            }
        };
        self.placements.push(Placement { child, group_id: group_id.to_owned(), anchor });
    }

    fn process_keyboard_shortcut(&mut self, action_id: &str, element: Node) {
        let Some(keymap) = element.attribute("keymap") else { return };
        let shortcut = element.attribute("first-keystroke").and_then(|first| Shortcut::parse(first, element.attribute("second-keystroke")));
        self.keymap_operations.push(KeymapOperation {
            keymap: keymap.to_owned(),
            action_id: action_id.to_owned(),
            shortcut,
            remove: element.attribute("remove") == Some("true"),
            replace_all: element.attribute("replace-all") == Some("true"),
        });
    }
}

struct Context<'a> {
    bundles: &'a Bundles,
    bundle: &'a str,
}

impl Context<'_> {
    /// `computeActionText`: `<type>.<id>.text` from the bundle, else the `text` attribute.
    fn text(&self, element_type: &str, id: &str, text: Option<&str>) -> Option<String> {
        self.bundles.get(self.bundle, &format!("{element_type}.{id}.text")).or(text).filter(|text| !text.is_empty()).map(str::to_owned)
    }

    /// `processOverrideTextNode` for each `<override-text>` child: its `text`, else
    /// `<type>.<id>.<place>.text` from the bundle; `use-text-of-place` copies an override read
    /// before it (`copyActionTextOverride`).
    fn text_overrides(&self, element_type: &str, id: &str, element: Node) -> Vec<(String, String)> {
        let mut overrides: Vec<(String, String)> = Vec::new();
        for child in element.children().filter(|node| node.has_tag_name("override-text")) {
            let Some(place) = child.attribute("place") else { continue };
            let text = match child.attribute("use-text-of-place") {
                Some(from) => overrides.iter().find(|(p, _)| p == from).map(|(_, text)| text.clone()),
                None => child
                    .attribute("text")
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned)
                    .or_else(|| self.bundles.get(self.bundle, &format!("{element_type}.{id}.{place}.text")).map(str::to_owned)),
            };
            if let Some(text) = text {
                overrides.push((place.to_owned(), text));
            }
        }
        overrides
    }

    fn description(&self, element_type: &str, id: &str, description: Option<&str>) -> Option<String> {
        self.bundles
            .get(self.bundle, &format!("{element_type}.{id}.description"))
            .or(description)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    }
}
