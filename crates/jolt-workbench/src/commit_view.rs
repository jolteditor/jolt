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

mod message_policy;
mod partial;
mod progress_panel;
mod workflow;

use std::collections::HashSet;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, Focusable as _, FontWeight, Global,
    InteractiveElement as _, IntoElement, ParentElement, Render, SharedString, Styled, Window, canvas, div, px,
};
use jolt_editor::Editor;
use jolt_git::{Commit, FileStatus, Status, StatusRecord};
use jolt_protocol::{GitChanges, GitChangesByKind, ReadGitChanges};
use jolt_settings::{AppFlags, VcsAppOption};
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::button::{Button, OptionButton, OptionList};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::colored_text::fragments;
use jolt_ui::focus_scope::focus_scope;
use jolt_ui::icons::general;
use jolt_ui::list_popup::{ListItem, PopupWindow};
use jolt_ui::popup_menu::ContextMenu;
use jolt_ui::popup_window;
use jolt_ui::unported::Unported as _;
use jolt_ui::{ActionButton, ActiveTheme, FontMetrics, icon};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::amend_commit::AmendData;
use crate::background_processes::BackgroundProcesses;
use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, Inclusion, Opening, TreeKind, with_view_options};
use crate::commit_input_border::{self, commit_input_border};
use crate::commit_message::{CommitMessage, message_text, set_message};
use crate::context_menus::{ChangesSelection, Lead};
use crate::editor_area::{EditorArea, SaveReason};
use crate::file_statuses::{FileStatuses, PathStatus};
use crate::git::{Repository, known_here};
use crate::message_history::{self, FieldBounds};
use crate::project_view::{OpenFile, file_icon_for};
use crate::stage_tree::{self, FileEntry, Kind, NodeId, Operation, Place};
use crate::workers::Order;
use message_policy::MessagePolicy;
use progress_panel::ProgressPanel;

/// What the trees' selections can have done to them from the keyboard: the actions of `ChangesViewPopupMenu` and `Git.Stage.Tree.Menu`
/// that work.
const CHANGES_ACTIONS: [&str; 7] = [
    crate::changes_tree::OPEN_PREVIEW,
    "ChangesView.Revert",
    "Diff.ShowDiff",
    "Diff.ShowStandaloneDiff",
    "EditSource",
    "$Delete",
    "ChangesView.AddUnversioned",
];
const STAGE_ACTIONS: [&str; 5] = [crate::changes_tree::OPEN_PREVIEW, "Diff.ShowDiff", "Diff.ShowStandaloneDiff", "EditSource", "$Delete"];

/// `ChangesViewCommitPanelSplitter`: the changes take this much of the height.
const PROPORTION: f32 = 0.6;
/// The staging area's splitter (`git.stage.tree.message.splitter`, vertical).
const STAGE_PROPORTION: f32 = 0.7;
/// The amend option's panel and the history button in the toolbar left of the commit legend (`CommitStatusPanel`).
const STATUS_TOOLBAR_CONTENT: f32 = 170. + jolt_ui::action_toolbar::BUTTON_WIDTH;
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
}

pub struct CommitView {
    root: MachinePathBuf,
    repository: Option<Repository>,
    /// Whether the staging area is shown (`GitStagingAreaCommitMode`).
    staging: bool,
    /// The requests for the changes.
    refreshes: Order,
    status: Status,
    /// The commit that is checked out, by its hash, as of the same time.
    head: Option<String>,
    stage: Stage,
    error: Option<SharedString>,
    /// The files included in the commit, by path from the root.
    included: Inclusion,
    /// The changes tree (`ChangesListView`) and the staging area's (`GitStageTree`).
    changes_tree: Entity<ChangesTree>,
    stage_tree: Entity<ChangesTree>,
    amend: bool,
    amend_data: AmendData,
    message: Entity<Editor>,
    message_view: Entity<CommitMessage>,
    message_policy: MessagePolicy,
    /// Where the message is, which its history shows over.
    message_field: FieldBounds,
    menu: ContextMenu,
    /// What a commit lacks.
    progress: ProgressPanel,
    is_committing: bool,
    /// The commit that the next one is to go into, with the first line of its message that says so.
    fixed: Option<(Commit, String)>,
    /// The Commit button's other actions, and where its arrow is.
    options: Option<PopupWindow>,
    options_arrow: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    editors: gpui::WeakEntity<EditorArea>,
    processes: Entity<BackgroundProcesses>,
    /// For whether the focus is anywhere in the view.
    scope: gpui::FocusHandle,
    _keys: [gpui::Subscription; 2],
    /// The view's size at the last layout: the width for the commit legend, the height for the
    /// splitter.
    width: f32,
    height: f32,
    /// The file of the last active editor (`LAST_ACTIVE_FILE_EDITOR`), for locating it.
    last_active_file: Option<MachinePathBuf>,
}

impl EventEmitter<OpenFile> for CommitView {}

/// Emitted for the link to the files of a kind, too many to list in the tree.
pub(crate) struct BrowseFiles(pub Kind);

impl EventEmitter<BrowseFiles> for CommitView {}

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

/// Emitted for an action from the keyboard on the shown tree's selection.
pub struct PerformOnSelection(pub SharedString);

impl EventEmitter<PerformOnSelection> for CommitView {}

/// Emitted to open the selected files in the editor, which gets the focus or not.
pub(crate) struct EditSelected {
    pub focus: bool,
}

impl EventEmitter<EditSelected> for CommitView {}

/// Emitted when a commit starts (`doExecuteSession`).
pub(crate) struct CommitStarted;

impl EventEmitter<CommitStarted> for CommitView {}

/// Emitted to compare changes' revisions in the editor (`ShowDiffAction`): the chain of changes
/// and the one to show first.
pub struct ShowDiff(pub Vec<crate::change_diff::ChangeRequest>, pub usize);

impl EventEmitter<ShowDiff> for CommitView {}

/// Emitted as the tree's selection or changes change, for its diff preview to follow while it is
/// open (`TreeHandlerDiffRequestProcessor`'s `ON_SELECTION_CHANGE` and `ON_MODEL_CHANGE`): the
/// chain and the change to show, as Show Diff would.
pub struct PreviewChange {
    pub(crate) chain: Vec<crate::change_diff::ChangeRequest>,
    pub(crate) index: usize,
    /// Whether one file is selected, the one at `index`: the chain is every file. Else the chain is what is selected, any of
    /// which may show.
    pub(crate) has_one_selected: bool,
    /// The files were read again, nothing was selected.
    pub(crate) from_refresh: bool,
}

impl PreviewChange {
    /// The place in the chain of what a preview shows next, which has `shown` now.
    pub(crate) fn next_shown(&self, shown: Option<&crate::change_diff::ChangeRequest>) -> usize {
        let place = |shown| self.chain.iter().position(|request| request.is_of_same_file(shown));
        shown.filter(|_| !self.has_one_selected).and_then(place).unwrap_or(self.index)
    }
}

impl EventEmitter<PreviewChange> for CommitView {}

/// Emitted to roll back changes (`RollbackAction`): the files from the repository root that the
/// Rollback Changes dialog includes.
pub struct Rollback(pub Vec<MachinePathBuf>);

impl EventEmitter<Rollback> for CommitView {}

/// What follows a commit (`CommitExecutor`), emitted once it succeeded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AfterCommit {
    /// `GitCommitAndPushExecutor`: the push dialog opens.
    Push,
    /// `GitRebaseAfterCommitExecutor`: the commits from this one on are shown, to be rebased.
    Rebase(Commit),
}

impl EventEmitter<AfterCommit> for CommitView {}

impl gpui::Focusable for CommitView {
    /// The tree shown (`ChangesViewPanel.getPreferredFocusableComponent`).
    fn focus_handle(&self, cx: &gpui::App) -> gpui::FocusHandle {
        self.shown_tree().focus_handle(cx)
    }
}

impl CommitView {
    pub(crate) fn new(
        root: MachinePathBuf,
        editors: gpui::WeakEntity<EditorArea>,
        processes: Entity<BackgroundProcesses>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let message_view = Self::message_field(&root, window, cx);
        let message = message_view.read(cx).editor().clone();
        cx.observe_global::<VcsSettings>(|this, cx| {
            let staging = VcsSettings::get(cx).staging_area;
            if staging != this.staging {
                this.staging = staging;
                let text = this.message_policy.set_staging(staging, &message_text(&this.message, cx));
                set_message(&this.message, &text, cx);
                this.refresh(cx);
            }
        })
        .detach();
        // `GitStageUiSettingsListener`: the Commit button's text.
        cx.observe_global::<AppFlags<VcsAppOption>>(|_, cx| cx.notify()).detach();
        if let Some(editors) = editors.upgrade() {
            cx.observe(&editors.read(cx).partial_changes().clone(), |this, _, cx| this.follow_partial_changes(cx)).detach();
        }
        let staging = VcsSettings::get(cx).staging_area;
        let (message_policy, text) = MessagePolicy::new(root.clone(), staging);
        set_message(&message, &text, cx);
        let included = Inclusion::default();
        let options = ChangesTreeOptions {
            kind: TreeKind::Commit,
            project: root.clone(),
            icon: file_icon_for,
            inclusion: Some(included.clone()),
            actions: &CHANGES_ACTIONS,
            opens: true,
        };
        let changes_tree = cx.new(|cx| ChangesTree::new(options, cx));
        cx.subscribe(&changes_tree, |this, _, event: &ChangesTreeEvent, cx| match event {
            ChangesTreeEvent::Open(opening) => this.open_selected(*opening, cx),
            ChangesTreeEvent::SelectionChanged { from_refresh } => {
                this.update_preview(*from_refresh, cx);
                cx.notify();
            }
            ChangesTreeEvent::InclusionChanged => {
                this.nothing_missing(cx);
                this.include_as_chosen(cx);
                // Its boxes follow the tree's (`LocalChangeListDiffRequest`'s inclusion).
                this.update_preview(true, cx);
                cx.notify();
            }
            ChangesTreeEvent::ContextMenu(position) => cx.emit(ShowChangesMenu { position: *position }),
            ChangesTreeEvent::Operation(..) => {}
            ChangesTreeEvent::Perform(id) if id == crate::changes_tree::OPEN_PREVIEW => this.show_diff(cx),
            ChangesTreeEvent::Perform(id) => cx.emit(PerformOnSelection(id.clone())),
            ChangesTreeEvent::ShowIgnored => this.refresh(cx),
            ChangesTreeEvent::Browse(kind) => cx.emit(BrowseFiles(*kind)),
        })
        .detach();
        let options = ChangesTreeOptions {
            kind: TreeKind::Staging,
            project: root.clone(),
            icon: file_icon_for,
            inclusion: None,
            actions: &STAGE_ACTIONS,
            opens: true,
        };
        let stage_tree = cx.new(|cx| ChangesTree::new(options, cx));
        cx.subscribe(&stage_tree, |this, _, event: &ChangesTreeEvent, cx| match event {
            ChangesTreeEvent::Open(opening) => this.open_selected(*opening, cx),
            ChangesTreeEvent::SelectionChanged { from_refresh } => this.update_preview(*from_refresh, cx),
            ChangesTreeEvent::InclusionChanged => {}
            ChangesTreeEvent::ContextMenu(position) => cx.emit(ShowStageMenu { position: *position }),
            ChangesTreeEvent::Operation(operation, paths) => this.perform(*operation, paths.clone(), cx),
            ChangesTreeEvent::Perform(id) if id == crate::changes_tree::OPEN_PREVIEW => this.show_diff(cx),
            ChangesTreeEvent::Perform(id) => cx.emit(PerformOnSelection(id.clone())),
            ChangesTreeEvent::ShowIgnored => this.refresh(cx),
            ChangesTreeEvent::Browse(kind) => cx.emit(BrowseFiles(*kind)),
        })
        .detach();
        // `DefaultCommitAction` with `DEFAULT_COMMIT_ACTION_SHORTCUT`, registered on the view: a component's custom shortcuts
        // go before the keymap's actions on the same keys, here the message's Split Line.
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let pressed = &event.keystroke;
            let modifiers = pressed.modifiers;
            let one = (modifiers.control != (modifiers.platform && cfg!(target_os = "macos"))) && !modifiers.alt && !modifiers.shift;
            // `ShowCustomCommitActions` with `JBOptionButton.getDefaultShowPopupShortcut`.
            let options = modifiers.alt && modifiers.shift && !modifiers.control && !modifiers.platform;
            if pressed.key != "enter" || !(one || options) || popup_window::owns_popup(window.window_handle().window_id()) {
                return;
            }
            let commit = |this: &mut Self, cx: &mut Context<Self>| {
                let takes = this.can_commit() && this.is_commit_button_default(window, cx) && (one || this.fixed_commit(cx).is_some());
                if takes && one {
                    this.commit(None, window, cx);
                } else if takes {
                    this.show_commit_options(this.options_arrow.get(), window, cx);
                }
                takes
            };
            if this.update(cx, commit).unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        let history = message_history::on_shortcut(cx, |this: &mut Self, window, cx| {
            // The trees' own shortcut on the same keys (Group By Module) is nearer to the focus.
            let is_here = this.scope.contains_focused(window, cx) && !this.focus_handle(cx).contains_focused(window, cx);
            if is_here {
                this.show_message_history(window, cx);
            }
            is_here
        });
        let mut view = Self {
            repository: Repository::discover(&root, cx),
            root,
            staging,
            refreshes: Order::default(),
            status: Status::default(),
            head: None,
            stage: Stage::default(),
            error: None,
            included,
            changes_tree,
            stage_tree,
            amend: false,
            amend_data: AmendData::default(),
            message_policy,
            message_field: FieldBounds::default(),
            menu: ContextMenu::default(),
            message,
            message_view,
            progress: ProgressPanel::new(cx),
            is_committing: false,
            fixed: None,
            options: None,
            options_arrow: Default::default(),
            editors,
            processes,
            scope: cx.focus_handle(),
            _keys: [keys, history],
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
        self.repository = self.repository.take().or_else(|| Repository::discover(&self.root, cx));
        if self.repository.is_none() {
            return;
        }
        let staging = self.staging;
        let with_ignored = if staging { &self.stage_tree } else { &self.changes_tree }.read(cx).shows_ignored();
        let (unsaved, unsaved_staged) = self
            .editors
            .upgrade()
            .map(|editors| (editors.read(cx).unsaved_paths(), editors.read(cx).unsaved_staged_paths()))
            .unwrap_or_default();
        self.editors.update(cx, |editors, cx| editors.refresh_staged_documents(cx)).ok();
        let on_worker = |paths: Vec<MachinePathBuf>| paths.iter().map(|path| path.on_machine()).collect();
        let request =
            |folder| ReadGitChanges { folder, by_stage: staging, unsaved: on_worker(unsaved), unsaved_staged: on_worker(unsaved_staged) };
        let answer = crate::workers::ask(&self.root, request, cx);
        let number = self.refreshes.next();
        cx.spawn(async move |this, cx| {
            let Some(GitChanges { changes: mut result, prepared_message, commit_template, head }) = answer.await.flatten() else { return };
            this.update(cx, |this, cx| {
                if !this.refreshes.is_current(number) {
                    return;
                }
                this.head = head;
                let current = message_text(&this.message, cx);
                if let Some(text) = this.message_policy.read(prepared_message, commit_template, &current) {
                    set_message(&this.message, &text, cx);
                }
                let root = this.repository.as_ref().map(|repository| repository.root().to_path_buf()).unwrap_or_default();
                let project = this.root.clone();
                match &mut result {
                    Ok(GitChangesByKind::Status(status)) => {
                        let changed = status.changes.iter().map(|change| (root.join(&change.path), change.status.into()));
                        let unversioned = status.unversioned.iter().map(|path| (root.join(path), PathStatus::Unversioned));
                        let moved = status.changes.iter().filter_map(|change| change.old_path.as_ref()).map(|path| root.join(path));
                        let ignored = status.ignored.iter().map(|path| root.join(path));
                        cx.set_global(FileStatuses::new(project, changed.chain(unversioned), moved, ignored));
                        if !with_ignored {
                            status.ignored.clear();
                        }
                    }
                    Ok(GitChangesByKind::Records(records)) => {
                        let statuses = records.iter().filter(|record| !record.is_ignored()).map(|record| {
                            let status = if record.is_untracked() { None } else { record.staged_status().or(record.unstaged_status()) };
                            (root.join(&record.path), status.into())
                        });
                        let moved = records.iter().filter_map(|record| record.orig_path.as_ref()).map(|path| root.join(path));
                        let ignored = records.iter().filter(|record| record.is_ignored()).map(|record| root.join(&record.path));
                        cx.set_global(FileStatuses::new(project, statuses, moved, ignored));
                        records.retain(|record| with_ignored || !record.is_ignored());
                    }
                    Err(_) => {}
                }
                match result {
                    Ok(GitChangesByKind::Status(status)) => {
                        // Files that no longer change leave the commit.
                        let present: HashSet<&std::path::PathBuf> =
                            status.changes.iter().map(|change| &change.path).chain(&status.unversioned).collect();
                        let before = this.included.borrow().len();
                        this.included.borrow_mut().retain(|path| present.contains(&crate::git::plain(path)));
                        // One whose rename was committed or undone is another change (`Change.equals`), which isn't included.
                        let other_changes = partial::renamed_otherwise(&this.status, &status);
                        for path in &other_changes {
                            this.included.borrow_mut().set(path, false);
                        }
                        if !other_changes.is_empty() {
                            this.include_as_chosen(cx);
                        }
                        if this.included.borrow().len() != before {
                            this.nothing_missing(cx);
                        }
                        this.status = status;
                        this.release_partial_changes(cx);
                        this.error = None;
                    }
                    Ok(GitChangesByKind::Records(records)) => {
                        this.error = None;
                        this.set_records(records, cx);
                    }
                    Err(error) => this.error = Some(error.to_string().into()),
                }
                this.rebuild_trees(cx);
                this.update_preview(true, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The chain the diff preview shows: the changes tree's (`diff_chain`) or the staging tree's
    /// (`GitStageDiffPreviewHandler`), of whose files those shown as a three-way merge are left out.
    fn preview_chain(&self, cx: &App) -> (Vec<crate::change_diff::ChangeRequest>, usize) {
        if !self.staging {
            return self.diff_chain(cx);
        }
        let (files, index) = self.stage_tree.read(cx).selection_or_all(cx);
        let request = |file: &&FileEntry| self.stage_request(file.kind, &file.path);
        let before = files[..index].iter().filter_map(request).count();
        (files.iter().filter_map(request).collect(), before)
    }

    /// Lets the diff preview follow the tree, if it is open: its selection, or its files read again (`from_refresh`).
    fn update_preview(&mut self, from_refresh: bool, cx: &mut Context<Self>) {
        let (chain, index) = self.preview_chain(cx);
        let tree = self.shown_tree();
        let has_one_selected = tree.read(cx).selected_files(cx).len() == 1;
        cx.emit(PreviewChange { chain, index, has_one_selected, from_refresh });
    }

    /// The diff preview shows `request` now, which the tree's selection follows (`selectChange`).
    pub(crate) fn select_shown(&mut self, request: &crate::change_diff::ChangeRequest, cx: &mut Context<Self>) {
        let root = self.absolute(MachinePath::new(""));
        let Some(path) = request.path().and_then(|path| path.strip_prefix(&root).ok()) else { return };
        let tree = self.shown_tree().clone();
        let files: Vec<FileEntry> = tree.read(cx).all_files().into_iter().filter(|file| file.path == path).cloned().collect();
        let shown = files.into_iter().find(|file| {
            let of_file = match self.staging {
                true => self.stage_request(file.kind, &file.path),
                false => self.change_request(&file.path),
            };
            of_file.is_some_and(|of_file| of_file.is_of_same_file(request))
        });
        if let Some(shown) = shown {
            tree.update(cx, |tree, cx| tree.select_shown(|file| *file == shown, cx));
        }
    }

    /// Whether the tool window shows, and so the tree that is in use.
    pub fn set_showing(&mut self, is_showing: bool, cx: &mut Context<Self>) {
        self.changes_tree.update(cx, |tree, _| tree.set_showing(is_showing && !self.staging));
    }

    /// Tells the view the last active editor's file.
    pub fn set_last_active_file(&mut self, file: Option<MachinePathBuf>, cx: &mut Context<Self>) {
        if self.last_active_file != file {
            self.last_active_file = file;
            cx.notify();
        }
    }

    /// `ChangesViewManager.selectFile`.
    pub fn select_file(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        if let Some(node) = self.node_of(path) {
            self.changes_tree.update(cx, |changes, cx| changes.tree().update(cx, |tree, cx| tree.reveal_path(node, cx)));
        }
    }

    fn node_of(&self, path: &MachinePath) -> Option<NodeId> {
        let root = self.absolute(MachinePath::new(""));
        let relative = path.strip_prefix(&root).ok()?;
        let node = |kind| NodeId::File(kind, kind, relative.to_path_buf());
        if self.status.changes.iter().any(|change| change.path == relative) {
            return Some(node(Kind::Changes));
        }
        self.status.unversioned.iter().any(|path| path == relative).then(|| node(Kind::Unversioned))
    }

    /// A path from the repository root as an absolute path.
    fn absolute(&self, path: &MachinePath) -> MachinePathBuf {
        match &self.repository {
            Some(repository) => repository.root().join(path),
            None => self.root.join(path),
        }
    }

    fn set_records(&mut self, records: Vec<StatusRecord>, cx: &mut Context<Self>) {
        // `InclusionState.isInclusionChangedFrom`.
        let staged = |records: &[StatusRecord]| {
            let staged = records.iter().filter_map(|record| record.staged_status().map(|status| (record.path.clone(), status)));
            (staged.collect::<Vec<_>>(), records.iter().any(StatusRecord::is_conflicted))
        };
        if staged(&records) != staged(&self.stage.records) {
            self.nothing_missing(cx);
        }
        self.stage.records = records;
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
        let place = Place::new(&self.absolute(MachinePath::new("")), &self.root);
        let records = self.stage.records.clone();
        self.stage_tree.update(cx, |changes, cx| {
            changes.set_nodes(place.clone(), move |place, grouping| stage_tree::build(&records, place, grouping), cx);
            changes.set_empty_text(Some(empty_text.clone()), cx);
        });
        let (status, is_versioned) = (self.status.clone(), self.repository.is_some());
        let build = move |place: &Place, grouping| {
            // `TreeModelBuilder.setChangeLists`: the default changelist's node shows even with no changes in it.
            let mut nodes = if is_versioned { stage_tree::local_changes(&status.changes, place, grouping) } else { Vec::new() };
            nodes.extend(stage_tree::other_files(Kind::Unversioned, &known_here(status.unversioned.clone()), place, grouping));
            nodes.extend(stage_tree::other_files(Kind::IgnoredFiles, &known_here(status.ignored.clone()), place, grouping));
            nodes
        };
        self.changes_tree.update(cx, |changes, cx| {
            changes.set_nodes(place, build, cx);
            changes.set_empty_text(Some(empty_text), cx);
        });
    }

    /// Stages or unstages files (`performStageOperation`), as they are in the editors, which are saved first.
    fn perform(&mut self, operation: Operation, paths: Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        let Some(repository) = self.repository.clone() else { return };
        if paths.is_empty() {
            return;
        }
        let (this, editors) = (cx.entity(), self.editors.clone());
        cx.defer(move |cx| {
            if let Some(editors) = editors.upgrade() {
                // `FileDocumentManager.saveAllDocuments`.
                cx.with_window(editors.entity_id(), |window, cx| {
                    editors.update(cx, |editors, cx| editors.save_all(SaveReason::Asked, window, cx))
                });
            }
            this.update(cx, |this, cx| this.run_on_index(repository, operation, paths, cx));
        });
    }

    /// Runs the operation off the main thread, then reads the state again.
    fn run_on_index(&mut self, repository: Repository, operation: Operation, paths: Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        let task = cx.background_spawn(async move {
            match operation {
                Operation::Add => repository.add(&paths, false).await,
                Operation::Reset => repository.reset(&paths).await,
                Operation::Revert => repository.revert_unstaged(&paths).await,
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
        let paths = self
            .stage
            .records
            .iter()
            .filter(|record| record.unstaged_status().is_some())
            .map(|record| record.path.clone().into())
            .collect();
        self.perform(Operation::Add, paths, cx);
    }

    /// `GitStashSilentlyAction`: stashes the changes without asking.
    fn stash(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository.clone() else { return };
        let task = cx.background_spawn(async move { repository.stash_push(false, false, "").await });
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
        let included = self.included.borrow();
        let included_changes = self.status.changes.iter().filter(|change| included.contains(MachinePath::new(&change.path)));
        let statuses: Vec<FileStatus> = if self.staging {
            self.stage.records.iter().filter_map(StatusRecord::staged_status).collect()
        } else {
            included_changes.map(|change| change.status).collect()
        };
        let count = |status| statuses.iter().filter(|&&s| s == status).count();
        let unversioned =
            if self.staging { 0 } else { self.status.unversioned.iter().filter(|path| included.contains(MachinePath::new(*path))).count() };
        (count(FileStatus::Added), count(FileStatus::Modified), count(FileStatus::Deleted), unversioned)
    }

    /// The changes tree's selection for the actions on it (`ChangesListView.uiDataSnapshot`).
    pub(crate) fn changes_selection(&self, cx: &App) -> ChangesSelection {
        let tree = self.changes_tree.read(cx);
        let nodes = tree.selected_nodes(cx);
        let mut selection = ChangesSelection {
            changelist: nodes.iter().any(|node| node.id == NodeId::Kind(Kind::Changes)),
            has_changes: !self.status.changes.is_empty(),
            ..Default::default()
        };
        for file in tree.selected_files(cx) {
            let path = self.absolute(&file.path);
            if file.status != Some(FileStatus::Deleted) {
                selection.on_disk.push(path.clone());
            }
            match file.kind {
                Kind::Unversioned => selection.unversioned.push(path),
                Kind::IgnoredFiles => selection.has_ignored = true,
                _ => selection.changes.push(path),
            }
        }
        let exact = nodes.iter().filter_map(|node| match &node.id {
            NodeId::File(Kind::Unversioned | Kind::IgnoredFiles, _, path) => Some(self.absolute(path)),
            _ => None,
        });
        selection.exact = exact.collect();
        if let Some(NodeId::File(kind, _, path)) = tree.tree().read(cx).selected() {
            let status = self.status.changes.iter().find(|change| *kind == Kind::Changes && change.path == *path).map(|c| c.status);
            if status != Some(FileStatus::Deleted) {
                let has_history = status.is_some_and(|status| status != FileStatus::Added);
                selection.lead = Some(Lead { path: self.absolute(path), has_history });
            }
        }
        selection
    }

    /// The files that aren't under version control, or the ignored ones, by path from the repository root.
    pub(crate) fn other_files(&self, kind: Kind) -> Vec<MachinePathBuf> {
        if self.staging {
            let is_shown = |record: &&StatusRecord| if kind.is_ignored() { record.is_ignored() } else { record.is_untracked() };
            return self.stage.records.iter().filter(is_shown).map(|record| record.path.clone().into()).collect();
        }
        if kind.is_ignored() {
            self.status.ignored.clone().into_iter().map(Into::into).collect()
        } else {
            self.status.unversioned.clone().into_iter().map(Into::into).collect()
        }
    }

    /// The staging tree's selection for the actions on it: the files under the selected nodes, each
    /// with the kind it is listed as and its path from the repository root.
    pub(crate) fn stage_selection(&self, cx: &App) -> Vec<(Kind, Option<FileStatus>, MachinePathBuf)> {
        let files = self.stage_tree.read(cx).selected_files(cx);
        files.into_iter().map(|file| (file.kind, file.status, file.path.clone())).collect()
    }

    /// Runs a staging area operation on files from the repository root, as the staging tree's
    /// hover buttons do.
    pub(crate) fn stage_operation(&mut self, operation: Operation, paths: Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        self.perform(operation, paths, cx);
    }

    /// The comparison of a file in the changes tree, from the repository root
    /// (`ChangeDiffRequestProducer`): its change against `HEAD`, or its unversioned content.
    pub(crate) fn change_request(&self, path: &MachinePath) -> Option<crate::change_diff::ChangeRequest> {
        let repository = self.repository.as_ref()?;
        if let Some(change) = self.status.changes.iter().find(|change| change.path == path) {
            let mut request = crate::change_diff::ChangeRequest::local(repository.root(), change, self.head.as_deref());
            request.included = Some(self.included.borrow().contains(path));
            return Some(request);
        }
        self.status.unversioned.iter().any(|p| p == path).then(|| crate::change_diff::ChangeRequest::unversioned(repository.root(), path))
    }

    /// The comparison of a file in the staging tree (`createTwoSidesDiffRequestProducer`):
    /// staged against `HEAD`, unstaged against the index, or an untracked file's content.
    pub(crate) fn stage_request(&self, kind: Kind, path: &MachinePath) -> Option<crate::change_diff::ChangeRequest> {
        let repository = self.repository.as_ref()?;
        let root = repository.root();
        let record = || self.stage.records.iter().find(|record| record.path == path);
        match kind {
            Kind::Staged => Some(crate::change_diff::ChangeRequest::stage(root, record()?, true, self.head.as_deref())),
            Kind::Unstaged => Some(crate::change_diff::ChangeRequest::stage(root, record()?, false, None)),
            Kind::Untracked => Some(crate::change_diff::ChangeRequest::unversioned(root, path)),
            // `MergedProducer` shows a three-way merge, which isn't ported.
            _ => None,
        }
    }

    /// The changes that patches of the staging tree's files are made of (`GitStageCreatePatchActionProvider`): those of a file that
    /// is selected both as staged and as unstaged in one.
    pub(crate) fn stage_changes(&self, files: &[(Kind, MachinePathBuf)]) -> Vec<crate::change_diff::ChangeRequest> {
        let (staged, unstaged): (Vec<_>, Vec<_>) = files.iter().partition(|(kind, _)| *kind == Kind::Staged);
        let request = |(kind, path): &&(Kind, MachinePathBuf)| Some((path.clone(), self.stage_request(*kind, path)?));
        let mut changes: Vec<_> = staged.iter().filter_map(request).collect();
        for (path, change) in unstaged.iter().filter_map(request) {
            match changes.iter_mut().find(|(staged, _)| *staged == path) {
                Some((_, whole)) => whole.after = change.after,
                None => changes.push((path, change)),
            }
        }
        changes.into_iter().map(|(_, change)| change).collect()
    }

    /// `RollbackAction` from the Changes toolbar: the selected changes, or all of them when
    /// nothing is selected (`RollbackChangesDialog.rollbackChanges`).
    pub(crate) fn rollback(&mut self, cx: &mut Context<Self>) {
        let selected = self.changes_tree.read(cx).selected_files(cx);
        let files: Vec<MachinePathBuf> =
            selected.into_iter().filter(|file| file.kind == Kind::Changes).map(|file| file.path.clone()).collect();
        let files = if files.is_empty() { self.status.changes.iter().map(|change| change.path.clone().into()).collect() } else { files };
        cx.emit(Rollback(files));
    }

    /// A double click or Enter in the shown tree (`ChangesViewInputHandler.handleEnterOrDoubleClick`, `GitStagePanel`'s
    /// `processDoubleClickEvent` and `processEnterEvent`): compares the selected files or opens them, as
    /// "Show on Double-Click" says. Those that have nothing to compare open, too.
    fn open_selected(&mut self, opening: Opening, cx: &mut Context<Self>) {
        if VcsAppOption::CompareOnDoubleClick.is_on(cx) && self.has_comparison(cx) {
            self.show_diff(cx);
        } else {
            // In the changes tree Enter leaves the focus where it is.
            cx.emit(EditSelected { focus: self.staging || opening == Opening::DoubleClick });
        }
    }

    /// Whether anything selected can be compared (`selectedDiffableNode`, `EditorTabDiffPreview.hasContent`).
    fn has_comparison(&self, cx: &App) -> bool {
        if self.staging {
            // IntelliJ merges a file with conflicts (`performMergeAction`).
            let has_conflicts = self.stage_tree.read(cx).selected_files(cx).iter().any(|file| file.kind == Kind::Conflicted);
            return !has_conflicts && !self.preview_chain(cx).0.is_empty();
        }
        self.changes_tree.read(cx).selected_files(cx).iter().any(|file| self.change_request(&file.path).is_some())
    }

    /// `ShowDiffAction` on the shown tree's selection.
    pub(crate) fn show_diff(&mut self, cx: &mut Context<Self>) {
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
    pub(crate) fn diff_chain(&self, cx: &App) -> (Vec<crate::change_diff::ChangeRequest>, usize) {
        let tree = self.changes_tree.read(cx);
        let (files, index) = tree.selection_or_all(cx);
        let selected = tree.selected_files(cx).len();
        let chain: Vec<_> = files
            .into_iter()
            .filter(|file| selected > 0 || file.kind == Kind::Changes)
            .filter_map(|file| {
                let mut request = self.change_request(&file.path)?;
                request.group = usize::from(selected == 1 && file.kind == Kind::Unversioned);
                Some(request)
            })
            .collect();
        let index = index.min(chain.len().saturating_sub(1));
        (chain, index)
    }

    /// The changes of the files selected in the changes tree, unversioned ones too.
    pub(crate) fn selected_changes(&self, cx: &App) -> Vec<crate::change_diff::ChangeRequest> {
        self.changes_tree.read(cx).selected_files(cx).iter().filter_map(|file| self.change_request(&file.path)).collect()
    }

    /// The changes of the one change list.
    pub(crate) fn all_changes(&self) -> Vec<crate::change_diff::ChangeRequest> {
        self.status.changes.iter().filter_map(|change| self.change_request(MachinePath::new(&change.path))).collect()
    }

    pub(crate) fn repository(&self) -> Option<&Repository> {
        self.repository.as_ref()
    }

    /// A path from the repository root as an absolute path.
    pub(crate) fn absolute_path(&self, path: &MachinePath) -> MachinePathBuf {
        self.absolute(path)
    }

    /// Where a popup for the changes tree's selection shows, in window coordinates.
    pub(crate) fn changes_popup_location(&self, cx: &App) -> Option<gpui::Point<gpui::Pixels>> {
        self.shown_tree().read(cx).popup_location(cx)
    }

    /// `isCommitButtonDefault`: the focus is anywhere in the view (`GitStagePanel`'s and `ChangesViewCommitPanel`'s).
    fn is_commit_button_default(&self, window: &Window, cx: &App) -> bool {
        popup_window::contains_focus(&self.scope, window, cx)
    }

    /// The Commit button's other actions (`setCustomCommitActions`): Commit and Rebase…
    fn show_commit_options(&mut self, arrow: gpui::Bounds<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(commit) = self.fixed_commit(cx).cloned() else { return };
        let list = OptionList::default();
        let (origin, style) = list.place(OptionButton::width(&self.button_texts(cx).0, window, cx), arrow, cx);
        let text = crate::main_menu::control_text("messages.GitBundle", "commit.action.commit.and.rebase.text", &[], cx);
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let choose = move |_, cx: &mut App| {
            let commit = |_: gpui::AnyView, window: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.commit(Some(AfterCommit::Rebase(commit)), window, cx)).ok();
            };
            handle.update(cx, commit).ok();
        };
        let origin = window.bounds().origin + origin;
        self.options = Some(PopupWindow::open(None, list.entries([ListItem::new("rebase", text)]), style, origin, window, choose, cx));
    }

    /// `CommitWorkflowHandler.setCommitMessage`: a text for the next commit, which goes to the message history, too.
    pub(crate) fn set_commit_message(&mut self, text: &str, cx: &mut Context<Self>) {
        jolt_settings::vcs_configuration::save_commit_message(&self.root, text);
        crate::commit_message::set_message(&self.message, text, cx);
    }

    /// Starts a message for the local changes, all of them where none is ticked (IntelliJ's dialog includes all), and keeps what was
    /// written before among the last ones. With `fixed`, the commit that the text's first line names, committing can go on with a
    /// rebase from there.
    pub(crate) fn start_message(&mut self, text: &str, fixed: Option<Commit>, window: &mut Window, cx: &mut Context<Self>) {
        self.fixed = fixed.map(|commit| (commit, text.lines().next().unwrap_or_default().to_owned()));
        let written = message_text(&self.message, cx);
        if !written.trim().is_empty() && written != text {
            jolt_settings::vcs_configuration::save_commit_message(&self.root, &written);
        }
        crate::commit_message::set_message(&self.message, text, cx);
        window.focus(&self.message.focus_handle(cx), cx);
        if !self.staging && self.included.borrow().is_empty() {
            let mut included = self.included.borrow_mut();
            self.status.changes.iter().for_each(|change| included.set(MachinePath::new(&change.path), true));
            drop(included);
            self.changes_tree.update(cx, |_, cx| {
                cx.emit(ChangesTreeEvent::InclusionChanged);
                cx.notify();
            });
        }
    }

    /// How many files git knows to have changed.
    pub(crate) fn changed_count(&self) -> usize {
        self.status.changes.len()
    }

    /// Whether git knows files that have changed.
    pub(crate) fn has_changes(&self) -> bool {
        !self.status.changes.is_empty()
    }

    /// Whether the caret is in the commit message.
    pub(crate) fn is_message_focused(&self, window: &Window, cx: &App) -> bool {
        self.message.focus_handle(cx).contains_focused(window, cx)
    }

    pub(crate) fn shown_tree(&self) -> &Entity<ChangesTree> {
        if self.staging { &self.stage_tree } else { &self.changes_tree }
    }

    /// The changes, while there is no staging area.
    pub(crate) fn changes_tree(&self) -> Option<&Entity<ChangesTree>> {
        (!self.staging).then_some(&self.changes_tree)
    }

    /// The files under the selected node that are on disk (`VIRTUAL_FILE_ARRAY`).
    pub(crate) fn selected_files(&self, cx: &App) -> Vec<MachinePathBuf> {
        let mut files: Vec<MachinePathBuf> = if self.staging {
            self.stage_selection(cx).into_iter().map(|(.., path)| self.absolute(&path)).collect()
        } else {
            self.changes_selection(cx).on_disk
        };
        // Many files aren't asked about at each frame.
        if files.len() == 1 {
            files.retain(|file| crate::files::exists(file, cx));
        }
        files
    }

    /// The project's folder.
    pub(crate) fn root(&self) -> &MachinePath {
        &self.root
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
            .button(with_view_options(
                ActionButton::new("stage-view-options", "expui/general/show.svg").action("Git.Stage.Ui.Settings", STAGE_TOOLBAR),
                &self.stage_tree,
            ))
            .button(ActionButton::new("stage-expand", general::EXPAND_ALL).action("ExpandAll", STAGE_TOOLBAR).on_click(action(
                |view, cx| {
                    view.stage_tree.update(cx, |changes, cx| changes.expand_all(cx));
                },
            )))
            .button(ActionButton::new("stage-collapse", general::COLLAPSE_ALL).action("CollapseAll", STAGE_TOOLBAR).on_click(action(
                |view, cx| {
                    view.stage_tree.update(cx, |changes, cx| changes.collapse_all(cx));
                },
            )))
            .into_any_element()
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
        let view = this.clone();
        let (has_selected_files, has_selected_changes) = {
            let tree = self.changes_tree.read(cx);
            let files = if tree.tree().read(cx).selected().is_some() { tree.selected_files(cx) } else { tree.all_files() };
            (files.iter().any(|file| !file.kind.is_ignored()), files.iter().any(|file| file.kind == Kind::Changes))
        };
        ActionToolbar::new("changes-toolbar")
            .button(
                ActionButton::new("changes-refresh", "expui/general/refresh.svg")
                    .action("ChangesView.Refresh", CHANGES_VIEW_TOOLBAR)
                    .on_click(action(|view, cx| view.refresh(cx))),
            )
            // `RollbackAction`: while the project has changes. Diff (`ChangesViewShowDiffActionProvider.canShowDiff`): with files
            // to compare, under the selection or else all of them. `ShelveSilentlyAction`: with changes among them.
            .button(
                ActionButton::new("changes-revert", "expui/vcs/revert.svg")
                    .action("ChangesView.Revert", CHANGES_VIEW_TOOLBAR)
                    .disabled(self.status.changes.is_empty())
                    .on_click(action(|view, cx| view.rollback(cx))),
            )
            .button(
                ActionButton::new("changes-diff", "expui/vcs/diff.svg")
                    .action("Diff.ShowDiff", CHANGES_VIEW_TOOLBAR)
                    .disabled(!has_selected_files)
                    .on_click(action(|view, cx| view.show_diff(cx))),
            )
            .button(
                ActionButton::new("changes-shelve", "expui/vcs/shelve.svg")
                    .action("ChangesView.ShelveSilently", CHANGES_VIEW_TOOLBAR)
                    .disabled(!has_selected_changes)
                    .unported(),
            )
            .button(with_view_options(
                ActionButton::new("changes-view-options", "expui/general/show.svg").action("ChangesView.ViewOptions", CHANGES_VIEW_TOOLBAR),
                &self.changes_tree,
            ))
            .separator()
            // `SelectInChangesViewAction`: the last active editor's file, when the tree has it.
            .button(
                ActionButton::new("changes-locate", general::LOCATE)
                    .action("ChangesView.SelectFile", CHANGES_VIEW_TOOLBAR)
                    .disabled(self.last_active_file.as_deref().and_then(|file| self.node_of(file)).is_none())
                    .on_click(move |_, window, cx| {
                        let locate = |view: &mut CommitView, cx: &mut Context<CommitView>| {
                            if let Some(file) = view.last_active_file.clone() {
                                view.select_file(&file, cx);
                                let tree = view.changes_tree.read(cx).tree().clone();
                                window.focus(&tree.focus_handle(cx), cx);
                            }
                        };
                        view.update(cx, locate).ok();
                    }),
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
        // Whole pixels wide (`SimpleColoredComponent.computePreferredSize`).
        let width = jolt_ui::colored_text::fragments_width(&texts, window, cx).ceil();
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
        let (can_commit, (commit_text, push_text)) = (self.can_commit(), self.button_texts(cx));
        let amend_link = theme.color_or("Link.activeForeground", 0x71A1FE);
        let amend = CheckBox::new("amend", "A\u{1B}mend", self.amend).on_toggle({
            let this = cx.weak_entity();
            move |checked, window, cx| {
                this.update(cx, |this, cx| this.set_amend(checked, window, cx)).ok();
            }
        });
        // `CommitActionsPanel.commitButton`, a plain button as long as there are no custom commit actions.
        let commit_button = match self.fixed_commit(cx) {
            None => Button::new("commit", commit_text)
                .default_button(is_default)
                .enabled(can_commit)
                .on_click(cx.listener(|this, _, window, cx| this.commit_pressed(None, window, cx)))
                .into_any_element(),
            Some(_) => {
                let this = cx.weak_entity();
                let show = move |arrow, window: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| this.show_commit_options(arrow, window, cx)).ok();
                };
                OptionButton::new("commit", commit_text)
                    .default_button(is_default)
                    .enabled(can_commit)
                    .tooltip(OptionButton::default_tooltip(cx))
                    .arrow_place(self.options_arrow.clone())
                    .on_click(cx.listener(|this, _, window, cx| this.commit_pressed(None, window, cx)))
                    .on_arrow(show)
                    .into_any_element()
            }
        };
        // `ToggleAmendCommitModeAction.createCustomComponent`.
        let amend_help = jolt_ui::help_tooltip::HelpTooltip::for_action("Vcs.ToggleAmendCommitMode", None, cx)
            .description(jolt_ui::popup_menu::ActionTexts::description("Vcs.ToggleAmendCommitMode", cx).unwrap_or_default());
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
                    .child(amend_help.wrap(div().id("amend-help").child(amend), "amend-tooltip"))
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
                    .child(
                        message_history::button("message-history", &self.root)
                            .on_click(cx.listener(|this, _, window, cx| this.show_message_history(window, cx))),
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
                        .child(self.message_field.track())
                        .child(div().absolute().top_0().left_0().right_0().bottom_0().pl(px(6.)).child(self.message_view.clone())),
                ),
            )
            .children(self.progress.render(insets.base, cx))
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
                    .child(div().flex_none().child(commit_button))
                    .child(
                        div().flex_shrink(1.).min_w_0().overflow_hidden().child(
                            Button::new("commit-and-push", push_text)
                                .enabled(can_commit)
                                .on_click(cx.listener(|this, _, window, cx| this.commit_pressed(Some(AfterCommit::Push), window, cx))),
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
        let tree = self.shown_tree().clone().into_any_element();
        // `ChangesViewPanel`: a line under the toolbar while the tree is scrolled, else the panel's background, which is the trees'.
        let line = match self.changes_tree.read(cx).is_scrolled(cx) {
            true => jolt_ui::scrollbar::content_border(true, cx.theme()),
            false => jolt_ui::current_theme::tree::background(cx.theme()),
        };
        let changes = div().id("changes-tree").flex_1().min_h_0();
        let changes = changes.when(!self.staging, |changes| changes.border_t_1().border_color(line)).child(tree);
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
            )
            .children(self.menu.render(window));
        focus_scope(&self.scope, content)
    }
}

/// The amend link's text for amending the last commit (`dropdown.link.amend`).
const AMEND_LINK: &str = "last commit";

/// `ActionPlaces.CHANGES_VIEW_TOOLBAR`.
const CHANGES_VIEW_TOOLBAR: Option<&str> = Some("ChangesViewToolbar");
/// `GitStagePanel`'s toolbar place (`GIT_STAGE_PANEL_PLACE`).
const STAGE_TOOLBAR: Option<&str> = Some("GitStagePanelPlace");
