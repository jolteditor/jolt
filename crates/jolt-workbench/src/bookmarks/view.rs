// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/BookmarksView.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/BookmarksViewFactory.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/extensions.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/tree/VirtualFileVisitor.kt

//! The Bookmarks tool window: a tree of the lists and their bookmarks, and a preview of the selected one. The popup of the
//! bookmarked lines has the same.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Pixels, Point, Render, Task, WeakEntity,
    Window, div, prelude::*,
};
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts};
use jolt_ui::speed_search::highlight;
use jolt_ui::splitter::Splitter;
use jolt_ui::status_text::{StatusLine, status_lines};
use jolt_ui::tree::{CellState, Tree, TreeEvent, TreeLayout, TreeNode, TreeRow, paint_element};
use jolt_ui::{ActiveTheme as _, PerformAction};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::manager::{BUNDLE, BookmarksManager};
use super::model::{Bookmark, GroupId};
use super::tree::{Known, NodeId, Row, Rows};
use super::{BookmarksEvent, dragging};
use crate::editor_area::EditorArea;
use crate::main_menu::message;
use crate::project_files::{Entry, ProjectFiles};
use crate::project_view::{ProjectView, Sort};
use crate::usage_preview::{Previewed, UsagePreview};

/// The delay of `selectionAlarm`.
const SELECTION_DELAY: Duration = Duration::from_millis(50);
/// The least and the greatest part of the room that the tree takes.
const PROPORTIONS: (f32, f32) = (0.1, 0.9);
/// How many rows Expand All stops at, which folders with everything in them could take forever to reach.
const MOST_EXPANDED: usize = 20_000;

pub(crate) enum BookmarksViewEvent {
    /// Go to a bookmark, or to a file in a bookmarked folder.
    Go(Bookmark),
    /// Shows a file, at a line of it if there is one, without the focus, in the preview tab or not.
    Show {
        path: MachinePathBuf,
        line: Option<usize>,
        preview: bool,
    },
    ContextMenu(Point<Pixels>),
    SelectInProject(MachinePathBuf),
    /// Enter or a double click was for the selected row (`EditSourceListener`).
    EditSource,
}

pub(crate) struct BookmarksView {
    pub(super) rows: Rows,
    pub(super) tree: Entity<Tree<NodeId>>,
    project_view: Entity<ProjectView>,
    files: Entity<ProjectFiles>,
    /// Those that the rows were made from.
    revision: usize,
    /// How the Project view orders files, which those in folders follow.
    order: (Sort, bool),
    preview: Entity<UsagePreview>,
    previews: bool,
    /// The tree is above the preview, not beside it.
    vertical: bool,
    visible: bool,
    /// Whether a row was selected as the view first showed.
    started: bool,
    /// The row that was selected as the first leaf, a folder whose files the worker hasn't told.
    unlisted: Option<NodeId>,
    /// The lists that the tree shows.
    listed: Vec<(GroupId, Vec<Bookmark>)>,
    selection: Option<Task<()>>,
}

impl EventEmitter<BookmarksViewEvent> for BookmarksView {}

impl BookmarksView {
    pub fn new(
        is_popup: bool,
        root: MachinePathBuf,
        area: &Entity<EditorArea>,
        project_view: &Entity<ProjectView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let manager = area.read(cx).bookmarks().clone();
        let rows = Rows { root, manager: manager.clone(), area: area.downgrade(), is_popup };
        let tree = cx.new(|cx| {
            let (painted, measured, searched, colored) = (rows.clone(), rows.clone(), rows.clone(), rows.clone());
            let renderer = move |row: &TreeRow<NodeId>, state: CellState, _: &mut Window, cx: &mut App| {
                let Row { cell, main } = painted.row(&row.id, state.row_height, cx);
                paint_element(highlight(cell, main, state.speed_search.as_deref()))
            };
            let mut tree = Tree::new(TreeLayout::from_theme(cx), renderer, cx)
                .root_handles(true)
                .restores_selection()
                .collapses_moved()
                .scrolls_sideways(false);
            tree.set_multiple_selection(true);
            tree.set_cell_width(move |row, window, cx| measured.row(&row.id, 0., cx).cell.preferred_width(window, cx));
            tree.set_dynamic_search_text(move |id, cx| searched.search_text(id, cx));
            tree.set_row_background(move |id, cx| colored.background(id, cx));
            tree.set_enter_rows(|_| true);
            if !is_popup {
                tree.set_dragging(dragging::dragging(&rows));
            }
            tree
        });
        cx.subscribe(&tree, |this, _, event: &TreeEvent<NodeId>, cx| match event {
            TreeEvent::SelectionChanged(_) => this.selection_changed(cx),
            // Folders read their children as they expand.
            TreeEvent::ExpansionChanged(NodeId::Group(_)) => {}
            TreeEvent::ExpansionChanged(_) => this.rebuild(cx),
            // `registerNavigateOnEnterAction`: a list expands or collapses.
            TreeEvent::Entered(id @ NodeId::Group(_)) => {
                this.tree.update(cx, |tree, cx| tree.toggle(id, cx));
                cx.emit(BookmarksViewEvent::EditSource);
            }
            TreeEvent::Entered(id) | TreeEvent::Activated(id) => this.edit_source(id, cx),
            TreeEvent::ContextMenu { position, .. } => cx.emit(BookmarksViewEvent::ContextMenu(*position)),
            TreeEvent::Opened(_) | TreeEvent::Edited { .. } => {}
        })
        .detach();
        cx.subscribe(&tree, |this, _, drop: &jolt_ui::tree::TreeDrop<NodeId>, cx| dragging::dropped(&this.rows, drop, cx)).detach();
        cx.subscribe(&tree, |this, _, drop: &jolt_ui::tree::FilesDrop<NodeId>, cx| dragging::files_dropped(&this.rows, drop, cx)).detach();
        cx.on_focus(&tree.focus_handle(cx), window, |this, _, cx| this.selection_changed(cx)).detach();
        cx.observe(&manager, |this, _, cx| this.rebuild(cx)).detach();
        let files = area.read(cx).project_files().clone();
        cx.observe(&files, |this, files, cx| {
            if this.revision != files.read(cx).revision() {
                this.rebuild(cx);
                this.select_listed_leaf(cx);
            }
        })
        .detach();
        cx.subscribe(&manager, |this, _, event: &BookmarksEvent, cx| {
            // `ModificationNotifier.selectLater`.
            let BookmarksEvent::Added(group, bookmark) = event;
            if this.visible && !this.rows.is_popup {
                this.rebuild(cx);
                this.select(*group, bookmark.clone(), cx);
            }
        })
        .detach();
        cx.observe(project_view, |this, project_view, cx| {
            let order = project_view.read(cx).order();
            if this.order != order {
                this.order = order;
                this.rebuild(cx);
            }
        })
        .detach();
        let area = area.downgrade();
        let mut this = Self {
            rows,
            tree,
            project_view: project_view.clone(),
            files,
            revision: 0,
            order: project_view.read(cx).order(),
            preview: cx.new(|_| UsagePreview::descriptor(area)),
            previews: false,
            vertical: false,
            visible: is_popup,
            started: false,
            unlisted: None,
            listed: Vec::new(),
            selection: None,
        };
        this.rebuild(cx);
        if is_popup {
            this.start(cx);
        }
        this
    }

    pub(super) fn manager(&self) -> &Entity<BookmarksManager> {
        &self.rows.manager
    }

    /// Whether the tree is scrolled away from its top.
    pub fn is_scrolled(&self, cx: &App) -> bool {
        self.tree.read(cx).is_scrolled()
    }

    /// Whether the tool window shows, and whether at a side, its parts above each other (`BookmarksViewFactory`).
    pub fn set_docked(&mut self, visible: bool, at_side: bool, cx: &mut Context<Self>) {
        if visible && !self.visible {
            self.start(cx);
        }
        self.visible = visible;
        if self.vertical != at_side {
            self.vertical = at_side;
            // `setOrientation`.
            self.show_selected(false, cx);
        }
    }

    /// The first leaf is selected as the view is made.
    fn start(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.started, true) {
            self.select_first_leaf(cx);
        }
    }

    /// `TreeUtil.promiseSelectFirstLeaf`.
    fn select_first_leaf(&mut self, cx: &mut Context<Self>) {
        loop {
            let tree = self.tree.read(cx);
            let (mut above, mut nodes) = (Vec::new(), tree.roots());
            while let Some(first) = nodes.first() {
                above.push(first.id.clone());
                nodes = &first.children;
            }
            let Some(last) = above.last().cloned() else { return };
            let is_leaf = tree.rows().iter().any(|row| row.id == last && row.leaf);
            if is_leaf || !above.iter().any(|id| !tree.is_expanded(id)) {
                self.unlisted = (!is_leaf).then(|| last.clone());
                self.tree.update(cx, |tree, cx| tree.reveal_path(last, cx));
                return;
            }
            self.tree.update(cx, |tree, cx| tree.expand_all_of(above, cx));
            self.rebuild(cx);
        }
    }

    /// Goes on to the first leaf once its folder's files are there, unless another row was selected.
    fn select_listed_leaf(&mut self, cx: &mut Context<Self>) {
        if let Some(folder) = self.unlisted.take()
            && self.selection(cx) == [folder]
        {
            self.select_first_leaf(cx);
        }
    }

    /// Shows the bookmarks there are now.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let groups = self.manager().read(cx).bookmarks().groups();
        let listed: Vec<_> = groups.iter().map(|group| (group.id, group.bookmarks())).collect();
        let moved = moved_lines(&self.listed, &listed);
        self.listed = listed;
        self.tree.update(cx, |tree, _| tree.rename_ids(|id| moved.get(id).cloned()));
        let (nodes, revision) = ProjectFiles::make(&self.files, cx, |folders, missing, cx| {
            let sort = |entries: &mut Vec<&Entry>| self.project_view.read(cx).sort_files(entries);
            self.rows.nodes(self.tree.read(cx).expanded(), &sort, &mut Known { folders, missing }, cx)
        });
        self.revision = revision;
        self.tree.update(cx, |tree, cx| tree.set_roots(nodes, cx));
        cx.notify();
    }

    pub fn document_changed(
        &mut self,
        path: &MachinePath,
        source: &Entity<jolt_editor::Editor>,
        change: &jolt_editor::DocumentChange,
        cx: &mut App,
    ) {
        self.preview.update(cx, |preview, cx| preview.document_changed(path, source, change, cx));
    }

    // Selecting.

    /// The selected rows.
    pub(crate) fn selection(&self, cx: &App) -> Vec<NodeId> {
        self.tree.read(cx).selection().into_iter().cloned().collect()
    }

    /// The selected row, if it is the only one (`selectedNode`).
    pub(super) fn selected(&self, cx: &App) -> Option<NodeId> {
        match self.selection(cx).as_mut_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// The files and folders that are selected (`VIRTUAL_FILE_ARRAY`).
    pub(crate) fn selected_files(&self, cx: &App) -> Vec<MachinePathBuf> {
        let mut files: Vec<MachinePathBuf> = Vec::new();
        for file in self.selection(cx).iter().filter_map(NodeId::file) {
            if !files.iter().any(|other| other == file) {
                files.push(file.to_path_buf());
            }
        }
        files
    }

    pub(crate) fn popup_location(&self, cx: &App) -> Option<Point<Pixels>> {
        self.tree.read(cx).popup_location()
    }

    /// Selects a list, or a bookmark in one (`GroupBookmarkVisitor`).
    pub(super) fn select(&mut self, group: GroupId, bookmark: Option<Bookmark>, cx: &mut Context<Self>) {
        let id = match bookmark {
            Some(bookmark) => NodeId::Bookmark(group, bookmark),
            None => return self.select_centered(NodeId::Group(group), cx),
        };
        let tree = self.tree.read(cx);
        let Some(list) = tree.roots().iter().find(|node| node.id == NodeId::Group(group)) else { return };
        let holds = |node: &TreeNode<NodeId>| node.id == id || node.children.iter().any(|child| child.id == id);
        let Some(place) = list.children.iter().position(holds) else { return };
        // The visitor goes into all that comes before the bookmark, which `TreeUtil.promiseMakeVisible` expands.
        let before = list.children[..place].iter().filter(|node| !node.leaf && !tree.is_expanded(&node.id));
        let before: Vec<_> = before.map(|node| node.id.clone()).collect();
        if !before.is_empty() {
            self.tree.update(cx, |tree, cx| tree.expand_all_of(before, cx));
            self.rebuild(cx);
        }
        self.tree.update(cx, |tree, cx| tree.select_visible_path(id, cx));
    }

    fn select_centered(&mut self, id: NodeId, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| {
            if tree.contains(&id) {
                tree.select_path_in_middle(id, cx);
            }
        });
    }

    /// Whether a bookmark is the file or a line of it, or a folder it is in (`BookmarksSelectInTarget.canSelect`).
    pub(crate) fn has_file(&self, file: &MachinePath) -> bool {
        self.listed.iter().flat_map(|(_, bookmarks)| bookmarks).any(|bookmark| match bookmark {
            Bookmark::File(path) => file.starts_with(path),
            Bookmark::Line(line) => line.path == file,
            Bookmark::Invalid(_) => false,
        })
    }

    /// Selects a file's row, expanding the folders it is in.
    pub(crate) fn select_file(&mut self, file: &MachinePath, cx: &mut Context<Self>) {
        self.started = true;
        loop {
            let tree = self.tree.read(cx);
            match find_file(tree.roots(), file) {
                Some(id) if id.file() == Some(file) => return self.select_centered(id, cx),
                Some(folder) if !tree.is_expanded(&folder) => {
                    self.tree.update(cx, |tree, cx| tree.expand_all_of([folder], cx));
                    self.rebuild(cx);
                }
                _ => return,
            }
        }
    }

    /// `goNextOccurence` and `goPreviousOccurence`.
    pub(super) fn go_to_occurrence(&mut self, forward: bool, cx: &mut Context<Self>) {
        let from = self.selected(cx).and_then(|id| id.occurrence());
        let next = self.manager().read(cx).bookmarks().next_occurrence(forward, from.as_ref());
        if let Some(next) = next {
            self.select(next.group, Some(next.bookmark.clone()), cx);
            cx.emit(BookmarksViewEvent::Go(next.bookmark));
        }
    }

    pub(super) fn expand_all(&mut self, cx: &mut Context<Self>) {
        loop {
            let before = self.tree.read(cx).rows().len();
            self.tree.update(cx, |tree, cx| tree.expand_all(cx));
            self.rebuild(cx);
            let now = self.tree.read(cx).rows().len();
            if now == before || now > MOST_EXPANDED {
                return;
            }
        }
    }

    // What is selected shows.

    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        self.selection = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SELECTION_DELAY).await;
            this.update(cx, |this, cx| this.show_selected(true, cx)).ok();
        }));
        cx.notify();
    }

    /// An option that says how the selected bookmark shows was changed.
    pub(super) fn option_changed(&mut self, cx: &mut Context<Self>) {
        self.selection_changed(cx);
    }

    /// Whether a selected bookmark can open in an editor tab (`openInPreviewTab.isEnabled`).
    pub(super) fn opens_in_tab(&self, cx: &App) -> bool {
        !self.rows.is_popup && (self.vertical || !self.manager().read(cx).bookmarks().view.show_preview)
    }

    /// Whether what is selected is previewed beside the tree (`showPreview`).
    pub(crate) fn shows_preview(&self, cx: &App) -> bool {
        self.manager().read(cx).bookmarks().view.show_preview
    }

    pub(crate) fn is_vertical(&self) -> bool {
        self.vertical
    }

    /// `selectionChanged`: previews what is selected, or opens it if `auto_scroll`.
    fn show_selected(&mut self, auto_scroll: bool, cx: &mut Context<Self>) {
        let place = self.selected(cx).and_then(|id| place_of(&id, &self.rows, cx));
        let in_tab = self.opens_in_tab(cx);
        let previewed = match &place {
            Some((path, line)) if !in_tab => Previewed::Place(Arc::new(path.clone()), *line),
            _ => Previewed::Nothing,
        };
        self.previews = previewed != Previewed::Nothing;
        let area = self.rows.area.upgrade().filter(|_| self.previews);
        let buffers = area.map(|area| area.read(cx).buffers(cx)).unwrap_or_default();
        self.preview.update(cx, |preview, cx| preview.show(previewed, buffers, cx));
        cx.notify();
        let preview = cx.try_global::<jolt_settings::PreviewTabs>().is_some_and(|tabs| tabs.0);
        let auto_scroll = auto_scroll && (preview || self.manager().read(cx).bookmarks().view.autoscroll_to_source);
        if let (Some((path, line)), true, true) = (place, in_tab, auto_scroll) {
            cx.emit(BookmarksViewEvent::Show { path, line, preview });
        }
    }

    /// Goes to what a row is about, as Enter, a double click and Jump to Source do.
    pub(super) fn edit_source(&mut self, id: &NodeId, cx: &mut Context<Self>) {
        match id {
            NodeId::Bookmark(_, bookmark) => cx.emit(BookmarksViewEvent::Go(bookmark.clone())),
            NodeId::Child { path, is_dir: false, .. } => cx.emit(BookmarksViewEvent::Go(Bookmark::File(path.clone()))),
            _ => {}
        }
        cx.emit(BookmarksViewEvent::EditSource);
    }

    fn save_proportion(&mut self, proportion: f32, cx: &mut Context<Self>) {
        let (proportion, is_popup) = (proportion.clamp(PROPORTIONS.0, PROPORTIONS.1), self.rows.is_popup);
        self.manager().clone().update(cx, |manager, cx| {
            manager.change_view(cx, |view| match is_popup {
                true => view.proportion_popup = proportion,
                false => view.proportion_view = proportion,
            })
        });
    }

    /// `StatusText.initialize`.
    fn empty_text(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view: WeakEntity<Self> = cx.weak_entity();
        jolt_ui::size_aware(move |size, window, cx| {
            let text = |key: &str| message(BUNDLE, key, &[], cx);
            let add = match ActionShortcuts::text("ToggleBookmark", cx) {
                Some(shortcut) => message(BUNDLE, "status.text.add.bookmark.with.shortcut", &[&shortcut], cx),
                None => text("status.text.add.bookmark"),
            };
            let create = message("messages.ActionsBundle", "action.BookmarksView.Create.text", &[], cx);
            let create_list = move |window: &mut Window, cx: &mut App| {
                view.update(cx, |view, cx| view.perform("BookmarksView.Create", window, cx)).ok();
            };
            let lines = vec![
                StatusLine::text(text("status.text.no.bookmarks.added"), cx),
                StatusLine::text(add, cx),
                StatusLine::text(text("status.text.add.bookmark.next.line"), cx),
                StatusLine::link(create, create_list, cx),
                StatusLine::text("", cx),
                // The web help, which Jolt has none of.
                StatusLine::link(text("status.text.context.help"), |_, _| {}, cx).with_icon("expui/general/questionMark.svg"),
            ];
            status_lines(lines, size.map(f32::from), true, window, cx)
        })
    }
}

/// The file that a row can open, and its line (`toOpenFileDescriptor`).
fn place_of(id: &NodeId, rows: &Rows, cx: &App) -> Option<(MachinePathBuf, Option<usize>)> {
    match id {
        NodeId::Bookmark(_, Bookmark::Line(line)) => Some((line.path.clone(), Some(line.line))),
        NodeId::Bookmark(_, Bookmark::File(path)) if !rows.is_folder(path, cx) => Some((path.clone(), None)),
        NodeId::Child { path, is_dir: false, .. } => Some((path.clone(), None)),
        _ => None,
    }
}

/// The row of `file`, or the folder to look for it in.
fn find_file(nodes: &[TreeNode<NodeId>], file: &MachinePath) -> Option<NodeId> {
    nodes.iter().find_map(|node| match node.id.file() {
        None => find_file(&node.children, file),
        Some(path) if path == file => Some(node.id.clone()),
        Some(path) if file.starts_with(path) && node.children.is_empty() => Some(node.id.clone()),
        Some(path) if file.starts_with(path) => find_file(&node.children, file),
        Some(_) => None,
    })
}

/// The rows of lines that moved as their file was edited, by what they were.
fn moved_lines(before: &[(GroupId, Vec<Bookmark>)], after: &[(GroupId, Vec<Bookmark>)]) -> HashMap<NodeId, NodeId> {
    let mut moved = HashMap::new();
    for (group, old) in before {
        let Some((_, new)) = after.iter().find(|(id, new)| id == group && new.len() == old.len()) else { continue };
        for (was, is) in old.iter().zip(new) {
            // Not where the list was only put in another order.
            if was.is_line() && is.is_line() && was.path() == is.path() && !new.contains(was) && !old.contains(is) {
                moved.insert(NodeId::Bookmark(*group, was.clone()), NodeId::Bookmark(*group, is.clone()));
            }
        }
    }
    moved
}

impl Focusable for BookmarksView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

/// The actions with another's shortcut (`use-shortcut-of`) that no menu of the frame has.
const KEYS: [&str; 2] = ["BookmarksView.Rename", "BookmarksView.Delete"];

impl Render for BookmarksView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_empty = self.tree.read(cx).rows().is_empty();
        // The islands and tool windows are behind it elsewhere.
        let background = self.rows.is_popup.then(|| jolt_ui::current_theme::tree::background(cx.theme()));
        let tree = div()
            .size_full()
            .relative()
            .when_some(background, Styled::bg)
            .child(self.tree.clone())
            .when(is_empty, |d| d.child(div().absolute().top_0().left_0().size_full().child(self.empty_text(cx))));
        let content = if self.previews {
            let (view, state) = (cx.weak_entity(), &self.manager().read(cx).bookmarks().view);
            let proportion = if self.rows.is_popup { state.proportion_popup } else { state.proportion_view };
            Splitter::new("bookmarks-splitter", self.vertical, proportion.clamp(PROPORTIONS.0, PROPORTIONS.1), tree, self.preview.clone())
                .on_moved(move |proportion, cx| {
                    view.update(cx, |this, cx| this.save_proportion(proportion, cx)).ok();
                })
                .into_any_element()
        } else {
            tree.into_any_element()
        };
        div()
            .size_full()
            .on_action(cx.listener(|this, action: &PerformAction, window, cx| {
                // The preview is an editor of its own, with its own actions.
                let in_tree = this.focus_handle(cx).is_focused(window);
                if !in_tree || !this.perform(&action.id, window, cx) {
                    cx.propagate();
                }
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let id = KEYS.into_iter().find(|id| ActionKeystrokes::matches(id, &event.keystroke, cx));
                if let Some(id) = id
                    && this.focus_handle(cx).is_focused(window)
                    && this.perform(id, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .child(content)
    }
}
