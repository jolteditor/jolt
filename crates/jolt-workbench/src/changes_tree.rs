// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesTree.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesTreeHandlers.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesTreeCellRenderer.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserNodeCopyProvider.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/VcsTreeModelData.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/HoverChangesTree.kt

//! A tree of changed files (`ChangesTree`), as the Commit tool window, the staging area, the Rollback dialog, a commit's details
//! and the Push dialog show them: the files under their groups, with check boxes for what an operation takes where it has any.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Point, Render, SharedString, Styled as _, Window, div,
};
use jolt_ui::colored_text::ColoredCell;
use jolt_ui::dialog::DialogWrapper;
use jolt_ui::popup_menu::ContextMenu;
use jolt_ui::tree::{ActivateSelected, CellPainter, CellState, HoverIcon, Tree, TreeEvent, TreeLayout, TreeRow};
use jolt_ui::{ActiveTheme as _, PerformAction};

use crate::changes_ui::{CHECKBOX_WIDTH, inclusion_cell};
use crate::context_menus::diff_item;
use crate::stage_tree::{self, FileEntry, Node, NodeId, Operation};

/// The files an operation takes, by path from the repository root (`InclusionModel`), shared by a tree and its owner.
pub(crate) type Inclusion = Rc<RefCell<HashSet<PathBuf>>>;

/// What an owner has its tree do.
pub(crate) struct ChangesTreeOptions {
    /// A file's icon, by its path.
    pub icon: fn(&Path) -> &'static str,
    /// What the check boxes include; none leaves them out (`isShowCheckboxes`).
    pub inclusion: Option<Inclusion>,
    /// Whether a double click folds and unfolds a node instead of opening it (`getToggleClickCount` 2 rather than -1).
    pub folds: bool,
    /// Whether the row under the mouse and the selected ones have the staging area's button at their end (`HoverChangesTree`).
    pub hover_operations: bool,
    /// The actions the owner performs on the selection, from the keyboard.
    pub actions: &'static [&'static str],
}

pub(crate) enum ChangesTreeEvent {
    /// A double click or Enter (`setDoubleClickAndEnterKeyHandler`).
    Open,
    SelectionChanged,
    InclusionChanged,
    /// A right click, whose row is selected (`installPopupHandler`).
    ContextMenu(Point<Pixels>),
    /// A press of a row's own button.
    Operation(Operation, Vec<PathBuf>),
    /// One of the owner's actions.
    Perform(SharedString),
}

pub(crate) struct ChangesTree {
    tree: Entity<Tree<NodeId>>,
    nodes: Vec<Node>,
    /// Each node's place: its index at each level.
    places: HashMap<NodeId, Vec<usize>>,
    /// The repository's folder.
    root: PathBuf,
    texts: stage_tree::SearchTexts,
    options: ChangesTreeOptions,
}

impl EventEmitter<ChangesTreeEvent> for ChangesTree {}

impl Focusable for ChangesTree {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

/// Where the keymap's shortcuts of the owners' actions are bound that no menu bar entry has.
pub(crate) const KEY_CONTEXT: &str = "ChangesTree";
pub(crate) const ACTIONS: [&str; 5] =
    ["Diff.ShowDiff", "Diff.ShowStandaloneDiff", "$Delete", "ChangesView.Revert", "ChangesView.AddUnversioned"];

impl ChangesTree {
    /// `change` sets up the tree component further.
    pub fn new(options: ChangesTreeOptions, change: impl FnOnce(Tree<NodeId>) -> Tree<NodeId>, cx: &mut Context<Self>) -> Self {
        let view = cx.weak_entity();
        let texts = stage_tree::SearchTexts::default();
        let folds = options.folds;
        let hover_operations = options.hover_operations;
        let tree = cx.new(|cx| {
            let width_view = view.clone();
            let button_view = view.clone();
            let renderer = move |row: &TreeRow<NodeId>, state: CellState, _: &mut Window, cx: &mut App| match view.upgrade() {
                Some(view) => view.read(cx).cell(&row.id, state, view.downgrade(), cx),
                None => jolt_ui::tree::paint_nothing(),
            };
            // It doesn't scroll sideways to a row (`setHorizontalAutoScrollingEnabled`).
            let mut tree = change(Tree::new(TreeLayout::from_theme(cx), renderer, cx)).scrolls_sideways(false);
            tree.set_cell_width(move |row, window, cx| {
                width_view.upgrade().map_or(0., |view| view.read(cx).cell_width(&row.id, window, cx))
            });
            // `ChangesTree`: `DISCONTIGUOUS_TREE_SELECTION`.
            tree.set_multiple_selection(true);
            tree.set_double_click_any_row(!folds);
            if hover_operations {
                tree.set_hover_icon(move |id, cx| button_view.upgrade()?.read(cx).hover_icon(id, button_view.clone(), cx));
            }
            let texts = texts.clone();
            tree.set_search_text(move |id: &NodeId| texts.borrow().get(id).cloned().unwrap_or_default());
            tree
        });
        cx.subscribe(&tree, |_, _, event: &TreeEvent<NodeId>, cx| match event {
            TreeEvent::Activated(_) => cx.emit(ChangesTreeEvent::Open),
            TreeEvent::SelectionChanged(_) => cx.emit(ChangesTreeEvent::SelectionChanged),
            TreeEvent::ContextMenu { position, .. } => cx.emit(ChangesTreeEvent::ContextMenu(*position)),
            _ => {}
        })
        .detach();
        Self { tree, nodes: Vec::new(), places: HashMap::new(), root: PathBuf::new(), texts, options }
    }

    pub fn tree(&self) -> &Entity<Tree<NodeId>> {
        &self.tree
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn has_rows(&self, cx: &App) -> bool {
        !self.tree.read(cx).rows().is_empty()
    }

    /// Shows other nodes (`updateTreeModel`): the files of the repository at `root`, `module` being the project's folder in it.
    /// The tree keeps what it can of its state.
    pub fn set_nodes(&mut self, nodes: Vec<Node>, root: &Path, module: &Path, cx: &mut Context<Self>) {
        fn walk(nodes: &[Node], place: &mut Vec<usize>, places: &mut HashMap<NodeId, Vec<usize>>) {
            for (index, node) in nodes.iter().enumerate() {
                place.push(index);
                places.insert(node.id.clone(), place.clone());
                walk(&node.children, place, places);
                place.pop();
            }
        }
        self.places.clear();
        walk(&nodes, &mut Vec::new(), &mut self.places);
        stage_tree::fill_search_texts(&self.texts, &nodes, root, module);
        self.root = root.to_owned();
        let roots = stage_tree::tree_nodes(&nodes);
        self.nodes = nodes;
        self.tree.update(cx, |tree, cx| tree.set_roots(roots, cx));
        cx.notify();
    }

    /// `onGroupingChanged`: other nodes for the same files, of which the selected ones stay so
    /// (`KEEP_SELECTED_OBJECTS`): collapsed but for their folders.
    pub fn regroup(&mut self, nodes: Vec<Node>, root: &Path, module: &Path, cx: &mut Context<Self>) {
        fn files(node: &Node, ids: &mut Vec<NodeId>, seen: &mut HashSet<NodeId>) {
            if node.file.is_some() && seen.insert(node.id.clone()) {
                ids.push(node.id.clone());
            }
            node.children.iter().for_each(|child| files(child, ids, seen));
        }
        let (mut selected, mut seen) = (Vec::new(), HashSet::new());
        self.selected_nodes(cx).into_iter().for_each(|node| files(node, &mut selected, &mut seen));
        self.set_nodes(nodes, root, module, cx);
        self.tree.update(cx, |tree, cx| {
            tree.collapse_all(cx);
            tree.select_many(selected, cx);
        });
    }

    /// `resetTreeState`: opened down to what is included, whose first file is selected.
    pub fn reset_state(&mut self, cx: &mut Context<Self>) {
        let included = self.options.inclusion.clone().unwrap_or_default();
        self.tree.update(cx, |tree, cx| stage_tree::reset_tree_state(tree, &self.nodes, &included.borrow(), cx));
    }

    pub fn expand_all(&mut self, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| tree.expand_all(cx));
    }

    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| tree.collapse_all(cx));
    }

    pub fn set_empty_text(&mut self, text: Option<SharedString>, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| tree.set_empty_text(text, cx));
    }

    fn find(&self, id: &NodeId) -> Option<&Node> {
        let (first, rest) = self.places.get(id)?.split_first()?;
        rest.iter().try_fold(self.nodes.get(*first)?, |node, &index| node.children.get(index))
    }

    /// The selected nodes, in the tree's order (`exactlySelected`).
    pub fn selected_nodes(&self, cx: &App) -> Vec<&Node> {
        self.tree.read(cx).selection().into_iter().filter_map(|id| self.find(id)).collect()
    }

    /// The files under the selected nodes, each once, in the tree's order (`selected(tree).userObjects()`).
    pub fn selected_files(&self, cx: &App) -> Vec<&FileEntry> {
        let selection = self.tree.read(cx).selection();
        // Files under different nodes differ, but for a node selected together with one above it.
        let mut seen = HashSet::new();
        let nodes = selection.into_iter().filter_map(|id| self.find(id));
        nodes.flat_map(Node::all_files).filter(|file| seen.insert((file.kind, &file.path))).collect()
    }

    /// Every file, in the tree's order (`all(tree).userObjects()`).
    pub fn all_files(&self) -> Vec<&FileEntry> {
        self.nodes.iter().flat_map(Node::all_files).collect()
    }

    /// What Show Diff steps through and where it starts (`getListSelectionOrAll`): several selected files, or every one from the
    /// selected one on.
    pub fn selection_or_all(&self, cx: &App) -> (Vec<&FileEntry>, usize) {
        let selected = self.selected_files(cx);
        if selected.len() > 1 {
            return (selected, 0);
        }
        let all = self.all_files();
        let index = selected.first().and_then(|file| all.iter().position(|other| other == file)).unwrap_or(0);
        (all, index)
    }

    /// Where a popup for the selection shows, in window coordinates.
    pub fn popup_location(&self, cx: &App) -> Option<Point<Pixels>> {
        self.tree.read(cx).popup_location()
    }

    /// A node's check box (`getNodeStatus`): checked, not, or in between. None without one: the tree has none, or no file is under
    /// the node (`ChangesListView.isInclusionVisible`).
    fn inclusion(&self, node: &Node) -> Option<Option<bool>> {
        let included = self.options.inclusion.as_ref()?.borrow();
        let files = node.all_files();
        let count = files.iter().filter(|file| included.contains(&file.path)).count();
        (!files.is_empty()).then(|| match count {
            0 => Some(false),
            count if count == files.len() => Some(true),
            _ => None,
        })
    }

    /// `toggleChanges`: includes the files unless all of them are.
    fn toggle(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(inclusion) = self.options.inclusion.as_ref().filter(|_| !paths.is_empty()) else { return };
        {
            let mut included = inclusion.borrow_mut();
            if paths.iter().all(|path| included.contains(path)) {
                for path in &paths {
                    included.remove(path);
                }
            } else {
                included.extend(paths);
            }
        }
        cx.emit(ChangesTreeEvent::InclusionChanged);
        cx.notify();
    }

    fn toggle_node(&mut self, id: &NodeId, cx: &mut Context<Self>) {
        let paths = self.find(id).map(|node| node.all_files().into_iter().map(|file| file.path.clone()).collect());
        self.toggle(paths.unwrap_or_default(), cx);
    }

    /// `MyToggleSelectionAction`: the files under the selection, or all of them without one.
    fn toggle_selection(&mut self, cx: &mut Context<Self>) {
        let files = if self.tree.read(cx).selected().is_some() { self.selected_files(cx) } else { self.all_files() };
        let paths = files.into_iter().map(|file| file.path.clone()).collect();
        self.toggle(paths, cx);
    }

    /// What Copy takes: the selected rows' texts (`ChangesBrowserNodeCopyProvider.performCopy`).
    fn copied_text(&self, cx: &App) -> Option<String> {
        let texts = self.texts.borrow();
        let selection = self.tree.read(cx).selection();
        let lines: Vec<&str> = selection.into_iter().filter_map(|id| texts.get(id).map(String::as_str)).collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    fn text_cell(&self, node: &Node, row_height: f32, cx: &App) -> ColoredCell {
        stage_tree::node_cell(node, |path| (self.options.icon)(&self.root.join(path)), row_height, cx.theme())
    }

    fn cell_width(&self, id: &NodeId, window: &Window, cx: &App) -> f32 {
        let Some(node) = self.find(id) else { return 0. };
        let checkbox = if self.inclusion(node).is_some() { CHECKBOX_WIDTH } else { 0. };
        checkbox + self.text_cell(node, 0., cx).preferred_width(window, cx)
    }

    /// `ChangesTreeCellRenderer`: the check box, then the node as `ChangesBrowserNodeRenderer` draws it.
    fn cell(&self, id: &NodeId, state: CellState, view: gpui::WeakEntity<Self>, cx: &App) -> CellPainter {
        let Some(node) = self.find(id) else { return jolt_ui::tree::paint_nothing() };
        // `ChangesBrowserNodeRenderer`: the speed search's matches in all the text.
        let cell = jolt_ui::speed_search::highlight(self.text_cell(node, state.row_height, cx), usize::MAX, state.speed_search.as_deref());
        if let Some(included) = self.inclusion(node) {
            let (id, row_height, folds) = (id.clone(), state.row_height, self.options.folds && !node.is_leaf());
            return Rc::new(move |_, _| {
                let (view, id) = (view.clone(), id.clone());
                inclusion_cell(included, cell.clone(), row_height, folds, move |cx| {
                    view.update(cx, |this, cx| this.toggle_node(&id, cx)).ok();
                })
            });
        }
        jolt_ui::tree::paint_element(cell)
    }

    /// `GitStageTree`'s hover icon: stages or unstages the node's files, by the first of them.
    fn hover_icon(&self, id: &NodeId, view: gpui::WeakEntity<Self>, cx: &App) -> Option<HoverIcon> {
        let node = self.find(id)?;
        let operation = Operation::of(node)?;
        let paths: Vec<PathBuf> = node.all_files().into_iter().map(|file| file.path.clone()).collect();
        Some(HoverIcon {
            icon: operation.icon(),
            tooltip: operation.text().into(),
            shortcut: jolt_ui::popup_menu::ActionShortcuts::text(operation.action(), cx),
            action: Rc::new(move |_, cx| {
                let paths = paths.clone();
                view.update(cx, |_, cx| cx.emit(ChangesTreeEvent::Operation(operation, paths))).ok();
            }),
        })
    }
}

impl Render for ChangesTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(KEY_CONTEXT)
            .size_full()
            // `MyEnterListener`: with several rows selected Enter opens them, whatever the lead is.
            .capture_action(cx.listener(|this, _: &ActivateSelected, _, cx| {
                if this.tree.read(cx).selection().len() > 1 {
                    cx.stop_propagation();
                    cx.emit(ChangesTreeEvent::Open);
                }
            }))
            .on_action(cx.listener(|this, action: &PerformAction, _, cx| match action.id.as_ref() {
                "$Copy" => {
                    if let Some(text) = this.copied_text(cx) {
                        jolt_ui::clipboard::write(text, cx);
                    }
                }
                id if this.options.actions.contains(&id) => cx.emit(ChangesTreeEvent::Perform(action.id.clone())),
                _ => cx.propagate(),
            }))
            // A search takes the space (`IdeKeyEventDispatcher`).
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                let pressed = &event.keystroke;
                let toggles = pressed.key == "space" && !pressed.modifiers.modified() && this.options.inclusion.is_some();
                if toggles && !this.tree.read(cx).is_searching() {
                    this.toggle_selection(cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.tree.clone())
    }
}

/// The popup menu of a changes browser in a dialog (`ChangesBrowserBase.createPopupMenuActions`), of which `view` is the content: Show
/// Diff, and Show Diff in a New Tab, which shows the same comparison over a dialog (`DiffManagerImpl.showDiffBuiltin`).
pub(crate) fn show_browser_menu<V: 'static>(
    menu: fn(&mut V) -> &mut ContextMenu,
    position: Point<Pixels>,
    can_show_diff: bool,
    show_diff: fn(&mut V, &mut Context<V>),
    cx: &mut Context<V>,
) {
    let view = cx.entity();
    // The event comes while the dialog's window is being updated.
    cx.defer(move |cx| {
        let Some(window) = DialogWrapper::window_of(view.entity_id(), cx) else { return };
        let entries = vec![diff_item("Diff.ShowDiff", can_show_diff, cx), diff_item("Diff.ShowStandaloneDiff", can_show_diff, cx)];
        let shown = window.update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                ContextMenu::show(view, menu, entries, position, move |view, _, _, cx| show_diff(view, cx), window, cx);
            });
        });
        if let Err(error) = shown {
            log::error!("cannot show the menu: {error}");
        }
    });
}
