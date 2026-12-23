// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/lang-impl/src/com/intellij/codeInsight/template/impl/LiveTemplateSettingsEditor.java.

//! Where a template applies: the text that says it, and the tree of contexts to choose from.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement,
    Pixels, Render, SharedString, Size, Styled, Window, div, px, size,
};
use jolt_editor::live_templates::{ContextType, EVERYWHERE, LiveTemplate, context_types};
use jolt_ui::ActiveTheme;
use jolt_ui::checkbox_tree::{CheckPolicy, CheckboxTree, NodesChanged};
use jolt_ui::java2d::RectOutline;
use jolt_ui::tree::TreeNode;
use jolt_ui::window_mouse::{WindowMouse, resize_zones};

use crate::text::message;

const BUNDLE: &str = "messages.CodeInsightBundle";
/// The room the tree has besides its size, and the greatest height (`createPopupContextPanel`).
const ROOM: (f32, f32) = (30., 10.);
const MAX_HEIGHT: f32 = 500.;
/// How much of the text shows (`StringUtil.first`).
const MAX_TEXT: usize = 100;

/// A node of the tree. A context with others in it stands for them all, and has another node for what is in none of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Node {
    All(&'static str),
    One(&'static str),
}

pub(super) type Tree = Entity<CheckboxTree<Node>>;

fn inheritors(id: Option<&str>) -> Vec<&'static ContextType> {
    let mut found: Vec<_> = context_types().iter().filter(|context| context.base == id).collect();
    found.sort_by_key(|context| context.name.to_lowercase());
    found
}

fn node_of(context: &ContextType) -> TreeNode<Node> {
    let children = inheritors(Some(context.id));
    if children.is_empty() {
        return TreeNode::leaf(Node::One(context.id));
    }
    let mut children: Vec<_> = children.into_iter().map(node_of).collect();
    children.push(TreeNode::leaf(Node::One(context.id)));
    TreeNode::branch(Node::All(context.id), children)
}

fn name_of(node: &Node) -> SharedString {
    let (Node::All(id) | Node::One(id)) = node;
    let is_other = matches!(node, Node::One(_)) && context_types().iter().any(|context| context.base == Some(id));
    let name = context_types().iter().find(|context| context.id == *id).map_or("", |context| context.name);
    if is_other { "Other".into() } else { name.into() }
}

/// Turns a context on or off. Those in it that were as it was stay so.
pub(super) fn set(template: &mut LiveTemplate, id: &str, enabled: bool) {
    template.set_enabled(id, enabled);
    for inheritor in inheritors(Some(id)) {
        if !template.contexts.contains_key(inheritor.id) {
            template.set_enabled(inheritor.id, !enabled);
        }
    }
}

/// The contexts that a template applies in.
pub(super) fn applicable(template: &LiveTemplate) -> Vec<&'static ContextType> {
    context_types().iter().filter(|context| template.is_enabled(context.id)).collect()
}

/// `Introspector.decapitalize`: an abbreviation stays.
fn decapitalized(name: &str) -> String {
    let mut chars = name.chars();
    if name.chars().take(2).filter(|char| char.is_uppercase()).count() == 2 {
        return name.to_owned();
    }
    chars.next().map(|first| first.to_lowercase().chain(chars).collect()).unwrap_or_default()
}

/// What the label says, or none if the template applies nowhere.
pub(super) fn description(template: &LiveTemplate, cx: &mut App) -> Option<SharedString> {
    let list = listed(template);
    if list.is_empty() {
        return None;
    }
    let text = message(BUNDLE, "dialog.edit.template.applicable.in.contexts", cx).replace("{0}", &list) + ". ";
    let is_long = text.chars().count() > MAX_TEXT;
    let shown: String = text.chars().take(MAX_TEXT).collect();
    Some(if is_long { shown + "..." } else { shown }.into())
}

fn listed(template: &LiveTemplate) -> String {
    let (mut text, mut last) = (String::new(), String::new());
    for context in applicable(template) {
        let base = context.base.filter(|base| *base != EVERYWHERE);
        let base = base.and_then(|base| context_types().iter().find(|context| context.id == base));
        let (prefix, name) = match base {
            Some(base) => (format!("{}: ", base.name), decapitalized(context.name)),
            None if context.id == EVERYWHERE => (String::new(), "Other".to_owned()),
            None => (String::new(), context.name.to_owned()),
        };
        if !text.is_empty() {
            text += if prefix == last { ", " } else { "; " };
        }
        if prefix != last {
            text += &prefix;
            last = prefix;
        }
        text += &name;
    }
    text
}

/// The tree for a template's contexts; `changed` is told of each it turns on or off.
pub(super) fn tree(template: &LiveTemplate, changed: impl Fn(&'static str, bool, &mut App) + 'static, cx: &mut App) -> Tree {
    let roots: Vec<_> = inheritors(None).into_iter().map(node_of).collect();
    let policy = CheckPolicy { check_children: true, uncheck_children: true, check_parents: false, uncheck_parents: true };
    let tree = cx.new(|cx| {
        let mut tree = CheckboxTree::new(roots.clone(), policy, name_of, cx);
        for context in context_types() {
            let enabled = template.is_enabled(context.id);
            tree.set_checked(Node::All(context.id), enabled, cx);
            tree.set_checked(Node::One(context.id), enabled, cx);
        }
        let rows = tree.tree().clone();
        rows.update(cx, |rows, cx| {
            // `TreeUtil.expand(checkboxTree, 2)`, and what the checked ones are in.
            rows.expand_all_of(roots.iter().map(|root| root.id), cx);
            let bases = applicable(template).into_iter().filter_map(|context| context.base);
            let own = applicable(template).into_iter().map(|context| context.id);
            let own = own.filter(|id| !inheritors(Some(id)).is_empty());
            rows.expand_all_of(bases.chain(own).map(Node::All), cx);
        });
        tree
    });
    let on_change = move |_: Tree, event: &NodesChanged<Node>, cx: &mut App| {
        for (node, checked) in &event.0 {
            if let Node::One(id) = node {
                changed(id, *checked, cx);
            }
        }
    };
    cx.subscribe(&tree, on_change).detach();
    tree
}

/// The panel's preferred size around a tree.
pub(super) fn preferred_size(tree: &Tree, window: &Window, cx: &App) -> Size<f32> {
    let tree = tree.read(cx).preferred_size(window, cx);
    size(tree.width + ROOM.0, (tree.height + ROOM.1).min(MAX_HEIGHT))
}

/// The tree in a scroll pane's border (`DarculaScrollPaneBorder`: `JBColor.border()` in a `drawRect`
/// with the default stroke).
fn scroll_pane(tree: &Tree, window: &Window, cx: &App) -> gpui::Div {
    let border = cx.theme().color_or("Borders.color", 0x2B2D30);
    div()
        .relative()
        .size_full()
        .child(div().size_full().p(px(1.)).child(tree.clone()))
        .children(RectOutline::new(window.scale_factor()).elements(border))
}

/// The tree alone, as a dialog's content.
pub(super) struct ContextsPanel(pub Tree);

impl Render for ContextsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        scroll_pane(&self.0, window, cx)
    }
}

pub(super) enum PopupEvent {
    Closed,
}

/// The popup with the tree.
pub(super) struct ContextsPopup {
    tree: Tree,
    mouse: Entity<WindowMouse>,
    /// The size it has now.
    pub size: Rc<RefCell<Option<Size<Pixels>>>>,
}

impl EventEmitter<PopupEvent> for ContextsPopup {}

impl Focusable for ContextsPopup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.read(cx).tree().focus_handle(cx)
    }
}

impl ContextsPopup {
    pub fn new(tree: Tree, size: Rc<RefCell<Option<Size<Pixels>>>>, cx: &mut Context<Self>) -> Self {
        Self { tree, mouse: cx.new(|_| WindowMouse::default()), size }
    }
}

impl Render for ContextsPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.size.replace(Some(window.viewport_size()));
        let theme = cx.theme();
        let border = jolt_ui::popup_window::default_content_border(cx);
        let content = div()
            .relative()
            .size_full()
            .bg(theme.color_or("Tree.background", 0x191A1C))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .child(scroll_pane(&self.tree, window, cx))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !this.tree.read(cx).tree().read(cx).is_searching() {
                    cx.emit(PopupEvent::Closed);
                    cx.stop_propagation();
                }
            }));
        jolt_ui::popup_window::bordered(border, content).relative().child(resize_zones(&self.mouse, size(px(0.), px(0.)).map(f32::from)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contexts_are_listed() {
        let mut template = LiveTemplate::new("", "", "", "");
        assert_eq!(listed(&template), "");
        set(&mut template, "JAVA_STATEMENT", true);
        set(&mut template, "JAVA_COMMENT", true);
        assert_eq!(listed(&template), "Java: statement, comment");
        set(&mut template, "HTML", true);
        assert_eq!(listed(&template), "Java: statement, comment; HTML");
        set(&mut template, "HTML_TEXT", true);
        set(&mut template, EVERYWHERE, true);
        assert_eq!(listed(&template), "Java: statement, comment; HTML; HTML: HTML Text; Other");
    }

    #[test]
    fn parts_keep_what_they_had() {
        let mut template = LiveTemplate::new("", "", "", "");
        template.set_enabled("HTML", true);
        assert!(template.is_enabled("HTML_TEXT"));
        set(&mut template, "HTML", false);
        assert!(template.is_enabled("HTML_TEXT") && !template.is_enabled("HTML"));
    }

    #[test]
    fn the_tree_has_every_context() {
        fn leaves(node: &TreeNode<Node>) -> usize {
            if node.children.is_empty() { 1 } else { node.children.iter().map(leaves).sum() }
        }
        let roots: Vec<_> = inheritors(None).into_iter().map(node_of).collect();
        assert_eq!(roots.len(), 1);
        assert_eq!(leaves(&roots[0]), context_types().len());
        assert_eq!(name_of(&roots[0].children.last().unwrap().id), "Other");
        assert_eq!(name_of(&Node::One("HTML_TEXT")), "HTML Text");
    }
}
