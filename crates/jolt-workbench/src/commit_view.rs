// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ChangesViewManager.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ChangesViewCommitPanelSplitter.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesTreeCellRenderer.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserNode.java
// - platform/vcs-impl/src/com/intellij/vcs/commit/NonModalCommitPanel.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/CommitActionsPanel.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/ToggleAmendCommitModeAction.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/CommitStatusPanel.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/CommitLegendPanel.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/HoverChangesTree.kt
// - platform/util/ui/src/com/intellij/ui/SmartExpander.java
// - plugins/git4idea/backend/src/index/ui/GitStagePanel.kt
// - plugins/git4idea/backend/src/index/actions/StagingAreaOperation.kt

//! The Commit tool window (`ChangesViewManager` with the non-modal commit panel): a toolbar, the
//! local changes as a tree with inclusion check boxes, and under a splitter the amend option,
//! the commit message and the commit buttons. With the staging area enabled it shows the staging
//! area instead (`GitStagePanel`): the staged and unstaged changes, staged and unstaged from the
//! tree, and the commit takes what is staged.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, Focusable as _, FontWeight, Global, Hsla,
    InteractiveElement as _, IntoElement, ParentElement, Render, SharedString, Styled, Window, canvas, div, px,
};
use jolt_editor::{Document, Editor};
use jolt_git::{FileStatus, Repository, Status, StatusRecord};
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::button::Button;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::colored_text::{ColoredCell, Fragment, fragments};
use jolt_ui::current_theme::{action_button, tree, window as window_theme};
use jolt_ui::focus_scope::focus_scope;
use jolt_ui::icons::general;
use jolt_ui::popup_window;
use jolt_ui::tree::CellPainter;
use jolt_ui::tree::{CellState, Tree, TreeEvent, TreeLayout, TreeNode, TreeRow};
use jolt_ui::unported::Unported as _;
use jolt_ui::{ActionButton, ActiveTheme, FontMetrics, icon};

use crate::changes_comparator::compare_paths;
use crate::commit_input_border::{self, commit_input_border};
use crate::project_view::{OpenFile, file_icon_for};
use crate::stage_tree::{self, Kind, NodeId, Operation, files_count};

/// `ChangesViewCommitPanelSplitter`: the changes take this much of the height.
const PROPORTION: f32 = 0.6;
/// The staging area's splitter (`git.stage.tree.message.splitter`, vertical).
const STAGE_PROPORTION: f32 = 0.7;
/// The amend option's panel and the history button in the toolbar left of the commit legend (`CommitStatusPanel`).
const STATUS_TOOLBAR_CONTENT: f32 = 170. + jolt_ui::action_toolbar::BUTTON_WIDTH;
/// The hover button's cell at a row's right end (`HoverChangesTree.getComponentWidth`): the icon
/// and 2 pixels, the tree having no transparent scroll bar.
const HOVER_ICON_WIDTH: f32 = 16. + 2.;
/// The commit panel's insets (`NonModalCommitPanel`'s `UISpec`).
struct CommitPanelInsets {
    /// `BASE_LEFT_RIGHT_INSET`.
    base: f32,
    /// `COMMIT_MESSAGE_LEFT_RIGHT_GAP` and `COMMIT_MESSAGE_TOP_BOTTOM_GAP`, with the message's own border.
    message_x: f32,
    message_y: f32,
    /// `statusPanelBorder`'s left inset.
    status_left: f32,
}

impl CommitPanelInsets {
    fn of(theme: &jolt_ui::Theme) -> Self {
        let base = if theme.is_compact() { 6. } else { 12. };
        let check_box = theme.defaults().insets("CheckBox.borderInsets").map_or(0, |insets| insets.left) as f32;
        let toolbar = jolt_ui::action_toolbar::insets(theme).left;
        Self {
            base,
            message_x: base + 2.,
            message_y: if theme.is_compact() { 4. } else { 6. },
            status_left: (base - toolbar - check_box).max(0.),
        }
    }
}

/// `actionPanelBorder`: above and below the buttons, and how much nearer to the side they start for the buttons' own inset.
const ACTIONS_INSET_Y: f32 = 3.;
const ACTIONS_BUTTON_INSET: f32 = 3.;
/// `NonModalCommitPanel`: `mainPanel.withMinimumHeight(120)`, which the splitter keeps.
const COMMIT_PANEL_MINIMUM_HEIGHT: f32 = 120.;
/// The changes' minimum height, which the splitter keeps too: the toolbar's
/// (`AutoLayoutStrategy.calcMinimumSize`) over the tree's panel, its 1 pixel top border and the
/// scroll pane's (`ScrollPaneLayout.minimumLayoutSize`): the viewport's 4 (`ViewportLayout`), at
/// least the vertical scroll bar's 5 (`JScrollBar.getMinimumSize`), and the horizontal scroll bar's
/// thickness.
fn changes_minimum_height(theme: &jolt_ui::Theme) -> f32 {
    jolt_ui::action_toolbar::minimum_height(theme) + 1. + 5. + f32::from(jolt_ui::scrollbar::THICKNESS)
}

/// What a refresh read: the changes, or the staging area's records.
enum Refreshed {
    Status(Status),
    Records(Vec<StatusRecord>),
}

/// A node of the changes tree.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Node {
    /// The default changelist, "Changes".
    Changes,
    UnversionedFiles,
    Change(PathBuf),
    Unversioned(PathBuf),
}

/// The version control options the workbench follows, set from the Git settings
/// (`GitVcsApplicationSettings`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VcsSettings {
    /// "Enable staging area": the Commit tool window shows the staging area.
    pub staging_area: bool,
}

impl Global for VcsSettings {}

impl VcsSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
}

/// The staging area's model (`GitStageTree`'s).
#[derive(Default)]
struct Stage {
    records: Vec<StatusRecord>,
    nodes: Vec<stage_tree::Node>,
    /// The nodes' texts for the tree's speed search.
    search_texts: stage_tree::SearchTexts,
}

pub struct CommitView {
    root: PathBuf,
    repository: Option<Repository>,
    /// Whether the staging area is shown (`GitStagingAreaCommitMode`).
    staging: bool,
    status: Status,
    stage: Stage,
    error: Option<SharedString>,
    /// The files included in the commit, by path from the root.
    included: HashSet<PathBuf>,
    /// The changes tree (`ChangesListView`) and the staging area's (`GitStageTree`).
    changes_tree: Entity<Tree<Node>>,
    stage_tree: Entity<Tree<NodeId>>,
    amend: bool,
    message: Entity<Editor>,
    /// For whether the focus is anywhere in the view.
    scope: gpui::FocusHandle,
    _keys: gpui::Subscription,
    /// The view's size at the last layout: the width for the commit legend, the height for the
    /// splitter.
    width: f32,
    height: f32,
    /// The file of the last active editor (`LAST_ACTIVE_FILE_EDITOR`), for locating it.
    last_active_file: Option<PathBuf>,
}

impl EventEmitter<OpenFile> for CommitView {}

/// Emitted for a right click on a node of the changes tree, which selected it.
pub struct ShowChangesMenu {
    pub position: gpui::Point<gpui::Pixels>,
}

impl EventEmitter<ShowChangesMenu> for CommitView {}

/// Emitted for a right click on a node of the staging area's tree, which selected it.
pub struct ShowStageMenu {
    pub position: gpui::Point<gpui::Pixels>,
}

impl EventEmitter<ShowStageMenu> for CommitView {}

/// Emitted to compare changes' revisions in the editor (`ShowDiffAction`): the chain of changes
/// and the one to show first.
pub struct ShowDiff(pub Vec<crate::change_diff::ChangeRequest>, pub usize);

impl EventEmitter<ShowDiff> for CommitView {}

/// Emitted as the tree's selection or changes change, for its diff preview to follow while it is
/// open (`TreeHandlerDiffRequestProcessor`'s `ON_SELECTION_CHANGE` and `ON_MODEL_CHANGE`): the
/// chain and the change to show, as Show Diff would.
pub struct PreviewChange(pub Vec<crate::change_diff::ChangeRequest>, pub usize);

impl EventEmitter<PreviewChange> for CommitView {}

/// Emitted to roll back changes (`RollbackAction`): the files from the repository root that the
/// Rollback Changes dialog includes.
pub struct Rollback(pub Vec<PathBuf>);

impl EventEmitter<Rollback> for CommitView {}

/// Emitted after Commit and Push committed (`GitCommitAndPushExecutor`): the push dialog opens.
pub struct PushAfterCommit;

impl EventEmitter<PushAfterCommit> for CommitView {}

impl gpui::Focusable for CommitView {
    /// The tree shown (`ChangesViewPanel.getPreferredFocusableComponent`).
    fn focus_handle(&self, cx: &gpui::App) -> gpui::FocusHandle {
        if self.staging { self.stage_tree.focus_handle(cx) } else { self.changes_tree.focus_handle(cx) }
    }
}

impl CommitView {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| {
            let mut editor = Editor::new(Arc::new(Document::from_text("")), window, cx);
            editor.set_embedded("Commit Message", cx);
            // `CommitMessage`'s `EditorTextField`: a one-pixel caret (`setupTextFieldEditor`).
            editor.set_line_cursor_width(1., cx);
            editor
        });
        cx.observe_global::<VcsSettings>(|this, cx| {
            let staging = VcsSettings::get(cx).staging_area;
            if staging != this.staging {
                this.staging = staging;
                this.refresh(cx);
            }
        })
        .detach();
        let view = cx.weak_entity();
        let repository_root = Repository::locate(&root).map_or_else(|| root.clone(), |repository| repository.root().to_path_buf());
        let stage = Stage::default();
        let changes_layout = TreeLayout::from_theme(cx);
        let changes_tree = cx.new(|cx| {
            let width_view = view.clone();
            let view = view.clone();
            let renderer = move |row: &TreeRow<Node>, state: CellState, _: &mut Window, cx: &mut App| match view.upgrade() {
                Some(view) => view.read(cx).change_cell(&row.id, state, view.downgrade(), cx),
                None => jolt_ui::tree::paint_nothing(),
            };
            // `ChangesTree` doesn't scroll sideways to a row.
            let mut tree = Tree::new(changes_layout, renderer, cx).scrolls_sideways(false);
            tree.set_cell_width(move |row, window, cx| {
                width_view.upgrade().map_or(0., |view| view.read(cx).change_cell_width(&row.id, window, cx))
            });
            tree.expand_all_of([Node::Changes], cx);
            // `ChangesTree`'s speed search (`TO_TEXT_CONVERTER`): a changelist's and a tag's names, a
            // change's file name, an unversioned file's path from the home folder (a path node with
            // no folder above it).
            let search_root = repository_root.clone();
            tree.set_search_text(move |node: &Node| match node {
                Node::Changes => "Changes".to_owned(),
                Node::UnversionedFiles => "Unversioned Files".to_owned(),
                Node::Change(path) => path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
                Node::Unversioned(path) => crate::project_widget::path_to_display(&search_root.join(path)),
            });
            tree
        });
        // A double click or Enter on a change opens the diff preview
        // (`CommitChangesViewWithToolbarPanel.handleEnterOrDoubleClick` with
        // `SHOW_EDITOR_PREVIEW_ON_DOUBLE_CLICK`, on by default).
        cx.subscribe(&changes_tree, |this, _, event: &TreeEvent<Node>, cx| match event {
            TreeEvent::Activated(Node::Change(_) | Node::Unversioned(_)) => this.show_diff(cx),
            TreeEvent::SelectionChanged(_) => this.update_preview(cx),
            TreeEvent::ContextMenu { position, .. } => cx.emit(ShowChangesMenu { position: *position }),
            _ => {}
        })
        .detach();
        let stage_layout = TreeLayout::from_theme(cx);
        let stage_tree = cx.new(|cx| {
            let width_view = view.clone();
            let view = view.clone();
            let renderer = move |row: &TreeRow<NodeId>, state: CellState, window: &mut Window, cx: &mut App| match view.upgrade() {
                Some(view) => view.read(cx).stage_cell(&row.id, state, view.downgrade(), window, cx),
                None => jolt_ui::tree::paint_nothing(),
            };
            let mut tree = Tree::new(stage_layout, renderer, cx).smart_expander(true).scrolls_sideways(false);
            tree.set_cell_width(move |row, window, cx| {
                width_view.upgrade().map_or(0., |view| view.read(cx).stage_cell_width(&row.id, window, cx))
            });
            // `GitStageTree`'s speed search (`ChangesTree`'s, by the nodes' texts).
            let texts = stage.search_texts.clone();
            tree.set_search_text(move |id: &NodeId| texts.borrow().get(id).cloned().unwrap_or_default());
            tree
        });
        // `GitStageEditorDiffPreview.isPreviewOnDoubleClick` and `isPreviewOnEnter`.
        cx.subscribe(&stage_tree, |this, _, event: &TreeEvent<NodeId>, cx| match event {
            TreeEvent::Activated(NodeId::File(..)) => {
                let (chain, index) = this.preview_chain(cx);
                if !chain.is_empty() {
                    cx.emit(ShowDiff(chain, index));
                }
            }
            TreeEvent::SelectionChanged(_) => this.update_preview(cx),
            TreeEvent::ContextMenu { position, .. } => cx.emit(ShowStageMenu { position: *position }),
            _ => {}
        })
        .detach();
        // `DefaultCommitAction` with `DEFAULT_COMMIT_ACTION_SHORTCUT`, registered on the view: a component's custom shortcuts
        // go before the keymap's actions on the same keys, here the message's Split Line.
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let pressed = &event.keystroke;
            let modifiers = pressed.modifiers;
            let one = (modifiers.control != (modifiers.platform && cfg!(target_os = "macos"))) && !modifiers.alt && !modifiers.shift;
            if pressed.key != "enter" || !one || popup_window::owns_popup(window.window_handle().window_id()) {
                return;
            }
            let commit = |this: &mut Self, cx: &mut Context<Self>| {
                let takes = this.is_commit_button_default(window, cx);
                if takes {
                    this.commit(window, cx);
                }
                takes
            };
            if this.update(cx, commit).unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        let mut view = Self {
            repository: Repository::discover(&root),
            root,
            staging: VcsSettings::get(cx).staging_area,
            status: Status::default(),
            stage,
            error: None,
            included: HashSet::new(),
            changes_tree,
            stage_tree,
            amend: false,
            message,
            scope: cx.focus_handle(),
            _keys: keys,
            width: 0.,
            height: 0.,
            last_active_file: None,
        };
        view.refresh(cx);
        view
    }

    /// Reads the repository's status again (`ChangesView.Refresh`), off the main thread: the
    /// changes, or the staging area's records.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // There is one once the project is trusted, or `git init` made it.
        self.repository = self.repository.take().or_else(|| Repository::discover(&self.root));
        let Some(repository) = self.repository.clone() else { return };
        let staging = self.staging;
        let task = cx.background_spawn(async move {
            if staging { repository.status_records().map(Refreshed::Records) } else { repository.status().map(Refreshed::Status) }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                let root = this.repository.as_ref().map(|repository| repository.root().to_path_buf()).unwrap_or_default();
                match &result {
                    Ok(Refreshed::Status(status)) => {
                        let changed = status.changes.iter().map(|change| (root.join(&change.path), Some(change.status)));
                        let unversioned = status.unversioned.iter().map(|path| (root.join(path), None));
                        cx.set_global(FileStatuses(changed.chain(unversioned).collect()));
                    }
                    Ok(Refreshed::Records(records)) => {
                        let statuses = records.iter().map(|record| {
                            let status = if record.is_untracked() { None } else { record.staged_status().or(record.unstaged_status()) };
                            (root.join(&record.path), status)
                        });
                        cx.set_global(FileStatuses(statuses.collect()));
                    }
                    Err(_) => {}
                }
                match result {
                    Ok(Refreshed::Status(status)) => {
                        // Files that no longer change leave the commit.
                        let present: HashSet<&PathBuf> =
                            status.changes.iter().map(|change| &change.path).chain(&status.unversioned).collect();
                        this.included.retain(|path| present.contains(path));
                        this.status = status;
                        this.error = None;
                    }
                    Ok(Refreshed::Records(records)) => {
                        this.error = None;
                        this.set_records(records, cx);
                    }
                    Err(error) => this.error = Some(error.to_string().into()),
                }
                this.rebuild_trees(cx);
                this.update_preview(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The chain the diff preview shows: the changes tree's (`diff_chain`) or the staging tree's
    /// selected files.
    fn preview_chain(&self, cx: &App) -> (Vec<crate::change_diff::ChangeRequest>, usize) {
        if self.staging {
            let chain =
                self.stage_selection(cx).iter().filter_map(|(kind, status, path)| self.stage_request(*kind, *status, path)).collect();
            return (chain, 0);
        }
        let files = self.changes_tree.read(cx).selected().map(|node| self.files(node)).unwrap_or_default();
        self.diff_chain(&files)
    }

    /// Lets the diff preview follow the tree, if it is open.
    fn update_preview(&mut self, cx: &mut Context<Self>) {
        let (chain, index) = self.preview_chain(cx);
        cx.emit(PreviewChange(chain, index));
    }

    /// A path from the repository root as an absolute path.
    /// Tells the view the last active editor's file.
    pub fn set_last_active_file(&mut self, file: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.last_active_file != file {
            self.last_active_file = file;
            cx.notify();
        }
    }

    /// `ChangesViewManager.selectFile`.
    pub fn select_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(node) = self.node_of(path) {
            self.changes_tree.update(cx, |tree, cx| tree.reveal_path(node, cx));
        }
    }

    /// The changes tree's node of the last active editor's file, if it has one.
    fn locatable(&self) -> Option<Node> {
        self.node_of(self.last_active_file.as_ref()?)
    }

    fn node_of(&self, path: &Path) -> Option<Node> {
        let root = self.absolute(Path::new(""));
        let relative = path.strip_prefix(&root).ok()?;
        if self.status.changes.iter().any(|change| change.path == relative) {
            return Some(Node::Change(relative.to_path_buf()));
        }
        self.status.unversioned.iter().any(|path| path == relative).then(|| Node::Unversioned(relative.to_path_buf()))
    }

    fn absolute(&self, path: &Path) -> PathBuf {
        match &self.repository {
            Some(repository) => repository.root().join(path),
            None => self.root.join(path),
        }
    }

    /// Rebuilds the staging tree (`GitStageTree.rebuildTree`). A kind that gets files expands
    /// (`GitStageTreeStateStrategy`), with the tree's `SmartExpander`; the rest keeps its state.
    fn set_records(&mut self, records: Vec<StatusRecord>, cx: &mut Context<Self>) {
        let module = self
            .repository
            .as_ref()
            .and_then(|repository| self.root.strip_prefix(repository.root()).ok())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let name = self.root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let before: HashSet<Kind> = self.stage.nodes.iter().filter(|node| !node.is_leaf()).map(|node| node.id.kind()).collect();
        self.stage.nodes = stage_tree::build(&records, &module, &name);
        let root = self.absolute(Path::new(""));
        stage_tree::fill_search_texts(&self.stage.search_texts, &self.stage.nodes, &root, &module, false);
        self.stage.records = records;
        let new: Vec<NodeId> = self
            .stage
            .nodes
            .iter()
            .filter(|node| !node.is_leaf() && !before.contains(&node.id.kind()))
            .map(|node| node.id.clone())
            .collect();
        self.rebuild_trees(cx);
        self.stage_tree.update(cx, |tree, cx| {
            for id in new {
                tree.set_expanded(id, true, cx);
            }
        });
    }

    /// Gives both trees their structure and their empty text (`ChangesTree`'s `StatusText`).
    fn rebuild_trees(&mut self, cx: &mut Context<Self>) {
        let empty_text: SharedString = match &self.error {
            Some(error) => error.clone(),
            None if self.repository.is_none() => "No version control".into(),
            // `stage.default.status`.
            None if self.staging => "Nothing to commit, working tree is clean".into(),
            None => "No changes".into(),
        };
        let stage_roots = stage_tree::tree_nodes(&self.stage.nodes);
        self.stage_tree.update(cx, |tree, cx| {
            tree.set_roots(stage_roots, cx);
            tree.set_empty_text(Some(empty_text.clone()), cx);
        });
        let mut roots = Vec::new();
        let mut changes: Vec<&jolt_git::Change> = self.status.changes.iter().collect();
        changes.sort_by(|a, b| compare_paths(&a.path, false, &b.path, false, true));
        // `TreeModelBuilder.setChangeLists`: the default changelist's node shows even with no
        // changes in it, a leaf then, as Swing's tree model takes a node without children.
        if self.repository.is_some() {
            roots.push(if changes.is_empty() {
                TreeNode::leaf(Node::Changes)
            } else {
                TreeNode::branch(Node::Changes, changes.iter().map(|change| TreeNode::leaf(Node::Change(change.path.clone()))).collect())
            });
        }
        if !self.status.unversioned.is_empty() {
            let mut files: Vec<&PathBuf> = self.status.unversioned.iter().collect();
            files.sort_by(|a, b| compare_paths(a, false, b, false, true));
            roots.push(TreeNode::branch(
                Node::UnversionedFiles,
                files.into_iter().map(|path| TreeNode::leaf(Node::Unversioned(path.clone()))).collect(),
            ));
        }
        self.changes_tree.update(cx, |tree, cx| {
            tree.set_roots(roots, cx);
            tree.set_empty_text(Some(empty_text), cx);
        });
    }

    /// Stages or unstages files (`performStageOperation`), off the main thread, then reads the
    /// state again.
    fn perform(&mut self, operation: Operation, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(repository) = self.repository.clone() else { return };
        if paths.is_empty() {
            return;
        }
        let task = cx.background_spawn(async move {
            match operation {
                Operation::Add => repository.add(&paths),
                Operation::Reset => repository.reset(&paths),
                Operation::Revert => repository.revert_unstaged(&paths),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if let Err(error) = result {
                    log::error!("{error}");
                    this.error = Some(error.to_string().into());
                }
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    /// `GitStageTrackedAction`: stages every tracked file with unstaged changes.
    fn stage_tracked(&mut self, cx: &mut Context<Self>) {
        let paths =
            self.stage.records.iter().filter(|record| record.unstaged_status().is_some()).map(|record| record.path.clone()).collect();
        self.perform(Operation::Add, paths, cx);
    }

    /// `GitStashSilentlyAction`: stashes the changes without asking.
    fn stash(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository.clone() else { return };
        let task = cx.background_spawn(async move { repository.stash() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if let Err(error) = result {
                    log::error!("{error}");
                }
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    /// The changes the commit takes, for its legend (`ChangeInfoCalculator`): added, modified and
    /// deleted files, and the unversioned files it adds.
    fn legend_counts(&self) -> (usize, usize, usize, usize) {
        let statuses: Vec<FileStatus> = if self.staging {
            self.stage.records.iter().filter_map(StatusRecord::staged_status).collect()
        } else {
            self.status.changes.iter().filter(|change| self.included.contains(&change.path)).map(|change| change.status).collect()
        };
        let count = |status| statuses.iter().filter(|&&s| s == status).count();
        let unversioned =
            if self.staging { 0 } else { self.status.unversioned.iter().filter(|path| self.included.contains(*path)).count() };
        (count(FileStatus::Added), count(FileStatus::Modified), count(FileStatus::Deleted), unversioned)
    }

    /// The changes tree's selection for its popup menu: the node and its files, as absolute paths.
    pub(crate) fn changes_selection(&self, cx: &App) -> Option<(crate::context_menus::ChangesNode, Vec<PathBuf>)> {
        use crate::context_menus::ChangesNode;
        let node = self.changes_tree.read(cx).selected()?.clone();
        let kind = match &node {
            Node::Changes => ChangesNode::Changelist,
            Node::UnversionedFiles => ChangesNode::UnversionedGroup,
            Node::Change(path) => ChangesNode::Change {
                deleted: self.status.changes.iter().any(|change| &change.path == path && change.status == FileStatus::Deleted),
            },
            Node::Unversioned(_) => ChangesNode::Unversioned,
        };
        Some((kind, self.files(&node).iter().map(|path| self.absolute(path)).collect()))
    }

    /// The staging tree's selection for its popup menu: the files under the selected node, each
    /// with the kind it is listed as and its path from the repository root.
    pub(crate) fn stage_selection(&self, cx: &App) -> Vec<(Kind, Option<FileStatus>, PathBuf)> {
        let Some(id) = self.stage_tree.read(cx).selected() else { return Vec::new() };
        let Some(node) = stage_tree::find(&self.stage.nodes, id) else { return Vec::new() };
        node.all_files().into_iter().map(|file| (file.kind, file.status, file.path.clone())).collect()
    }

    /// Runs a staging area operation on files from the repository root, as the staging tree's
    /// hover buttons do.
    pub(crate) fn stage_operation(&mut self, operation: Operation, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.perform(operation, paths, cx);
    }

    /// The comparison of a file in the changes tree, from the repository root
    /// (`ChangeDiffRequestProducer`): its change against `HEAD`, or its unversioned content.
    pub(crate) fn change_request(&self, path: &Path) -> Option<crate::change_diff::ChangeRequest> {
        let repository = self.repository.as_ref()?;
        if let Some(change) = self.status.changes.iter().find(|change| change.path == path) {
            let mut request = crate::change_diff::ChangeRequest::local(repository.root(), change, repository.head().as_deref());
            request.included = Some(self.included.contains(path));
            return Some(request);
        }
        self.status.unversioned.iter().any(|p| p == path).then(|| crate::change_diff::ChangeRequest::unversioned(repository.root(), path))
    }

    /// The comparison of a file in the staging tree (`createTwoSidesDiffRequestProducer`):
    /// staged against `HEAD`, unstaged against the index, or an untracked file's content.
    pub(crate) fn stage_request(&self, kind: Kind, status: Option<FileStatus>, path: &Path) -> Option<crate::change_diff::ChangeRequest> {
        let repository = self.repository.as_ref()?;
        let root = repository.root();
        let added = status == Some(FileStatus::Added);
        let deleted = status == Some(FileStatus::Deleted);
        match kind {
            Kind::Staged => Some(crate::change_diff::ChangeRequest::stage(root, path, true, repository.head().as_deref(), added, deleted)),
            Kind::Unstaged => Some(crate::change_diff::ChangeRequest::stage(root, path, false, None, added, deleted)),
            Kind::Untracked => Some(crate::change_diff::ChangeRequest::unversioned(root, path)),
            // `MergedProducer` shows a three-way merge, which isn't ported.
            _ => None,
        }
    }

    /// `RollbackAction` from the Changes toolbar: the selected changes, or all of them when
    /// nothing is selected (`RollbackChangesDialog.rollbackChanges`).
    fn rollback(&mut self, cx: &mut Context<Self>) {
        let files = match self.changes_tree.read(cx).selected() {
            Some(node) => self.files(node).into_iter().filter(|path| self.status.changes.iter().any(|c| &c.path == path)).collect(),
            None => Vec::new(),
        };
        let files = if files.is_empty() { self.status.changes.iter().map(|change| change.path.clone()).collect() } else { files };
        cx.emit(Rollback(files));
    }

    /// `ShowDiffAction` from the Changes toolbar, on the selected node's files.
    fn show_diff(&mut self, cx: &mut Context<Self>) {
        let (chain, index) = self.preview_chain(cx);
        if !chain.is_empty() {
            cx.emit(ShowDiff(chain, index));
        }
    }

    /// The changes Show Diff moves between (`ChangeViewDiffRequestProcessor.getSelectionStrategy`):
    /// with one file selected, every file of the tree (the changes, then the unversioned files)
    /// from that one; with several, those; with none, every change. Each request's group is the
    /// tree group its file counts in (`getGroupOrMultiSelectionListSelection`): the changes or the
    /// unversioned files, or the whole of a multiple selection.
    pub(crate) fn diff_chain(&self, selected: &[PathBuf]) -> (Vec<crate::change_diff::ChangeRequest>, usize) {
        let all_changes: Vec<PathBuf> = self.status.changes.iter().map(|change| change.path.clone()).collect();
        let (files, index) = match selected {
            [] => (all_changes, 0),
            [one] => {
                let all: Vec<PathBuf> = all_changes.into_iter().chain(self.status.unversioned.iter().cloned()).collect();
                let index = all.iter().position(|path| path == one).unwrap_or(0);
                (all, index)
            }
            many => (many.to_vec(), 0),
        };
        let single = selected.len() == 1;
        let chain: Vec<_> = files
            .iter()
            .filter_map(|path| {
                let mut request = self.change_request(path)?;
                request.group = usize::from(single && self.status.unversioned.contains(path));
                Some(request)
            })
            .collect();
        let index = index.min(chain.len().saturating_sub(1));
        (chain, index)
    }

    /// A path from the repository root as an absolute path.
    pub(crate) fn absolute_path(&self, path: &Path) -> PathBuf {
        self.absolute(path)
    }

    /// Where a popup for the changes tree's selection shows, in window coordinates.
    pub(crate) fn changes_popup_location(&self, cx: &App) -> Option<gpui::Point<gpui::Pixels>> {
        if self.staging { self.stage_tree.read(cx).popup_location() } else { self.changes_tree.read(cx).popup_location() }
    }

    /// `isCommitButtonDefault`: the focus is anywhere in the view (`GitStagePanel`'s and `ChangesViewCommitPanel`'s).
    fn is_commit_button_default(&self, window: &Window, cx: &App) -> bool {
        popup_window::contains_focus(&self.scope, window, cx)
    }

    /// Whether the caret is in the commit message.
    pub(crate) fn is_message_focused(&self, window: &Window, cx: &App) -> bool {
        self.message.focus_handle(cx).contains_focused(window, cx)
    }

    /// The files under the selected node that are on disk (`VIRTUAL_FILE_ARRAY`).
    pub(crate) fn selected_files(&self, cx: &App) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = if self.staging {
            self.stage_selection(cx).into_iter().map(|(.., path)| self.absolute(&path)).collect()
        } else {
            self.changes_selection(cx).map(|(_, files)| files).unwrap_or_default()
        };
        // Many files aren't asked about at each frame.
        if files.len() == 1 {
            files.retain(|file| file.exists());
        }
        files
    }

    /// The project's folder.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// The files under a node.
    fn files(&self, node: &Node) -> Vec<PathBuf> {
        match node {
            Node::Changes => self.status.changes.iter().map(|change| change.path.clone()).collect(),
            Node::UnversionedFiles => self.status.unversioned.clone(),
            Node::Change(path) | Node::Unversioned(path) => vec![path.clone()],
        }
    }

    /// A node's check box state (`ChangesTree.getNodeStatus`): `Some(true)` all included,
    /// `Some(false)` none, `None` some.
    fn inclusion(&self, node: &Node) -> Option<bool> {
        let files = self.files(node);
        let count = files.iter().filter(|path| self.included.contains(*path)).count();
        if count == files.len() {
            Some(true)
        } else if count == 0 {
            Some(false)
        } else {
            None
        }
    }

    fn toggle_inclusion(&mut self, node: &Node, cx: &mut Context<Self>) {
        let files = self.files(node);
        if self.inclusion(node) == Some(true) {
            for path in &files {
                self.included.remove(path);
            }
        } else {
            self.included.extend(files);
        }
        cx.notify();
    }

    /// `ToggleAmendCommitModeAction`: amending puts the last commit's message in an empty
    /// message field.
    fn set_amend(&mut self, amend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = amend;
        if amend
            && self.message.read(cx).text().is_empty()
            && let Some(repository) = &self.repository
            && let Ok(message) = repository.last_commit_message()
        {
            self.set_message(&message, window, cx);
        }
        cx.notify();
    }

    fn set_message(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let message = cx.new(|cx| {
            let mut editor = Editor::new(Arc::new(Document::from_text(text)), window, cx);
            editor.set_embedded("Commit Message", cx);
            // `CommitMessage`'s `EditorTextField`: a one-pixel caret (`setupTextFieldEditor`).
            editor.set_line_cursor_width(1., cx);
            editor
        });
        // IntelliJ's field stays the same one, and so keeps the focus.
        if self.is_message_focused(window, cx) {
            message.focus_handle(cx).focus(window, cx);
        }
        self.message = message;
    }

    /// Commits the included files with the message (`GitCheckinEnvironment.commit`): unversioned
    /// ones are added first.
    /// Commits; true when it did.
    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(repository) = self.repository.clone() else { return false };
        let message = self.message.read(cx).text();
        let amend = self.amend;
        let result = if self.staging {
            // `GitStageCommitWorkflow`: the commit takes what is staged.
            let staged = self.stage.records.iter().any(|record| record.staged_status().is_some());
            if !staged || message.trim().is_empty() {
                return false;
            }
            repository.commit_staged(&message, amend)
        } else {
            if self.included.is_empty() || message.trim().is_empty() {
                return false;
            }
            let unversioned: Vec<PathBuf> = self.status.unversioned.iter().filter(|path| self.included.contains(*path)).cloned().collect();
            let paths: Vec<PathBuf> = self.included.iter().cloned().collect();
            repository.add(&unversioned).and_then(|_| repository.commit(&message, &paths, amend))
        };
        let committed = result.is_ok();
        match result {
            Ok(()) => {
                self.included.clear();
                self.amend = false;
                self.set_message("", window, cx);
                self.error = None;
            }
            Err(error) => self.error = Some(error.to_string().into()),
        }
        self.refresh(cx);
        cx.notify();
        committed
    }

    /// `GitCommitAndPushExecutor`: the commit, then the push dialog for the repository.
    fn commit_and_push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.commit(window, cx) {
            cx.emit(PushAfterCommit);
        }
    }

    /// The staging area's toolbar (`Git.Stage.Toolbar` and the tree actions): refresh, stage the
    /// tracked files, stash, the view options, expand and collapse all.
    fn render_stage_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let has_unstaged = self.stage.records.iter().any(|record| record.unstaged_status().is_some());
        let has_changes = self.stage.records.iter().any(|record| record.is_tracked());
        let action = |handler: fn(&mut CommitView, &mut Context<CommitView>)| {
            let this = this.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                this.update(cx, handler).ok();
            }
        };
        ActionToolbar::new("stage-toolbar")
            .button(
                ActionButton::new("stage-refresh", "expui/general/refresh.svg")
                    .action("ChangesView.Refresh", STAGE_TOOLBAR)
                    .on_click(action(|view, cx| view.refresh(cx))),
            )
            .button(
                ActionButton::new("stage-add-tracked", general::ADD)
                    .action("Git.Stage.Add.Tracked", STAGE_TOOLBAR)
                    .disabled(!has_unstaged)
                    .on_click(action(|view, cx| view.stage_tracked(cx))),
            )
            .button(
                ActionButton::new("stage-stash", "new/stash.svg")
                    .action("Git.Stash.Silently", STAGE_TOOLBAR)
                    .disabled(!has_changes)
                    .on_click(action(|view, cx| view.stash(cx))),
            )
            // `Git.Stage.Ui.Settings`, a popup group: its button has the dropdown mark.
            .button(
                ActionButton::new("stage-view-options", "expui/general/show.svg")
                    .action("Git.Stage.Ui.Settings", STAGE_TOOLBAR)
                    .dropdown(true)
                    .unported(),
            )
            .button(ActionButton::new("stage-expand", general::EXPAND_ALL).action("ExpandAll", STAGE_TOOLBAR).on_click(action(
                |view, cx| {
                    view.stage_tree.update(cx, |tree, cx| tree.expand_all(cx));
                },
            )))
            .button(ActionButton::new("stage-collapse", general::COLLAPSE_ALL).action("CollapseAll", STAGE_TOOLBAR).on_click(action(
                |view, cx| {
                    view.stage_tree.update(cx, |tree, cx| tree.collapse_all(cx));
                },
            )))
            .into_any_element()
    }

    /// A cell of the staging tree (`ChangesBrowserNodeRenderer` with `HoverChangesTree`'s button):
    /// no check boxes, the module and folders with their icons and counts, and on the row under
    /// the mouse or the selected one a button at the row's end that stages or unstages its files.
    /// A staging tree row's width: its text (`ChangesBrowserNodeRenderer`).
    fn stage_cell_width(&self, id: &NodeId, window: &Window, cx: &App) -> f32 {
        let Some(node) = stage_tree::find(&self.stage.nodes, id) else { return 0. };
        stage_tree::node_cell(node, |path| file_icon_for(&self.absolute(path)), 0., cx.theme()).preferred_width(window, cx)
    }

    fn stage_cell(&self, id: &NodeId, state: CellState, view: gpui::WeakEntity<Self>, window: &Window, cx: &App) -> CellPainter {
        let Some(node) = stage_tree::find(&self.stage.nodes, id) else { return jolt_ui::tree::paint_nothing() };
        let theme = cx.theme();
        let cell = stage_tree::node_cell(node, |path| file_icon_for(&self.absolute(path)), state.row_height, theme);
        // `ChangesBrowserNodeRenderer`: the speed search's matches in all the text.
        let cell = jolt_ui::speed_search::highlight(cell, usize::MAX, state.speed_search.as_deref());
        let operation = if state.hovered || state.selected { Operation::of(node) } else { None };
        let button_background = if state.selected {
            tree::selection_background(theme, state.focused)
        } else {
            jolt_ui::current_theme::tool_window::background(theme)
        };
        let hover_background = action_button::hover_background(theme);
        let paths: Vec<PathBuf> = node.all_files().into_iter().map(|file| file.path.clone()).collect();
        let _ = window;
        let (index, row_height) = (state.index, state.row_height);
        std::rc::Rc::new(move |_, _| {
            let (cell, paths, view) = (cell.clone(), paths.clone(), view.clone());
            div()
                .relative()
                .size_full()
                .child(cell)
                .children(operation.map(|operation| {
                    // `HoverChangesTree.getComponentWidth`: the icon's cell at the tree's right end.
                    div()
                        .id(("stage-hover-button", index))
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .w(px(HOVER_ICON_WIDTH))
                        .bg(button_background)
                        .child(
                            div()
                                .id(("stage-hover-icon", index))
                                .absolute()
                                .left_0()
                                .top(px(((row_height - 16.) / 2.).floor()))
                                .size(px(16.))
                                .rounded(px(4.))
                                .hover(move |style| style.bg(hover_background))
                                .child(icon(operation.icon())),
                        )
                        // The button takes the press, so the row keeps its selection.
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_up(gpui::MouseButton::Left, move |_, _, cx| {
                            let paths = paths.clone();
                            view.update(cx, |this, cx| this.perform(operation, paths, cx)).ok();
                        })
                }))
                .into_any_element()
        })
    }

    /// The changes view's toolbar (`ChangesViewToolbar`).
    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let action = |handler: fn(&mut CommitView, &mut Context<CommitView>)| {
            let this = this.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                this.update(cx, handler).ok();
            }
        };
        let has_selected_changes = match self.changes_tree.read(cx).selected() {
            Some(node) => !matches!(node, Node::UnversionedFiles | Node::Unversioned(_)) && !self.files(node).is_empty(),
            None => !self.status.changes.is_empty(),
        };
        ActionToolbar::new("changes-toolbar")
            .button(
                ActionButton::new("changes-refresh", "expui/general/refresh.svg")
                    .action("ChangesView.Refresh", CHANGES_VIEW_TOOLBAR)
                    .on_click(action(|view, cx| view.refresh(cx))),
            )
            // `RollbackAction`: while the project has changes. Diff and `ShelveSilentlyAction`: with
            // changes to act on, under the selection or else all of them.
            .button(
                ActionButton::new("changes-revert", "expui/vcs/revert.svg")
                    .action("ChangesView.Revert", CHANGES_VIEW_TOOLBAR)
                    .disabled(self.status.changes.is_empty())
                    .on_click(action(|view, cx| view.rollback(cx))),
            )
            .button(
                ActionButton::new("changes-diff", "expui/vcs/diff.svg")
                    .action("Diff.ShowDiff", CHANGES_VIEW_TOOLBAR)
                    .disabled(!has_selected_changes)
                    .on_click(action(|view, cx| view.show_diff(cx))),
            )
            .button(
                ActionButton::new("changes-shelve", "expui/vcs/shelve.svg")
                    .action("ChangesView.ShelveSilently", CHANGES_VIEW_TOOLBAR)
                    .disabled(!has_selected_changes)
                    .unported(),
            )
            // `ChangesView.ViewOptions`, a popup group: its button has the dropdown mark.
            .button(
                ActionButton::new("changes-view-options", "expui/general/show.svg")
                    .action("ChangesView.ViewOptions", CHANGES_VIEW_TOOLBAR)
                    .dropdown(true)
                    .unported(),
            )
            .separator()
            // `SelectInChangesViewAction`: the last active editor's file, when the tree has it.
            .button(
                ActionButton::new("changes-locate", general::LOCATE)
                    .action("ChangesView.SelectFile", CHANGES_VIEW_TOOLBAR)
                    .disabled(self.locatable().is_none())
                    .on_click(action(|view, cx| {
                        if let Some(node) = view.locatable() {
                            view.changes_tree.update(cx, |tree, cx| tree.select(Some(node), cx));
                        }
                    })),
            )
            .button(ActionButton::new("changes-expand", general::EXPAND_ALL).action("ExpandAll", CHANGES_VIEW_TOOLBAR).on_click(action(
                |view, cx| {
                    view.changes_tree.update(cx, |tree, cx| tree.expand_all(cx));
                },
            )))
            .button(ActionButton::new("changes-collapse", general::COLLAPSE_ALL).action("CollapseAll", CHANGES_VIEW_TOOLBAR).on_click(
                action(|view, cx| {
                    view.changes_tree.update(cx, |tree, cx| tree.collapse_all(cx));
                }),
            ))
            .into_any_element()
    }

    /// A cell of the changes tree (`ChangesTreeCellRenderer`): the inclusion check box, then the
    /// node as `ChangesBrowserNodeRenderer` draws it: a group's name and its count, a file's name
    /// in its status color and the folder it is in.
    fn change_cell(&self, node: &Node, state: CellState, view: gpui::WeakEntity<Self>, cx: &App) -> CellPainter {
        let cell = self.change_text_cell(node, state.row_height, cx);
        // `ChangesBrowserNodeRenderer`: the speed search's matches in all the text.
        let cell = jolt_ui::speed_search::highlight(cell, usize::MAX, state.speed_search.as_deref());
        if !self.shows_inclusion(node) {
            return jolt_ui::tree::paint_element(cell);
        }
        let (included, node, row_height) = (self.inclusion(node), node.clone(), state.row_height);
        std::rc::Rc::new(move |_, _| {
            let (view, check_node) = (view.clone(), node.clone());
            crate::changes_ui::inclusion_cell(included, cell.clone(), row_height, move |cx| {
                view.update(cx, |this, cx| this.toggle_inclusion(&check_node, cx)).ok();
            })
        })
    }

    /// A changes tree row's width: its check box and its text (`ChangesTreeCellRenderer`).
    fn change_cell_width(&self, node: &Node, window: &Window, cx: &App) -> f32 {
        let checkbox = if self.shows_inclusion(node) { crate::changes_ui::CHECKBOX_WIDTH } else { 0. };
        checkbox + self.change_text_cell(node, 0., cx).preferred_width(window, cx)
    }

    /// `ChangesListView.isInclusionVisible`: a changelist's nodes have a check box while it has
    /// changes.
    fn shows_inclusion(&self, node: &Node) -> bool {
        !matches!(node, Node::Changes) || !self.status.changes.is_empty()
    }

    /// The text of a changes tree row (`ChangesBrowserNodeRenderer`).
    fn change_text_cell(&self, node: &Node, row_height: f32, cx: &App) -> ColoredCell {
        let theme = cx.theme();
        let grey = window_theme::info_foreground(theme);
        let thin_space = " \u{2009}";
        let cell = ColoredCell::new(row_height);
        match node {
            // `ChangesBrowserNode.getCountText`: no count without files.
            Node::Changes => {
                cell.append(Fragment::bold("Changes", tree::foreground(theme))).when(!self.status.changes.is_empty(), |cell| {
                    cell.append(Fragment::new(format!("{thin_space}{}", files_count(self.status.changes.len())), grey))
                })
            }
            Node::UnversionedFiles => cell
                .append(Fragment::new("Unversioned Files", tree::foreground(theme)))
                .append(Fragment::new(format!("{thin_space}{}", files_count(self.status.unversioned.len())), grey)),
            Node::Change(path) | Node::Unversioned(path) => {
                let status = match node {
                    Node::Change(_) => self.status.changes.iter().find(|change| &change.path == path).map(|change| change.status),
                    _ => None,
                };
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                cell.icon(file_icon_for(&self.absolute(path)))
                    .append(Fragment::new(name, status_color(status, theme)))
                    .append(Fragment::new(format!("{thin_space}{}", presentable_parent(&self.root, path)), grey))
            }
        }
    }

    /// The commit legend (`CommitLegendComponent`) at the status row's right: what the commit
    /// takes, in the status colors, compact when the full text does not fit.
    fn render_legend(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        let (added, modified, deleted, unversioned) = self.legend_counts();
        let counts = crate::changes_ui::LegendCounts { added, modified, deleted, unversioned };
        let insets = CommitPanelInsets::of(theme);
        let toolbar_insets = jolt_ui::action_toolbar::insets(theme);
        let toolbar_width = insets.status_left + toolbar_insets.left + STATUS_TOOLBAR_CONTENT + toolbar_insets.right;
        let available = self.width - insets.base - toolbar_width;
        let texts = crate::changes_ui::legend_fragments(counts, Some(available), window, cx);
        if texts.is_empty() {
            return None;
        }
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let baseline = metrics.colored_component_baseline(jolt_ui::action_toolbar::height(theme) as i32);
        let width = jolt_ui::colored_text::fragments_width(&texts, window, cx);
        // Right-aligned in the space the amend toolbar leaves, inside the panel's inset
        // and the component's 1 pixel border; clipped by that space when it is too narrow.
        Some(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(toolbar_width))
                .right(px(insets.base))
                .overflow_hidden()
                .child(
                    fragments(texts, window, cx)
                        .absolute()
                        .right(px(1.))
                        .w(px(width))
                        .h(metrics.line_height())
                        .top(metrics.top_for_baseline(baseline))
                        .line_height(metrics.line_height()),
                )
                .into_any_element(),
        )
    }

    fn render_commit_panel(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let legend = self.render_legend(window, cx);
        let theme = cx.theme();
        let (insets, toolbar_insets) = (CommitPanelInsets::of(theme), jolt_ui::action_toolbar::insets(theme));
        let font = gpui::font(theme.ui_font_family.clone());
        let link_width = f32::from(jolt_ui::text_metrics::java_string_width(AMEND_LINK, &font, theme.ui_font_size, window));
        let link_metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let message_focused = popup_window::contains_focus(&self.message.focus_handle(cx), window, cx);
        let is_default = self.is_commit_button_default(window, cx);
        let amend_link = theme.color_or("Link.activeForeground", 0x71A1FE);
        let amend = CheckBox::new("amend", "Amend", self.amend).on_toggle({
            let this = cx.weak_entity();
            move |checked, window, cx| {
                this.update(cx, |this, cx| this.set_amend(checked, window, cx)).ok();
            }
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            // The status row: the amend option, the message history and the legend.
            .child(
                div()
                    .relative()
                    .flex_none()
                    .h(px(jolt_ui::action_toolbar::height(theme)))
                    // `CommitStatusPanel`'s inset, then the toolbar's: its components are each 24 pixels tall.
                    .pl(px(insets.status_left + toolbar_insets.left))
                    .pt(px(toolbar_insets.top))
                    .flex()
                    .items_start()
                    // The check box (its icon at its top) and the link, each with a 4 pixel right
                    // inset.
                    .child(amend)
                    .child({
                        // `AmendCommitModeDropDownLink`, an `ActionLink` 24 pixels tall: 1 pixel
                        // borders, the text on the label's baseline, the arrow centered 1 pixel
                        // after it (`setDropDownLinkIcon`'s icon text gap).
                        const BORDER: f32 = 1.;
                        const ICON_TEXT_GAP: f32 = 1.;
                        let height = jolt_ui::action_toolbar::BUTTON_HEIGHT;
                        div()
                            .ml(px(4.))
                            .mr(px(4.))
                            .flex_none()
                            .relative()
                            .w(px(BORDER + link_width + ICON_TEXT_GAP + 16. + BORDER))
                            .h(px(height))
                            .text_color(amend_link)
                            .child(
                                div()
                                    .absolute()
                                    .left(px(BORDER))
                                    .top(link_metrics.top_for_baseline(link_metrics.label_baseline(0, height as i32)))
                                    .line_height(link_metrics.line_height())
                                    .whitespace_nowrap()
                                    .child(AMEND_LINK)
                                    .unported(),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .left(px(BORDER + link_width + ICON_TEXT_GAP))
                                    .top(px(((height - 16.) / 2.).floor()))
                                    .child(icon(general::CHEVRON_DOWN)),
                            )
                    })
                    // `ShowMessageHistoryAction`: enabled with recent messages
                    // (`VcsConfiguration.recentMessages`), which Jolt does not keep yet.
                    .child(
                        ActionButton::new("message-history", "expui/general/history.svg")
                            .action("Vcs.ShowMessageHistory", None)
                            .disabled(true)
                            .unported(),
                    )
                    .children(legend),
            )
            // The message, in its insets.
            .child(
                // The editor fills the insets, with its 6 pixel left inset (`EditorImpl`'s scroll
                // pane); the border is around it.
                div().flex_1().min_h_0().px(px(insets.message_x)).py(px(insets.message_y)).child(
                    div()
                        .relative()
                        .size_full()
                        .child(
                            div()
                                .absolute()
                                .top(px(-commit_input_border::INSET))
                                .left(px(-commit_input_border::INSET))
                                .right(px(-commit_input_border::INSET))
                                .bottom(px(-commit_input_border::INSET))
                                // `UISpec.COMMIT_EDITOR_COLOR`.
                                .child(commit_input_border(message_focused, jolt_ui::current_theme::editor::background(theme), cx)),
                        )
                        .child(div().absolute().top_0().left_0().right_0().bottom_0().pl(px(6.)).child(self.message.clone())),
                ),
            )
            // The actions row.
            .child(
                div()
                    .flex_none()
                    .h(px(jolt_ui::button::height(cx) + 2. * ACTIONS_INSET_Y))
                    .pl(px(insets.base - ACTIONS_BUTTON_INSET))
                    .pr(px(insets.base))
                    .pt(px(ACTIONS_INSET_Y))
                    .flex()
                    .overflow_hidden()
                    // `MigLayout("[left]0[left, fill]push[pref:pref, right]")`: the commit button,
                    // the primary actions shrinking (and clipped) to what is left, and the
                    // options at the right end at their own width.
                    .child(div().flex_none().child(Button::new("commit", "Commit").default_button(is_default).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.commit(window, cx);
                        },
                    ))))
                    .child(
                        div().flex_shrink(1.).min_w_0().overflow_hidden().child(
                            Button::new("commit-and-push", "Commit and Push…")
                                .on_click(cx.listener(|this, _, window, cx| this.commit_and_push(window, cx))),
                        ),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_none()
                            .mt(px((jolt_ui::button::height(cx) - jolt_ui::action_toolbar::BUTTON_HEIGHT) / 2.))
                            .w(px(jolt_ui::action_toolbar::BUTTON_WIDTH))
                            .h(px(jolt_ui::action_toolbar::BUTTON_HEIGHT))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                ActionButton::new("commit-options", "expui/general/settings.svg")
                                    .action("ChangesView.ShowCommitOptions", None)
                                    .unported(),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for CommitView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let commit_panel = self.render_commit_panel(window, cx);
        let toolbar = if self.staging { self.render_stage_toolbar(cx) } else { self.render_toolbar(cx) };
        let tree = if self.staging { self.stage_tree.clone().into_any_element() } else { self.changes_tree.clone().into_any_element() };
        // The changes view's panel keeps a pixel above its tree.
        let changes = div().id("changes-tree").flex_1().min_h_0().when(!self.staging, |changes| changes.pt(px(1.))).child(tree);
        let proportion = if self.staging { STAGE_PROPORTION } else { PROPORTION };
        let this = cx.weak_entity();
        let content = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            // The size at layout, for the commit legend and the splitter.
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                        this.update(cx, |view, cx| {
                            if (view.width, view.height) != (width, height) {
                                (view.width, view.height) = (width, height);
                                cx.notify();
                            }
                        })
                        .ok();
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            // The splitter (`ChangesViewCommitPanelSplitter`, a `Splitter` in the Commit tool
            // window): the toolbar and the tree take the proportion, each part kept to its
            // minimum height.
            .child(
                jolt_ui::splitter::Splitter::new(
                    if self.staging { "stage-commit-splitter" } else { "commit-splitter" },
                    true,
                    proportion,
                    div().size_full().flex().flex_col().child(toolbar).child(changes),
                    div().size_full().child(commit_panel),
                )
                .minimum_sizes(changes_minimum_height(cx.theme()), COMMIT_PANEL_MINIMUM_HEIGHT),
            );
        focus_scope(&self.scope, content)
    }
}

/// The amend link's text for amending the last commit (`dropdown.link.amend`).
const AMEND_LINK: &str = "last commit";

/// The folder a file is in, as `VcsPresentablePath` shows it: relative to the project, or the
/// project's name for files at its root.
fn presentable_parent(root: &Path, path: &Path) -> String {
    match path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        Some(parent) => parent.to_string_lossy().into_owned(),
        None => root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
    }
}

/// The files' version control states as `FileStatusManager` keeps them, for the views that color
/// files by them (the Project view, editor tabs): changed files by their status and unversioned
/// files as `None`, by absolute path. Files missing here are unchanged.
#[derive(Default)]
pub(crate) struct FileStatuses(pub HashMap<PathBuf, Option<FileStatus>>);

impl gpui::Global for FileStatuses {}

impl FileStatuses {
    /// A file's status: unchanged (`None`), or changed, `Some(None)` being unversioned.
    pub fn of(path: &Path, cx: &App) -> Option<Option<FileStatus>> {
        cx.try_global::<Self>().and_then(|statuses| statuses.0.get(path).copied())
    }
}

/// `FileStatus.getColor`: the scheme's `FILESTATUS_*` colors; unversioned files are `UNKNOWN`.
pub(crate) fn status_color(status: Option<FileStatus>, theme: &jolt_ui::Theme) -> Hsla {
    let (key, fallback) = status_color_key(status);
    theme.ui_scheme().color(key).map_or_else(|| gpui::rgb(fallback).into(), jolt_ui::hsla)
}

/// The color in the scheme "Dark", for a dark toolbar in a light theme.
pub(crate) fn dark_status_color(status: Option<FileStatus>) -> Hsla {
    static DARK: std::sync::LazyLock<Option<jolt_theme::EditorColorsScheme>> =
        std::sync::LazyLock::new(|| jolt_theme::load_editor_scheme("Dark", jolt_theme::Os::current()).ok());
    let (key, fallback) = status_color_key(status);
    DARK.as_ref().and_then(|scheme| scheme.color(key)).map_or_else(|| gpui::rgb(fallback).into(), jolt_ui::hsla)
}

fn status_color_key(status: Option<FileStatus>) -> (&'static str, u32) {
    match status {
        Some(FileStatus::Modified) => ("FILESTATUS_MODIFIED", 0x6C95EB),
        Some(FileStatus::Added) => ("FILESTATUS_ADDED", 0x5FB865),
        Some(FileStatus::Deleted) => ("FILESTATUS_DELETED", 0x6F737A),
        Some(FileStatus::Conflict) => ("FILESTATUS_MERGED_WITH_CONFLICTS", 0xDB5C5C),
        None => ("FILESTATUS_UNKNOWN", 0xD1675A),
    }
}

/// `ActionPlaces.CHANGES_VIEW_TOOLBAR`.
const CHANGES_VIEW_TOOLBAR: Option<&str> = Some("ChangesViewToolbar");
/// `GitStagePanel`'s toolbar place (`GIT_STAGE_PANEL_PLACE`).
const STAGE_TOOLBAR: Option<&str> = Some("GitStagePanelPlace");
