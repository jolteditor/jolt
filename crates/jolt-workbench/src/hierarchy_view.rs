// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/hierarchy/HierarchyBrowserBase.java
// - platform/lang-impl/src/com/intellij/ide/hierarchy/HierarchyBrowserBaseEx.java
// - platform/lang-impl/src/com/intellij/ide/hierarchy/HierarchyBrowserManager.java
// - platform/lang-impl/src/com/intellij/ide/hierarchy/CallHierarchyBrowserBase.java
// - platform/lang-impl/src/com/intellij/ide/hierarchy/TypeHierarchyBrowserBase.java
// - platform/lang-impl/src/com/intellij/ide/hierarchy/actions/BrowseHierarchyActionBase.java
// - platform/lsp-impl/src/impl/features/hierarchy/LspAbstractHierarchyTreeStructure.kt
// - platform/lsp-impl/src/impl/features/hierarchy/LspHierarchyNodeDescriptor.kt
// - platform/lsp-impl/src/impl/features/hierarchy/call/LspCallHierarchyBrowser.kt
// - platform/lsp-impl/src/impl/features/hierarchy/type/LspTypeHierarchyBrowser.kt
// - java/java-impl/src/com/intellij/ide/hierarchy/call/CallHierarchyNodeDescriptor.java

//! The Hierarchy tool window: what calls a function and what it calls, and the types above and below a type.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Point, Render, SharedString, Styled as _, Task, WeakEntity, Window, div,
};
use jolt_lsp::types::Position;
use jolt_lsp::{Client, HierarchyItem, Relation, Target};
use jolt_settings::ProjectProperties;
use jolt_ui::ActionButton;
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts};
use jolt_ui::tree::{CellState, Tree, TreeEvent, TreeLayout, TreeNode, TreeRow};
use jolt_ui::{ActiveTheme as _, PerformAction, current_theme};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::contents::{Content, ContentManager, Contents};

/// `HierarchyBrowserManager.State`, for the project.
const AUTOSCROLL_TO_SOURCE: &str = "HierarchyBrowserManager.AutoscrollToSource";
const SORT_ALPHABETICALLY: &str = "HierarchyBrowserManager.SortAlphabetically";
/// `SimpleToolWindowPanel`'s layout gap under a horizontal toolbar.
const TOOLBAR_GAP: Pixels = gpui::px(1.);
/// How many items Expand All asks for at most: a hierarchy of calls has no end of its own.
const EXPANDED_AT_MOST: usize = 1000;

fn message(key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message("messages.IdeBundle", key, args, cx).unwrap_or_default()
}

/// The two views of a hierarchy, in the toolbar's order.
fn relations(types: bool) -> [Relation; 2] {
    if types { [Relation::Supertypes, Relation::Subtypes] } else { [Relation::Callers, Relation::Callees] }
}

/// What a hierarchy is of.
#[derive(Clone)]
pub(crate) struct Base {
    pub client: Client,
    pub types: bool,
    pub path: MachinePathBuf,
    pub position: Position,
    pub name: String,
}

/// What stays the same of an item when the hierarchy is asked for again: it and those it is under, from the top.
type Key = Vec<(MachinePathBuf, String)>;

struct Node {
    item: HierarchyItem,
    parent: Option<usize>,
    /// Those under it, once the server has said.
    children: Option<Vec<usize>>,
}

impl Node {
    /// `LspHierarchyNodeDescriptor.update`'s second part.
    fn detail(&self) -> Option<String> {
        let detail = self.item.detail.as_ref().filter(|detail| !detail.trim().is_empty())?;
        // One line, whatever the server sends.
        Some(format!(" : {}", detail.split_whitespace().collect::<Vec<_>>().join(" ")))
    }

    fn text(&self) -> String {
        format!("{}{}", self.item.name, self.detail().unwrap_or_default())
    }

    fn cell(&self, row_height: f32, cx: &App) -> ColoredCell {
        let theme = cx.theme();
        // `UsageTreeColors.NUMBER_OF_USAGES_ATTRIBUTES`.
        let gray = theme.color_or("Component.infoForeground", 0x868A91);
        // `CallHierarchyNodeDescriptor.update`: the calls of a caller in one row.
        let calls = Some(self.item.calls.len()).filter(|count| *count > 1);
        let calls = calls.map(|count| message("node.call.hierarchy.N.usages", &[&count.to_string()], cx));
        ColoredCell::new(row_height)
            .icon(crate::search_everywhere::symbol_icon(self.item.kind))
            .append(Fragment::new(self.item.name.clone(), current_theme::tree::foreground(theme)))
            .append_all(self.detail().map(|detail| Fragment::new(detail, gray)))
            .append_all(calls.map(|calls| Fragment::new(calls, gray)))
    }
}

#[derive(Default)]
struct Nodes(Vec<Node>);

impl Nodes {
    fn add(&mut self, items: Vec<HierarchyItem>, parent: Option<usize>) -> Vec<usize> {
        let first = self.0.len();
        self.0.extend(items.into_iter().map(|item| Node { item, parent, children: None }));
        let added: Vec<_> = (first..self.0.len()).collect();
        if let Some(parent) = parent {
            self.0[parent].children = Some(added.clone());
        }
        added
    }

    fn ancestors(&self, id: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.0[id].parent, |&id| self.0[id].parent)
    }

    /// Whether an item is under itself, as with recursive functions.
    fn recurs(&self, id: usize) -> bool {
        let item = &self.0[id].item;
        self.ancestors(id).any(|above| {
            let above = &self.0[above].item;
            above.path == item.path && above.range == item.range
        })
    }

    fn key(&self, id: usize) -> Key {
        let part = |id: usize| (self.0[id].item.path.clone(), self.0[id].item.name.clone());
        let mut key: Key = std::iter::once(id).chain(self.ancestors(id)).map(part).collect();
        key.reverse();
        key
    }

    /// `AlphaComparator` or the server's order.
    fn tree(&self, ids: &[usize], sorted: bool) -> Vec<TreeNode<usize>> {
        let mut ids = ids.to_vec();
        if sorted {
            ids.sort_by_cached_key(|&id| Natural(self.0[id].text()));
        }
        let node = |id: usize| match self.0[id].children.as_deref() {
            Some([]) => TreeNode::leaf(id),
            Some(children) => TreeNode::branch(id, self.tree(children, sorted)),
            // `LeafState.ASYNC`: what is under it is asked for when it expands.
            None => TreeNode::branch(id, Vec::new()),
        };
        ids.into_iter().map(node).collect()
    }

    /// Every node that is known, each before those under it.
    fn in_order(nodes: &[TreeNode<usize>], order: &mut Vec<usize>) {
        for node in nodes {
            order.push(node.id);
            Self::in_order(&node.children, order);
        }
    }
}

#[derive(PartialEq, Eq)]
struct Natural(String);

impl Ord for Natural {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        jolt_ui::strings::natural_compare(&self.0, &other.0)
    }
}

impl PartialOrd for Natural {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// One of the views of a hierarchy, asked for when it is first shown (`HierarchyBrowserBaseEx.Sheet`).
struct Sheet {
    relation: Relation,
    tree: Entity<Tree<usize>>,
    nodes: Rc<RefCell<Nodes>>,
    root: Option<Task<()>>,
    asked: HashMap<usize, Task<()>>,
    /// What was expanded and selected before a refresh.
    restored: (HashSet<Key>, HashSet<Key>),
    /// How many more items Expand All may ask for.
    expanding: usize,
}

pub(crate) enum HierarchyEvent {
    Open {
        target: Target,
        focus: bool,
    },
    ContextMenu(Point<Pixels>),
    /// Its tab has another title.
    TitleChanged,
    /// Close its tab.
    Close,
    TogglePinned,
    /// Another hierarchy, of one of the items here.
    Browse(Base, Relation),
}

pub(crate) struct HierarchyView {
    root: MachinePathBuf,
    base: Base,
    manager: WeakEntity<HierarchyViews>,
    sheets: [Sheet; 2],
    shown: usize,
}

impl EventEmitter<HierarchyEvent> for HierarchyView {}

impl HierarchyView {
    fn new(
        root: MachinePathBuf,
        base: Base,
        relation: Relation,
        manager: WeakEntity<HierarchyViews>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let relations = relations(base.types);
        let sheets = relations.map(|relation| Self::sheet(relation, window, cx));
        let shown = relations.iter().position(|other| *other == relation).unwrap_or(0);
        let mut this = Self { root, base, manager, sheets, shown };
        this.ask_root(cx);
        this
    }

    /// `createTree`, `configureTree`.
    fn sheet(relation: Relation, window: &mut Window, cx: &mut Context<Self>) -> Sheet {
        let nodes: Rc<RefCell<Nodes>> = Rc::default();
        let tree = cx.new(|cx| {
            let (rows, widths, texts) = (nodes.clone(), nodes.clone(), nodes.clone());
            let renderer = move |row: &TreeRow<usize>, state: CellState, _: &mut Window, cx: &mut App| {
                let nodes = rows.borrow();
                let Some(node) = nodes.0.get(row.id) else { return jolt_ui::tree::paint_nothing() };
                let cell = node.cell(state.row_height, cx);
                jolt_ui::tree::paint_element(jolt_ui::speed_search::highlight(cell, 1, state.speed_search.as_deref()))
            };
            let mut tree = Tree::new(TreeLayout::from_theme(cx), renderer, cx);
            tree.set_multiple_selection(true);
            tree.set_cell_width(move |row, window, cx| {
                widths.borrow().0.get(row.id).map_or(0., |node| node.cell(0., cx).preferred_width(window, cx))
            });
            tree.set_search_text(move |id| texts.borrow().0.get(*id).map(Node::text).unwrap_or_default());
            // `setToggleClickCount(-1)`: a double click goes to the source.
            tree.set_actionable_branches(|_| true);
            tree.set_empty_text(ActionTexts::message("messages.UIBundle", "message.nothingToShow", &[], cx), cx);
            tree
        });
        cx.subscribe(&tree, move |this, _, event: &TreeEvent<usize>, cx| match event {
            TreeEvent::Activated(id) => this.open(*id, true, cx),
            TreeEvent::ExpansionChanged(id) => this.ask_under(relation, *id, cx),
            TreeEvent::ContextMenu { position, .. } => cx.emit(HierarchyEvent::ContextMenu(*position)),
            _ => {}
        })
        .detach();
        let has_source = |this: &Self, id: &usize, _: &App| this.target(*id).is_some();
        crate::edit_source::on_enter(&tree, has_source, |this, id, focus, cx| this.open(*id, focus, cx), cx);
        jolt_ui::tree::auto_scroll_to_source(&tree, |this: &Self, _| this.is_on(AUTOSCROLL_TO_SOURCE), Self::scroll_to_source, window, cx);
        Sheet { relation, tree, nodes, root: None, asked: HashMap::new(), restored: Default::default(), expanding: 0 }
    }

    fn is_on(&self, setting: &str) -> bool {
        ProjectProperties::get(&self.root, setting).and_then(|on| on.as_bool()).unwrap_or(false)
    }

    pub fn relation(&self) -> Relation {
        self.sheets[self.shown].relation
    }

    pub fn tree(&self) -> &Entity<Tree<usize>> {
        &self.sheets[self.shown].tree
    }

    /// `getContentDisplayName`.
    fn title(&self, cx: &App) -> SharedString {
        let key = match self.relation() {
            Relation::Callers => "title.hierarchy.callers.of",
            Relation::Callees => "title.hierarchy.callees.of",
            Relation::Supertypes => "title.hierarchy.supertypes",
            Relation::Subtypes => "title.hierarchy.subtypes",
        };
        message(key, &[&self.base.name], cx)
    }

    fn sheet_of(&mut self, relation: Relation) -> &mut Sheet {
        let index = self.sheets.iter().position(|sheet| sheet.relation == relation).unwrap_or(0);
        &mut self.sheets[index]
    }

    /// `changeView`.
    fn show(&mut self, relation: Relation, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = self.sheets.iter().position(|sheet| sheet.relation == relation).unwrap_or(0);
        if self.sheets[self.shown].root.is_none() {
            self.ask_root(cx);
        }
        self.focus_handle(cx).focus(window, cx);
        cx.emit(HierarchyEvent::TitleChanged);
        cx.notify();
    }

    /// `buildVisibleRoot`: the item at the base, which is selected and expanded.
    fn ask_root(&mut self, cx: &mut Context<Self>) {
        let relation = self.relation();
        let asked = self.base.client.hierarchy_root(self.base.types, &self.base.path, self.base.position);
        let task = cx.spawn(async move |this, cx| {
            let Some(asked) = asked else { return };
            let Some(item) = asked.await else { return };
            this.update(cx, |this, cx| {
                if this.base.name != item.name {
                    this.base.name = item.name.clone();
                    cx.emit(HierarchyEvent::TitleChanged);
                }
                let sheet = this.sheet_of(relation);
                let root = sheet.nodes.borrow_mut().add(vec![item], None)[0];
                sheet.tree.clone().update(cx, |tree, cx| tree.select(Some(root), cx));
                this.added(relation, vec![root], cx);
                this.expand(relation, root, cx);
            })
            .ok();
        });
        self.sheets[self.shown].root = Some(task);
    }

    /// Asks for what is under an item once it is expanded (`buildChildren`).
    fn ask_under(&mut self, relation: Relation, id: usize, cx: &mut Context<Self>) {
        let client = self.base.client.clone();
        let sheet = self.sheet_of(relation);
        let nodes = sheet.nodes.borrow();
        let Some(node) = nodes.0.get(id).filter(|node| node.children.is_none()) else { return };
        if !sheet.tree.read(cx).is_expanded(&id) || sheet.asked.contains_key(&id) {
            return;
        }
        let asked = client.hierarchy_under(relation, &node.item);
        drop(nodes);
        let task = cx.spawn(async move |this, cx| {
            let items = asked.await;
            this.update(cx, |this, cx| {
                let sheet = this.sheet_of(relation);
                sheet.asked.remove(&id);
                let Some(items) = items else {
                    // The server didn't say: expanding it again asks again.
                    return sheet.tree.clone().update(cx, |tree, cx| tree.set_expanded(id, false, cx));
                };
                let added = sheet.nodes.borrow_mut().add(items, Some(id));
                this.added(relation, added, cx);
            })
            .ok();
        });
        sheet.asked.insert(id, task);
    }

    /// Lists new items, with those expanded and selected that were before a refresh.
    fn added(&mut self, relation: Relation, added: Vec<usize>, cx: &mut Context<Self>) {
        self.list(relation, cx);
        let sheet = self.sheet_of(relation);
        let nodes = sheet.nodes.borrow();
        let mut expanded: Vec<usize> = Vec::new();
        let mut selected = Vec::new();
        for &id in &added {
            let key = nodes.key(id);
            if sheet.restored.0.remove(&key) {
                expanded.push(id);
            }
            if sheet.restored.1.remove(&key) {
                selected.push(id);
            }
        }
        // `DefaultTreeUI`'s auto expansion of an only child, which `skipAutoExpand` keeps from calls.
        if let [only] = added[..]
            && relation.is_of_types()
            && !nodes.recurs(only)
        {
            expanded.push(only);
        }
        if sheet.expanding > 0 {
            let more: Vec<_> = added.iter().copied().filter(|&id| !nodes.recurs(id)).take(sheet.expanding).collect();
            sheet.expanding -= more.len();
            expanded.extend(more);
        }
        drop(nodes);
        if !selected.is_empty() {
            sheet.tree.clone().update(cx, |tree, cx| tree.select_many(selected, cx));
        }
        for id in expanded {
            self.expand(relation, id, cx);
        }
    }

    fn expand(&mut self, relation: Relation, id: usize, cx: &mut Context<Self>) {
        let tree = self.sheet_of(relation).tree.clone();
        tree.update(cx, |tree, cx| tree.set_expanded(id, true, cx));
    }

    fn list(&mut self, relation: Relation, cx: &mut Context<Self>) {
        let sorted = self.is_on(SORT_ALPHABETICALLY);
        let sheet = self.sheet_of(relation);
        let nodes = sheet.nodes.borrow();
        let roots: Vec<_> = (0..nodes.0.len().min(1)).collect();
        let roots = nodes.tree(&roots, sorted);
        drop(nodes);
        sheet.tree.clone().update(cx, |tree, cx| tree.set_roots(roots, cx));
        cx.notify();
    }

    /// `doRefresh`: asks for everything again, keeping what is expanded and selected.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(root) = self.sheets[self.shown].nodes.borrow().0.first() {
            self.base.position = root.item.range.start;
        }
        let shown = self.shown;
        for (index, sheet) in self.sheets.iter_mut().enumerate() {
            let nodes = std::mem::take(&mut *sheet.nodes.borrow_mut());
            sheet.asked.clear();
            sheet.root = None;
            sheet.expanding = 0;
            let tree = sheet.tree.clone();
            if index == shown && !nodes.0.is_empty() {
                let keys = |ids: Vec<usize>| ids.into_iter().filter(|id| *id < nodes.0.len()).map(|id| nodes.key(id)).collect();
                let tree = tree.read(cx);
                sheet.restored = (keys(tree.expanded().iter().copied().collect()), keys(tree.selection().into_iter().copied().collect()));
            }
            tree.update(cx, |tree, cx| {
                tree.select(None, cx);
                tree.set_expanded_set(HashSet::new(), cx);
                tree.set_roots(Vec::new(), cx);
            });
        }
        self.ask_root(cx);
    }

    /// Where an item leads: a caller to its first call, as in Java's hierarchies, others to their names.
    fn target(&self, id: usize) -> Option<Target> {
        let nodes = self.sheets[self.shown].nodes.borrow();
        let item = &nodes.0.get(id)?.item;
        Some(Target { path: item.path.clone(), range: item.calls.first().copied().unwrap_or(item.range) })
    }

    fn open(&mut self, id: usize, focus: bool, cx: &mut Context<Self>) {
        if let Some(target) = self.target(id) {
            cx.emit(HierarchyEvent::Open { target, focus });
        }
    }

    fn scroll_to_source(&mut self, id: &usize, cx: &mut Context<Self>) {
        self.open(*id, false, cx);
    }

    /// The file and name of what is selected, and whether a hierarchy of it would be another one
    /// (`BaseOnThisElementAction.isEnabled`).
    pub fn selected(&self, cx: &App) -> Option<(MachinePathBuf, String, bool)> {
        let id = *self.tree().read(cx).selected()?;
        let nodes = self.sheets[self.shown].nodes.borrow();
        let item = &nodes.0.get(id)?.item;
        // `UsageViewTypeLocation`: what it is.
        let kind = format!("{:?}", item.kind);
        let first = nodes.0.first().is_some_and(|root| root.item.path == item.path && root.item.range == item.range);
        Some((item.path.clone(), kind, !first))
    }

    /// `BaseOnThisElementAction.actionPerformed`.
    fn base_on_selected(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.tree().read(cx).selected().copied() else { return };
        let base = {
            let nodes = self.sheets[self.shown].nodes.borrow();
            let Some(Node { item, .. }) = nodes.0.get(id) else { return };
            Base { path: item.path.clone(), position: item.range.start, name: item.name.clone(), ..self.base.clone() }
        };
        cx.emit(HierarchyEvent::Browse(base, self.relation()));
    }

    /// `OccurenceNavigatorSupport`: goes to the item after or before the selected one; false if there is none.
    pub fn step(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let tree = self.tree().clone();
        let mut order = Vec::new();
        Nodes::in_order(tree.read(cx).roots(), &mut order);
        let selected = tree.read(cx).selected().and_then(|selected| order.iter().position(|id| id == selected));
        let next = match (selected, forward) {
            (None, true) => Some(0),
            (Some(index), true) => Some(index + 1),
            (None, false) => None,
            (Some(index), false) => index.checked_sub(1),
        };
        let Some(&id) = next.and_then(|index| order.get(index)) else { return false };
        tree.update(cx, |tree, cx| tree.select_path(id, cx));
        self.open(id, true, cx);
        true
    }

    /// Performs an action of the toolbar, the menu or the keymap; false for another's.
    pub fn perform(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let types = self.base.types;
        match id {
            "Refresh" => self.refresh(cx),
            "ExpandAll" => {
                let sheet = &mut self.sheets[self.shown];
                let relation = sheet.relation;
                let unknown: Vec<_> = {
                    let nodes = sheet.nodes.borrow();
                    let unknown = |id: &usize| nodes.0[*id].children.is_none() && !nodes.recurs(*id);
                    (0..nodes.0.len()).filter(unknown).take(EXPANDED_AT_MOST).collect()
                };
                sheet.expanding = EXPANDED_AT_MOST - unknown.len();
                let known: Vec<_> = {
                    let nodes = sheet.nodes.borrow();
                    (0..nodes.0.len()).filter(|id| nodes.0[*id].children.is_some()).collect()
                };
                sheet.tree.clone().update(cx, |tree, cx| tree.expand_all_of(known, cx));
                for id in unknown {
                    self.expand(relation, id, cx);
                }
            }
            "CollapseAll" => {
                let sheet = &mut self.sheets[self.shown];
                sheet.expanding = 0;
                sheet.tree.clone().update(cx, |tree, cx| tree.collapse_to_top(cx));
            }
            "EditSource" => {
                let Some(id) = self.tree().read(cx).selected().copied() else { return false };
                self.open(id, true, cx);
            }
            "NextOccurence" => return self.step(true, cx),
            "PreviousOccurence" => return self.step(false, cx),
            "TypeHierarchyBase.BaseOnThisType" | "CallHierarchy.BaseOnThisMethod" => self.base_on_selected(cx),
            // Their shortcuts are those of the actions that browse a hierarchy.
            "TypeHierarchy" if types => self.base_on_selected(cx),
            "CallHierarchy" if !types => self.base_on_selected(cx),
            "TypeHierarchy.Supertypes" if types => self.show(Relation::Supertypes, window, cx),
            "TypeHierarchy.Subtypes" if types => self.show(Relation::Subtypes, window, cx),
            "PinToolwindowTab" => cx.emit(HierarchyEvent::TogglePinned),
            SORT_ALPHABETICALLY => {
                ProjectProperties::set(&self.root, id, (!self.is_on(id)).into());
                for relation in relations(types) {
                    self.list(relation, cx);
                }
            }
            AUTOSCROLL_TO_SOURCE => {
                ProjectProperties::set(&self.root, id, (!self.is_on(id)).into());
                let selected = self.tree().read(cx).selected().copied();
                if let Some(selected) = selected.filter(|_| self.is_on(id)) {
                    self.scroll_to_source(&selected, cx);
                }
                cx.notify();
            }
            _ => return false,
        }
        true
    }

    /// `appendActions`, after the hierarchy's own (`prependActions`).
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let action = |id: &'static str| {
            let this = this.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.perform(id, window, cx)).ok();
            }
        };
        let place = Some(if self.base.types { "TypeHierarchyViewToolbar" } else { "CallHierarchyViewToolbar" });
        let pressed = cx.theme().color_or("ActionButton.pressedBackground", 0x4E5157);
        let help = |key: &str, cx: &App| HelpTooltip::new(message(key, &[], cx));
        let mut toolbar = ActionToolbar::new("hierarchy-toolbar");
        for relation in relations(self.base.types) {
            let (icon, text) = match relation {
                Relation::Callers => ("supertypes", "action.caller.methods.hierarchy"),
                Relation::Callees => ("subtypes", "action.callee.methods.hierarchy"),
                Relation::Supertypes => ("supertypes", "action.view.supertypes.hierarchy"),
                Relation::Subtypes => ("subtypes", "action.view.subtypes.hierarchy"),
            };
            let this = this.clone();
            toolbar = toolbar.button(
                ActionButton::new(icon, SharedString::from(format!("expui/hierarchy/{icon}.svg")))
                    .help(help(text, cx))
                    .selected(relation == self.relation(), pressed, None)
                    .on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| {
                            if this.relation() != relation {
                                this.show(relation, window, cx);
                            }
                        })
                        .ok();
                    }),
            );
        }
        let text = |bundle: &str, key: &str, cx: &App| ActionTexts::message(bundle, key, &[], cx).unwrap_or_default();
        let pinned = self.manager.upgrade().is_some_and(|manager| {
            let contents = manager.read(cx).contents();
            contents.tabs.iter().any(|tab| tab.pinned && tab.view.entity_id() == cx.entity_id())
        });
        let close = this.clone();
        toolbar
            .button(
                // PlatformEditorBundle action.sort.alphabetically.
                ActionButton::new("sort", "expui/objectBrowser/sortAlphabetically.svg")
                    .help(HelpTooltip::new("Alphabetically"))
                    .selected(self.is_on(SORT_ALPHABETICALLY), pressed, None)
                    .on_click(action(SORT_ALPHABETICALLY)),
            )
            .button(
                ActionButton::new("refresh", "expui/general/refresh.svg")
                    .help(help("action.refresh", cx).shortcut(ActionShortcuts::text("Refresh", cx)))
                    .on_click(action("Refresh")),
            )
            .button(
                ActionButton::new("autoscroll", "expui/general/autoscrollToSource.svg")
                    .help(HelpTooltip::new(text("messages.UIBundle", "autoscroll.to.source.action.name", cx)))
                    .selected(self.is_on(AUTOSCROLL_TO_SOURCE), pressed, None)
                    .on_click(action(AUTOSCROLL_TO_SOURCE)),
            )
            .button(
                ActionButton::new("expand", jolt_ui::icons::general::EXPAND_ALL).action("ExpandAll", place).on_click(action("ExpandAll")),
            )
            .button(
                ActionButton::new("collapse", jolt_ui::icons::general::COLLAPSE_ALL)
                    .action("CollapseAll", place)
                    .on_click(action("CollapseAll")),
            )
            .button(
                ActionButton::new("pin", "expui/general/pin.svg")
                    .action("PinToolwindowTab", place)
                    .selected(pinned, pressed, None)
                    .on_click(action("PinToolwindowTab")),
            )
            .button(
                ActionButton::new("export", jolt_icons::action_icon("AllIcons.ToolbarDecorator.Export").unwrap_or_default())
                    .action("ExportToTextFile", place)
                    .unported(),
            )
            .button(
                // `CloseTabToolbarAction`, CommonBundle button.close.
                ActionButton::new("close", jolt_icons::action_icon("AllIcons.Actions.Cancel").unwrap_or_default())
                    .help(HelpTooltip::new("Close").shortcut(ActionShortcuts::text("CloseActiveTab", cx)))
                    .on_click(move |_, _, cx| {
                        close.update(cx, |_, cx| cx.emit(HierarchyEvent::Close)).ok();
                    }),
            )
    }

    /// For the debug port: each row's depth, whether it is expanded and selected, and its text.
    pub fn describe(&self, cx: &App) -> serde_json::Value {
        let tree = self.tree().read(cx);
        let selection = tree.selection();
        let nodes = self.sheets[self.shown].nodes.borrow();
        let row = |row: &TreeRow<usize>| {
            let node = nodes.0.get(row.id)?;
            Some(serde_json::json!({
                "depth": row.depth, "leaf": row.leaf, "expanded": row.expanded, "selected": selection.contains(&&row.id),
                "text": node.text(), "calls": node.item.calls.len(),
            }))
        };
        serde_json::json!({ "title": self.title(cx), "rows": tree.rows().iter().filter_map(row).collect::<Vec<_>>() })
    }
}

impl Focusable for HierarchyView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree().focus_handle(cx)
    }
}

impl Render for HierarchyView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, action: &PerformAction, window, cx| {
                if !this.perform(&action.id, window, cx) {
                    cx.propagate();
                }
            }))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                // Registered on the tree (`registerShortcutOn`), so before other actions on the same keys.
                if ActionKeystrokes::matches("Refresh", &event.keystroke, cx) && this.perform("Refresh", window, cx) {
                    cx.stop_propagation();
                }
            }))
            .child(div().flex_none().w_full().child(self.toolbar(cx)))
            .child(div().mt(TOOLBAR_GAP).flex_1().min_h_0().w_full().child(self.tree().clone()))
    }
}

pub(crate) enum HierarchyViewsEvent {
    /// Show the tool window and give it the focus.
    Show,
    /// The last tab closed: the tool window goes.
    Hide,
    /// A view's own event, for the frame.
    View(Entity<HierarchyView>, HierarchyEvent),
}

/// The Hierarchy tool window's tabs.
pub(crate) struct HierarchyViews {
    root: MachinePathBuf,
    contents: Contents<HierarchyView>,
}

impl EventEmitter<HierarchyViewsEvent> for HierarchyViews {}

impl HierarchyViews {
    pub fn new(root: &MachinePath, cx: &mut App) -> Self {
        Self { root: root.to_path_buf(), contents: Contents::new(cx) }
    }

    /// `createAndAddToPanel`: the selected tab gives way to the new one unless it is pinned.
    pub fn browse(&mut self, base: Base, relation: Option<Relation>, window: &mut Window, cx: &mut Context<Self>) {
        // `browserActivated`.
        let relation = relation.unwrap_or(if base.types { Relation::Subtypes } else { Relation::Callers });
        let (root, manager) = (self.root.clone(), cx.weak_entity());
        let view = cx.new(|cx| HierarchyView::new(root, base, relation, manager, window, cx));
        let title = view.read(cx).title(cx);
        let events = cx.subscribe_in(&view, window, Self::view_event);
        if self.contents.selected().is_some_and(|tab| !tab.pinned) {
            self.contents.remove(self.contents.selected);
        }
        self.contents.push(Content { view, title, pinned: false, _events: events });
        cx.emit(HierarchyViewsEvent::Show);
        cx.notify();
    }

    fn view_event(&mut self, view: &Entity<HierarchyView>, event: &HierarchyEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.contents.position(view) else { return };
        match event {
            HierarchyEvent::TitleChanged => {
                self.contents.tabs[index].title = view.read(cx).title(cx);
                cx.notify();
            }
            HierarchyEvent::Close => self.close(index, cx),
            HierarchyEvent::TogglePinned => self.toggle_pinned(index, cx),
            HierarchyEvent::Browse(base, relation) => self.browse(base.clone(), Some(*relation), window, cx),
            HierarchyEvent::Open { target, focus } => {
                let event = HierarchyEvent::Open { target: target.clone(), focus: *focus };
                cx.emit(HierarchyViewsEvent::View(view.clone(), event));
            }
            HierarchyEvent::ContextMenu(position) => {
                cx.emit(HierarchyViewsEvent::View(view.clone(), HierarchyEvent::ContextMenu(*position)));
            }
        }
    }
}

impl ContentManager for HierarchyViews {
    type View = HierarchyView;

    fn contents(&self) -> &Contents<HierarchyView> {
        &self.contents
    }

    fn contents_mut(&mut self) -> &mut Contents<HierarchyView> {
        &mut self.contents
    }

    fn emptied(&mut self, cx: &mut Context<Self>) {
        cx.emit(HierarchyViewsEvent::Hide);
    }
}

impl Render for HierarchyViews {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.contents.selected().map(|tab| tab.view.clone()))
    }
}
