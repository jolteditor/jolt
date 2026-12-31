// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/structure-view-impl/src/com/intellij/ide/impl/StructureViewWrapperImpl.kt
// - platform/structure-view-impl/src/com/intellij/ide/structureView/newStructureView/StructureViewComponent.java
// - platform/structure-view-impl/src/com/intellij/ide/structureView/impl/StructureViewFactoryImpl.java
// - platform/lsp-impl/structureView/src/impl/structureView/LspStructureViewFactory.kt

//! The Structure tool window: what the selected file declares.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Point, Render, SharedString, Styled as _, Subscription, Task, WeakEntity, Window, div,
};
use jolt_editor::Editor;
use jolt_lsp::{Client, FileSymbol};
use jolt_settings::ProjectProperties;
use jolt_ui::PerformAction;
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::speed_search::SpeedSearchHost as _;
use jolt_ui::tree::{Tree, TreeEvent, TreeLayout, TreeNode};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::editor_area::EditorArea;
use crate::language_servers::LanguageServers;
use crate::structure::{EXPANDED_LEVELS, Key, Nodes, cell, expand};

/// `StructureViewFactoryImpl.State`, for the project.
const AUTOSCROLL_TO_SOURCE: &str = "StructureView.AutoscrollToSource";
const AUTOSCROLL_FROM_SOURCE: &str = "StructureView.AutoscrollFromSource";
/// `REBUILD_TIME`: another file's structure.
const REBUILD_TIME: Duration = Duration::from_millis(100);
/// `myUpdateAlarm`'s delay after an edit.
const UPDATE_DELAY: Duration = Duration::from_millis(200);
/// The delay of `scrollToSelectedElement`.
const FROM_SOURCE_DELAY: Duration = Duration::from_millis(1000);

pub(crate) enum StructureViewEvent {
    /// Go to a place in a file, with the focus or without.
    Open {
        path: MachinePathBuf,
        offset: usize,
        focus: bool,
    },
    ContextMenu {
        path: MachinePathBuf,
        position: Point<Pixels>,
    },
}

/// What the tree lists.
#[derive(Default)]
struct Listed {
    nodes: Nodes,
    keys: Vec<Key>,
    /// Each symbol's place in the list.
    ids: HashMap<Key, usize>,
}

impl Listed {
    fn symbol(&self, key: &Key) -> Option<&FileSymbol> {
        self.ids.get(key).map(|&id| &self.nodes.all[id].symbol)
    }

    fn tree(&self) -> Vec<TreeNode<Key>> {
        fn named(nodes: Vec<TreeNode<usize>>, keys: &[Key]) -> Vec<TreeNode<Key>> {
            let node = |node: TreeNode<usize>| {
                let key = keys[node.id].clone();
                if node.leaf { TreeNode::leaf(key) } else { TreeNode::branch(key, named(node.children, keys)) }
            };
            nodes.into_iter().map(node).collect()
        }
        named(self.nodes.tree(&self.nodes.top, None), &self.keys)
    }

    /// The nodes that are expanded at first (`isAutoExpandNode`).
    fn expanded(&self) -> HashSet<Key> {
        let mut found = Vec::new();
        expand(&self.nodes.tree(&self.nodes.top, None), EXPANDED_LEVELS - 1, &mut found);
        found.into_iter().map(|id| self.keys[id].clone()).collect()
    }
}

/// `TreeState`, kept while its file isn't shown.
struct State {
    expanded: HashSet<Key>,
    selected: Option<Key>,
}

/// The file the tool window is about.
struct Target {
    path: MachinePathBuf,
    editor: Option<Entity<Editor>>,
    caret: usize,
    _changes: Option<Subscription>,
}

pub(crate) struct StructureView {
    root: MachinePathBuf,
    area: WeakEntity<EditorArea>,
    servers: Entity<LanguageServers>,
    visible: bool,
    target: Option<Target>,
    /// The file that is listed, if its structure is known.
    path: Option<MachinePathBuf>,
    listed: Rc<RefCell<Listed>>,
    states: HashMap<MachinePathBuf, State>,
    tree: Entity<Tree<Key>>,
    update: Option<Task<()>>,
    from_source: Option<Task<()>>,
    /// The caret is moving because of a click here (`myAutoscrollFeedback`).
    feedback: bool,
    /// The file whose symbol at the caret is to be selected (`pendingSelectionFunc`).
    shows_current: Option<MachinePathBuf>,
    focus_handle: FocusHandle,
}

impl EventEmitter<StructureViewEvent> for StructureView {}

fn message(bundle: &str, key: &str, cx: &App) -> SharedString {
    ActionTexts::message(bundle, key, &[], cx).unwrap_or_default()
}

impl StructureView {
    pub fn new(
        root: MachinePathBuf,
        area: &Entity<EditorArea>,
        servers: Entity<LanguageServers>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let listed: Rc<RefCell<Listed>> = Rc::default();
        let tree = cx.new(|cx| {
            let (rows, widths, texts) = (listed.clone(), listed.clone(), listed.clone());
            let renderer = move |row: &jolt_ui::tree::TreeRow<Key>, state: jolt_ui::tree::CellState, _: &mut Window, cx: &mut App| {
                let listed = rows.borrow();
                let Some(symbol) = listed.symbol(&row.id) else { return jolt_ui::tree::paint_nothing() };
                let cell = cell(symbol, state.row_height, cx);
                jolt_ui::tree::paint_element(jolt_ui::speed_search::highlight(cell, 1, state.speed_search.as_deref()))
            };
            let mut tree = Tree::new(TreeLayout::from_theme(cx), renderer, cx);
            tree.set_multiple_selection(true);
            tree.set_cell_width(move |row, window, cx| {
                widths.borrow().symbol(&row.id).map_or(0., |symbol| cell(symbol, 0., cx).preferred_width(window, cx))
            });
            tree.set_search_text(move |key| texts.borrow().symbol(key).map(|symbol| symbol.name.clone()).unwrap_or_default());
            // `ExpandOnDoubleClick.NAVIGATABLE`: every symbol is one to go to.
            tree.set_actionable_branches(|_| true);
            tree.set_empty_text(Some(message("messages.LangBundle", "status.text.structure.empty", cx)), cx);
            tree
        });
        cx.subscribe(&tree, |this, _, event: &TreeEvent<Key>, cx| match event {
            TreeEvent::Activated(key) => this.open(key, true, cx),
            TreeEvent::ContextMenu { position, .. } => {
                if let Some(path) = this.path.clone() {
                    cx.emit(StructureViewEvent::ContextMenu { path, position: *position });
                }
            }
            _ => {}
        })
        .detach();
        crate::edit_source::on_enter(&tree, |_: &Self, _, _| true, Self::open, cx);
        jolt_ui::tree::auto_scroll_to_source(&tree, |this: &Self, _| this.scrolls_to_source(), Self::scroll_to_source, window, cx);
        // A server that starts or ends knows the file's structure, or no longer.
        cx.observe(&servers, |this, _, cx| {
            if this.visible && this.client(cx).is_some() != this.path.is_some() {
                this.queue_update(REBUILD_TIME, cx);
            }
        })
        .detach();
        Self {
            root,
            area: area.downgrade(),
            servers,
            visible: false,
            target: None,
            path: None,
            listed,
            states: HashMap::new(),
            tree,
            update: None,
            from_source: None,
            feedback: false,
            shows_current: None,
            focus_handle: cx.focus_handle(),
        }
    }

    /// Shows the structure of the file at `path`; nothing while the tool window is hidden (`checkUpdate`, `setFile`).
    pub fn set_target(&mut self, visible: bool, path: Option<&MachinePath>, cx: &mut Context<Self>) {
        let path = path.filter(|_| visible);
        let editor = path.and_then(|path| self.area.upgrade()?.read(cx).cached_editor(path));
        let shown = self.target.as_ref().map(|target| (target.path.as_path(), target.editor.as_ref()));
        if visible == self.visible && shown == path.map(|path| (path, editor.as_ref())) {
            return;
        }
        self.visible = visible;
        self.from_source = None;
        self.feedback = false;
        self.target = path.map(|path| Target {
            path: path.to_path_buf(),
            caret: editor.as_ref().map_or(0, |editor| editor.read(cx).caret_offset()),
            _changes: editor.as_ref().map(|editor| cx.observe(editor, Self::editor_changed)),
            editor,
        });
        if visible {
            self.queue_update(REBUILD_TIME, cx);
        } else {
            self.update = None;
            self.list(None, Vec::new(), cx);
        }
    }

    /// The text of the file at `path` has changed.
    pub fn document_changed(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        if self.target.as_ref().is_some_and(|target| target.path == path) {
            self.queue_update(UPDATE_DELAY, cx);
        }
    }

    fn client(&self, cx: &App) -> Option<Client> {
        let path = &self.target.as_ref()?.path;
        self.servers.read(cx).clients_of(path).find(|client| client.finds_file_symbols()).cloned()
    }

    /// `queueUpdate`, `scheduleRebuild`.
    fn queue_update(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.update = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let Ok((path, symbols)) = this.update(cx, |this, cx| {
                let path = this.target.as_ref().map(|target| target.path.clone());
                let symbols = path.as_ref().and_then(|path| this.client(cx)?.file_symbols(path));
                (path, symbols)
            }) else {
                return;
            };
            match symbols {
                None => this.update(cx, |this, cx| this.list(None, Vec::new(), cx)).ok(),
                Some(symbols) => match symbols.await {
                    Some(symbols) => this.update(cx, |this, cx| this.list(path, symbols, cx)).ok(),
                    // Without an answer, what is listed stays, if it is this file's.
                    None => this
                        .update(cx, |this, cx| {
                            if this.path != path {
                                this.list(path, Vec::new(), cx)
                            }
                        })
                        .ok(),
                },
            };
        }));
    }

    /// Lists what a file declares, keeping what is expanded and selected (`rebuildImpl`, `restoreState`).
    fn list(&mut self, path: Option<MachinePathBuf>, symbols: Vec<FileSymbol>, cx: &mut Context<Self>) {
        let same = self.path == path;
        if !same && let Some(before) = self.path.take() {
            let tree = self.tree.read(cx);
            self.states.insert(before, State { expanded: tree.expanded().clone(), selected: tree.selected().cloned() });
        }
        let nodes = Nodes::new(symbols);
        let keys = nodes.keys();
        let ids = keys.iter().cloned().enumerate().map(|(id, key)| (key, id)).collect();
        let before = self.listed.replace(Listed { nodes, keys, ids });
        let state = path.as_ref().filter(|_| !same).and_then(|path| self.states.remove(path));
        self.path = path;
        let listed = self.listed.borrow();
        self.tree.update(cx, |tree, cx| {
            let mut expanded = listed.expanded();
            let mut selected = None;
            if same {
                // Only new nodes are expanded by themselves (`treeNodesInserted`).
                expanded.retain(|key| !before.ids.contains_key(key));
                expanded.extend(tree.expanded().iter().cloned());
                selected = tree.selected().cloned();
            } else if let Some(state) = state {
                (expanded, selected) = (state.expanded, state.selected);
            }
            tree.set_expanded_set(expanded, cx);
            tree.set_roots(listed.tree(), cx);
            let selected =
                selected.and_then(|key| (1..=key.len()).rev().map(|end| Key::from(&key[..end])).find(|key| listed.ids.contains_key(key)));
            if !same || tree.selected() != selected.as_ref() {
                match selected {
                    // `centerSelectedRow`.
                    Some(key) => tree.select_path_centered(key, cx),
                    None => tree.select(None, cx),
                }
            }
        });
        drop(listed);
        if !same {
            self.scroll_to_selected(cx);
        }
        self.select_awaited(cx);
        cx.notify();
    }

    fn editor_changed(&mut self, editor: Entity<Editor>, cx: &mut Context<Self>) {
        let caret = editor.read(cx).caret_offset();
        if let Some(target) = &mut self.target
            && std::mem::replace(&mut target.caret, caret) != caret
        {
            self.scroll_to_selected(cx);
        }
    }

    /// `scrollToSelectedElement`: the symbol the caret is in is selected a while after it moved.
    fn scroll_to_selected(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.feedback) || !self.scrolls_from_source() {
            return;
        }
        self.from_source = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FROM_SOURCE_DELAY).await;
            this.update(cx, |this, cx| this.select_current(cx)).ok();
        }));
    }

    /// `doScrollToSelectedElement`.
    fn select_current(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.target.as_ref().filter(|target| self.path.as_ref() == Some(&target.path)) else { return };
        let listed = self.listed.borrow();
        let Some(key) = listed.nodes.around(target.caret).map(|id| listed.keys[id].clone()) else { return };
        let focus = self.focus_handle(cx);
        self.tree.update(cx, |tree, cx| {
            let own = cx
                .active_window()
                .is_some_and(|window| window.update(cx, |_, window, cx| focus.contains_focused(window, cx)).unwrap_or(false));
            if !own {
                tree.reveal_path(key, cx);
            }
        });
    }

    /// `selectCurrentElement`: selects what the caret is in, once the structure of the file at `path` is known.
    pub fn show_current(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        self.shows_current = Some(path.to_path_buf());
        if self.path.as_deref() == Some(path) {
            self.select_awaited(cx);
        }
    }

    fn select_awaited(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.shows_current.take_if(|path| self.path.as_ref() == Some(path)) else { return };
        let area = self.area.upgrade();
        let Some(caret) = area.and_then(|area| Some(area.read(cx).cached_editor(&path)?.read(cx).caret_offset())) else { return };
        let listed = self.listed.borrow();
        let Some(key) = listed.nodes.around(caret).map(|id| listed.keys[id].clone()) else { return };
        self.tree.update(cx, |tree, cx| tree.reveal_path(key, cx));
    }

    /// The file whose structure shows.
    pub fn path(&self) -> Option<&MachinePath> {
        self.path.as_deref()
    }

    /// Whether the tree is scrolled away from its top.
    pub fn is_scrolled(&self, cx: &App) -> bool {
        self.tree.read(cx).is_scrolled()
    }

    /// Where a popup for the selection goes, in the window.
    pub fn popup_location(&self, cx: &App) -> Option<gpui::Point<gpui::Pixels>> {
        self.tree.read(cx).popup_location()
    }

    fn scroll_to_source(&mut self, key: &Key, cx: &mut Context<Self>) {
        self.feedback = true;
        self.open(key, false, cx);
    }

    fn open(&mut self, key: &Key, focus: bool, cx: &mut Context<Self>) {
        let start = self.listed.borrow().symbol(key).map(|symbol| symbol.start);
        if let (Some(path), Some(offset)) = (self.path.clone(), start) {
            cx.emit(StructureViewEvent::Open { path, offset, focus });
        }
    }

    fn scrolls_to_source(&self) -> bool {
        ProjectProperties::get(&self.root, AUTOSCROLL_TO_SOURCE).and_then(|on| on.as_bool()).unwrap_or(true)
    }

    fn scrolls_from_source(&self) -> bool {
        ProjectProperties::get(&self.root, AUTOSCROLL_FROM_SOURCE).and_then(|on| on.as_bool()).unwrap_or(false)
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn has_selection(&self, cx: &App) -> bool {
        self.tree.read(cx).selected().is_some()
    }

    /// The file the selected symbol is in, and where that is declared.
    pub fn selected_place(&self, cx: &App) -> Option<(MachinePathBuf, usize)> {
        let key = self.tree.read(cx).selected()?;
        Some((self.path.clone()?, self.listed.borrow().symbol(key)?.start))
    }

    /// Whether a file's structure shows: its actions are in the header then.
    pub fn has_structure(&self) -> bool {
        self.path.is_some()
    }

    /// `getDotsActions`, before the tool window's own.
    pub fn gear_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let tree = self.tree.read(cx);
        let mut entries = Vec::new();
        if self.has_structure() {
            for id in ["ExpandAll", "CollapseAll"] {
                let mut item = MenuItem::new(id, ActionTexts::text(id, None, cx).unwrap_or_default());
                item.shortcut = ActionShortcuts::text(id, cx);
                item.set_enabled(!tree.rows().is_empty());
                entries.push(MenuEntry::Item(item));
            }
            entries.push(MenuEntry::Separator);
            let toggles = [
                (AUTOSCROLL_TO_SOURCE, "autoscroll.to.source.action.name", self.scrolls_to_source()),
                (AUTOSCROLL_FROM_SOURCE, "autoscroll.from.source.action.name", self.scrolls_from_source()),
            ];
            for (id, key, on) in toggles {
                let mut item = MenuItem::new(id, message("messages.UIBundle", key, cx));
                item.icon = if on { MenuIcon::Checked } else { MenuIcon::Unchecked };
                entries.push(MenuEntry::Item(item));
            }
            entries.push(MenuEntry::Separator);
        }
        entries.push(crate::context_menus::speed_search_entry(!tree.rows().is_empty(), cx));
        entries
    }

    /// Performs an action of the menus or the keymap; whether it is one of the tool window's.
    pub fn perform(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match id {
            "ExpandAll" => self.tree.update(cx, |tree, cx| tree.expand_all(cx)),
            "CollapseAll" => self.tree.update(cx, |tree, cx| tree.collapse_to_top(cx)),
            "SpeedSearch" | "Find" => self.tree.update(cx, |tree, cx| tree.start_search("", window, cx)),
            "EditSource" => {
                let Some(key) = self.tree.read(cx).selected().cloned() else { return false };
                self.open(&key, true, cx);
            }
            AUTOSCROLL_TO_SOURCE => {
                ProjectProperties::set(&self.root, id, (!self.scrolls_to_source()).into());
                let selected = self.tree.read(cx).selected().cloned();
                if let Some(key) = selected.filter(|_| self.scrolls_to_source()) {
                    self.scroll_to_source(&key, cx);
                }
            }
            AUTOSCROLL_FROM_SOURCE => {
                ProjectProperties::set(&self.root, id, (!self.scrolls_from_source()).into());
                if self.scrolls_from_source() {
                    self.select_current(cx);
                }
            }
            _ => return false,
        }
        true
    }
}

impl Focusable for StructureView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for StructureView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The focus is the tree's while there is one (`getDefaultComponent`).
        let (own, tree) = (self.focus_handle.clone(), self.tree.focus_handle(cx));
        let (from, to) = if self.has_structure() { (own, tree) } else { (tree, own) };
        if from.is_focused(window) {
            window.defer(cx, move |window, cx| window.focus(&to, cx));
        }
        let content = if self.has_structure() {
            self.tree.clone().into_any_element()
        } else {
            let text = message("messages.LangBundle", "panel.empty.text.no.structure", cx);
            jolt_ui::size_aware(move |size, window, cx| jolt_ui::status_text::status_text(text, size.map(f32::from), true, window, cx))
                .into_any_element()
        };
        div()
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .on_action(cx.listener(|this, action: &PerformAction, window, cx| {
                if !this.perform(&action.id, window, cx) {
                    cx.propagate();
                }
            }))
            .child(content)
    }
}
