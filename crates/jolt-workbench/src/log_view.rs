// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/MainFrame.java
// - plugins/git4idea/backend/src/ui/branch/dashboard/BranchesTreeModel.kt
// - plugins/git4idea/backend/src/ui/branch/dashboard/BranchesDashboardTreeComponent.kt
// - plugins/git4idea/backend/src/ui/branch/dashboard/BranchesInGitLogUiFactoryProvider.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/committed/EditSourceFromChangesBrowserAction.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/ShowDiffWithLocalAction.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/VcsLogChangesBrowser.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/VcsLogAsyncChangesTreeModel.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/VcsLogChangesTreeComponents.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/VcsLogChangeProcessor.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/ShowOnlyAffectedChangesAction.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/VcsTreeModelData.java

//! The Git tool window's Log tab (`MainFrame`): the branches at the left, the commits with their
//! graph in the middle, and the selected commit's changes and details at the right.

mod branches_state;
mod graph_options;
mod kept_filters;
mod view_options;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::oneshot;
use futures::future::BoxFuture;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement, Pixels, Render,
    SharedString, Styled, Window, div, px,
};
use jolt_git::{CommitHash, Progress, RefKind};
use jolt_protocol::{
    ChangeGitLogView, ChangedGitLogView, FindGitLogCommit, FollowGitLogRows, GitLogKept, GitLogView as ViewOfLog, GitLogViewChange,
    ReadGitCommits, ShowGitLog,
};
use jolt_ui::current_theme::{tree, window as window_theme};
use jolt_ui::icons::{general, nodes};
use jolt_ui::search_field::{self, SearchFieldWithExtension};
use jolt_ui::shares::Part;
use jolt_ui::splitter::Splitter;
use jolt_ui::{ActionButton, ActiveTheme};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use jolt_ui::action_toolbar::{self, ActionToolbar};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::expand_stripe_button::ExpandStripeButton;
use jolt_ui::label_balloon::LabelBalloons;
use jolt_ui::list_popup::PopupChain;
use jolt_ui::loading_decorator::LoadingDecorator;
use jolt_ui::popup_menu::{ContextMenu, MenuEntry};
use jolt_ui::tree::{CellState, Tree, TreeLayout, TreeNode, TreeRow};

pub(crate) use kept_filters::LogFilters;

use crate::change_diff::ChangeRequest;
use crate::change_preview::{ChangePreview, ChangePreviewEvent};
use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, OPEN_PREVIEW, TreeKind, under_toolbar};
use crate::commit_details_list::{CommitDetailsList, MAX_COMMITS_TO_LOAD, OpenCommit};
use crate::commit_files::{COPY_REVISION, CommitFiles, FilesRequest, HISTORY, LOG_MENU, REVERT};
use crate::commit_table::{CommitRows, CommitTable, CommitTableEvent, HighlightedRows, Highlights, REWORD};
use crate::commit_view::PreviewChange;
use crate::filter_popups::{FilterKind, FilterOwner, FilterState};
use crate::git::Repository;
use crate::go_to_ref::{GO_TO_REF, GoToRefOwner};
use crate::log_changes::{self, CommitChanges, LogChange};
use crate::log_data::{LogData, LogDataEvent};
use crate::log_filters;
use crate::log_layout;
use crate::main_menu::{git_message, log_message, message};
use crate::stage_tree::{self, Place};
use crate::table_properties;
use crate::workers;
use jolt_settings::log_properties::LogProperty;
use jolt_settings::{LogOption, LogOptions, LogProperties, LogPropertiesChanged};
use jolt_ui::status_text::StatusLine;
use jolt_vcs_log::graph::GraphElement;
use jolt_vcs_log::{AppliedText, CommitCount, CommitPlace, GraphOptions, LogQuery, LogRefs};

/// `IdeActions.ACTION_FIND`, which has a meaning of its own in the branches and in their field.
pub(crate) const FIND: &str = "Find";
const BRANCHES_KEY_CONTEXT: &str = "GitLogBranches";
/// Bound for what is in there, as the log's own shortcuts are ([`crate::go_to_ref::KEY_CONTEXT`]).
pub(crate) const BRANCHES_SHORTCUTS_CONTEXT: &str = "GitLogBranches > !DiffPanel";

const GIT: &str = "messages.GitBundle";
/// Where the project keeps whether the commit details show (`CommonUiProperties.SHOW_DETAILS`).
const SHOW_DETAILS: LogProperty = ("SHOW_DETAILS", true);
/// The same of `MainVcsLogUiProperties.SHOW_ONLY_AFFECTED_CHANGES`.
const SHOW_ONLY_AFFECTED: LogProperty = ("SHOW_ONLY_AFFECTED_CHANGES", false);
const PRESENTATION_SETTINGS: &str = "Vcs.Log.PresentationSettings";
/// `vcs.log.max.changes.shown`.
const SHOWN_CHANGES_LIMIT: usize = 50_000;
/// How many commits' changes stay loaded.
const CHANGES_CACHE_SIZE: usize = 1000;
/// The splitters' default proportions: the branches beside the log
/// (`BranchesInGitLogUiFactoryProvider`, "vcs.branch.view.splitter.proportion"), the table beside
/// the details and the changes over the commit details (`MainFrame`, `CHANGES_SPLITTER_PROPORTION`
/// and `DETAILS_SPLITTER_PROPORTION`).
const BRANCHES_PROPORTION: f32 = 0.3;
/// `SHOW_GIT_BRANCHES_LOG_PROPERTY`.
const SHOW_BRANCHES: LogProperty = ("Show.Git.Branches", true);
/// The same for a further tab, which starts without them.
const SHOW_BRANCHES_IN_TAB: LogProperty = (SHOW_BRANCHES.0, false);
const CHANGES_PROPORTION: f32 = 0.7;
/// How long after a change of what is selected the comparison follows it (`TreeHandlerChangesTreeTracker.updatePreviewQueue`).
const PREVIEW_DELAY: std::time::Duration = std::time::Duration::from_millis(100);
/// The log toolbar's row, under which the table's 1 pixel border runs.
/// `Vcs.Log.TextFilterSettings`: regex and case matching, as buttons in the field.
/// The text filter's options: their buttons, icons and actions (`Vcs.Log.TextFilterSettings`).
const TEXT_FILTER_OPTIONS: [(&str, &str, &str); 2] = [
    ("log-regex", "expui/inline/regex.svg", "Vcs.Log.EnableFilterByRegexAction"),
    ("log-match-case", "expui/inline/matchCase.svg", "Vcs.Log.MatchCaseAction"),
];
/// `TextFilterField.getMinimumSize`: the text filter is at least this wide.
const TEXT_FILTER_MIN_WIDTH: f32 = 150.;

/// The filters the dynamic columns were measured for: the text filter's text and options, and
/// the others.
type MeasuredFilters = (AppliedText, jolt_vcs_log::Filters);

/// `VcsLogClassicFilterUi.VCS_LOG_TEXT_FILTER_HISTORY`.
const TEXT_HISTORY_KEY: &str = "Vcs.Log.Text.Filter.History";
/// `OpenAnotherLogTabAction.InEditor`.
pub(crate) const OPEN_IN_EDITOR: &str = "Vcs.Log.OpenAnotherTabInEditor";
/// What the log asks of the workbench: its context menu at a window position, or a commit to
/// cherry-pick (`VcsCherryPickAction`).
pub enum LogRequest {
    ContextMenu(gpui::Point<Pixels>),
    /// A branches toolbar action (`BranchesDashboardActions`) on the selected refs, or on HEAD.
    BranchToolbar {
        action: &'static str,
        refs: Vec<(RefKind, String)>,
        head: bool,
    },
    CherryPick,
    /// An action on the selected commits, by its id.
    Perform(SharedString),
    /// A right click on a ref in the branches tree.
    BranchMenu {
        kind: RefKind,
        name: String,
        position: gpui::Point<Pixels>,
    },
    /// A right click in the changes browser.
    ChangesMenu(gpui::Point<Pixels>),
    /// Something to do with the commits' files.
    Files(FilesRequest),
    /// The filters changed, and with them the log's tab name (`onDisplayNameChange`).
    DisplayNameChanged,
    /// A branch to choose, whose commits to look for in the current one (`HighlightCherryPickedCommitsAction`).
    ChooseBranchToCompare,
    /// Which commits of `branch` weren't picked to `target`, for [`GitLogView::compared`].
    CompareBranches {
        branch: String,
        target: String,
        number: usize,
    },
    /// The commits of this branch aren't compared any more, as others show.
    ComparisonEnded(String),
    /// The log doesn't show a commit it was to go to: the filters leave it out, or it isn't there (`handleCommitNotFound`).
    CommitNotShown {
        target: CommitTarget,
        filtered_out: bool,
    },
    /// A text to go to is neither a reference nor a hash.
    NotAHash(String),
    /// To collapse all linear branches of the graph, or to expand them (`CollapseOrExpandGraphAction`).
    CollapseBranches(bool),
    /// Another tab of the log in the editor, with the same filters (`OpenAnotherLogTabAction.InEditor`).
    OpenInEditor,
}

/// A commit to go to, and the file to select among its changes, from the repository's root.
#[derive(Clone, Debug)]
pub struct CommitTarget {
    /// Its whole hash, or what it starts with if it is a text.
    pub hash: String,
    pub path: Option<MachinePathBuf>,
    /// It was asked for by a text, which may be a reference too (`jumpToHash`): the message about a commit that isn't shown says so.
    pub is_text: bool,
}

impl CommitTarget {
    /// `AbstractVcsLogUi.getCommitPresentation`.
    pub(crate) fn presentation(&self, cx: &App) -> SharedString {
        let prefix = if self.is_text { "vcs.log.commit.or.reference.prefix" } else { "vcs.log.commit.prefix" };
        log_message(prefix, &[crate::change_diff::short_hash(&self.hash)], cx)
    }
}

/// The worker filters the log.
struct Filtering {
    is_increase: bool,
    _task: gpui::Task<()>,
}

/// What the table shows, as the worker told it.
#[derive(Default)]
struct Viewed {
    /// The reading of the log that it is of.
    reading: u64,
    query: LogQuery,
    is_collapsible: bool,
    can_request_more: bool,
    /// Why the filters don't work.
    error: Option<String>,
}

/// A view of the log that the worker was asked for.
struct AskedView {
    query: LogQuery,
    /// What the table had selected of which view, and what it was scrolled to.
    kept: Option<GitLogKept>,
    /// It has the same commits as the one before, but for those that are collapsed.
    is_change: bool,
    /// Whether nothing is selected in it.
    clears_selection: bool,
    /// Gone once it shows.
    waits: Option<oneshot::Sender<()>>,
}

/// What the columns are measured again for if it isn't the same: what filters the log.
fn measured_for(query: &LogQuery) -> Option<MeasuredFilters> {
    let has_filters = !query.text.is_empty() || !query.filters.is_empty();
    has_filters.then(|| (query.text.clone(), query.filters.clone()))
}

impl gpui::EventEmitter<LogRequest> for GitLogView {}

pub struct GitLogView {
    /// The repository's log, which the histories of files read too, and what it last read.
    data: Entity<LogData>,
    refs: Arc<LogRefs>,
    /// The commit to go to once the log is read, and the wait for where another one is.
    target: Option<CommitTarget>,
    finding: Option<gpui::Task<()>>,
    /// Whether the first commit is to be selected once there are some.
    awaits_first: bool,
    go_to_ref: Option<crate::go_to_ref::Shown>,
    path_to_select: Option<MachinePathBuf>,
    /// The commits table.
    table: Entity<CommitTable>,
    /// The wait for which commits are selected.
    reading_selection: Option<gpui::Task<()>>,
    /// The selected commits the details and changes were last asked for, and the reading of the changes, which ends when others are.
    shown: Vec<CommitHash>,
    reading_changes: Progress,
    /// The selected commits' details.
    details: Entity<CommitDetailsList>,
    options_popup: Option<PopupChain>,
    menu: ContextMenu,
    compared: Option<view_options::ComparedBranch>,
    /// How many comparisons were asked for.
    comparisons: usize,
    balloons: LabelBalloons<Self>,
    /// The selected commits' changes (`VcsLogUtil.collectChanges`), once they are read.
    read_changes: Option<Rc<CommitChanges>>,
    /// Those of them that the tree shows, for their comparisons.
    shown_changes: Rc<CommitChanges>,
    /// Whether only changes of the Paths filter's files show (`MainVcsLogUiProperties.SHOW_ONLY_AFFECTED_CHANGES`), and the paths
    /// the tree was built for.
    only_affected: bool,
    affected_paths: Option<Vec<String>>,
    /// Whether commits with more than [`SHOWN_CHANGES_LIMIT`] changes show them, as asked for the selected ones.
    shows_too_many: bool,
    /// Whether the commit details show below the changes (`CommonUiProperties.SHOW_DETAILS`).
    show_details: bool,
    /// The changes of commits loaded so far, by hash.
    changes_cache: HashMap<CommitHash, Rc<CommitChanges>>,
    /// The branches tree's search field (`BranchesTreeSearchField`), the pattern the tree was
    /// last filtered with (`BranchesFilteringSpeedSearch`, a `FILTER_DEBOUNCE_MS` after typing)
    /// and the pending filtering.
    branch_search: Entity<jolt_ui::text_field::TextField>,
    branch_pattern: String,
    branch_filtering: Option<gpui::Task<()>>,
    /// Whether the filter left no ref, which the field shows (`noHits`).
    branch_no_hits: bool,
    /// What was open and selected in the tree.
    branches_look: branches_state::BranchesLook,
    /// The text filter (`VcsLogTextFilter`) and its regex and match case options.
    text_filter: Entity<jolt_ui::text_field::TextField>,
    text_history: Entity<jolt_ui::search_history::SearchHistory>,
    /// The text the filter applies (`TextFilterModel`), set on Enter, on leaving the field or by
    /// its clear icon: with `vcs.log.filter.text.on.the.fly` off, typing doesn't filter. And
    /// whether the field had the focus at the last frame.
    applied_filter: String,
    filter_focused: std::cell::Cell<bool>,
    regex: bool,
    match_case: bool,
    project_root: MachinePathBuf,
    properties: LogProperties,
    /// Whether the branches show ([`SHOW_BRANCHES`]), in a log that has them.
    branches_property: Option<LogProperty>,
    /// Whether the filters are kept for the next time.
    keeps_filters: bool,
    is_in_front: bool,
    /// It is in a tab of the editor rather than in the tool window.
    in_editor: bool,
    /// Something was read that it doesn't show yet.
    is_behind: bool,
    /// The branches tree (`BranchesTreeComponent`), each node's icon and text.
    branches_tree: Entity<Tree<String>>,
    branch_cells: HashMap<String, (Option<&'static str>, String)>,
    /// The selected commit's changes (`VcsLogChangesBrowser`'s tree).
    changes_tree: Entity<ChangesTree>,
    /// The comparison of its selected change (`FrameDiffPreview`), and whether it has to follow the tree once it shows.
    preview: Entity<ChangePreview>,
    preview_is_due: bool,
    preview_update: Option<gpui::Task<()>>,
    /// The filters the table's columns were measured for.
    measured_filters: Option<MeasuredFilters>,
    /// The Branch, User and Date filters (`VcsLogClassicFilterUi`'s models), the values filtered
    /// by lately, and the filter popup showing.
    filter: FilterState,
    options: GraphOptions,
    viewed: Viewed,
    /// The wait for other commits, and whether only more are looked for with the same filters.
    filtering: Option<Filtering>,
    /// The wait for the same commits with others of them collapsed.
    changing: Option<gpui::Task<()>>,
    /// How many commits to look for.
    count: CommitCount,
    /// Shows that the log is read or filtered.
    progress: Entity<LoadingDecorator>,
    /// A fetch runs, which disables Fetch (`GitFetch.update`).
    fetching: bool,
}

impl FilterOwner for GitLogView {
    fn log_data(&self) -> &Entity<LogData> {
        &self.data
    }

    fn refs(&self) -> &Arc<LogRefs> {
        &self.refs
    }

    fn filter(&self) -> &FilterState {
        &self.filter
    }

    fn filter_mut(&mut self) -> &mut FilterState {
        &mut self.filter
    }

    fn apply_filters(&mut self, cx: &mut Context<Self>) {
        self.filters_changed(cx);
    }
}

impl gpui::EventEmitter<crate::commit_view::ShowDiff> for GitLogView {}
impl gpui::EventEmitter<PreviewChange> for GitLogView {}

impl GitLogView {
    /// The project's log, filtered as when it was last open.
    pub fn new(root: MachinePathBuf, cx: &mut Context<Self>) -> Self {
        let (data, properties) = (cx.new(|cx| LogData::new(root.clone(), cx)), LogProperties::of_log(&root));
        let filters = LogFilters::kept(&properties, cx);
        let mut view = Self::with(root, data, properties, filters, Some(SHOW_BRANCHES), cx);
        view.is_in_front = true;
        view.refresh(cx);
        view
    }

    /// A further tab of a log, by its number: filtered by `filters`, or as when it was last open.
    pub(crate) fn in_tab(
        root: MachinePathBuf,
        data: Entity<LogData>,
        number: u64,
        filters: Option<LogFilters>,
        cx: &mut Context<Self>,
    ) -> Self {
        let properties = LogProperties::of_tab(&root, number);
        if let Some(filters) = &filters {
            filters.keep(&properties);
        }
        let filters = filters.unwrap_or_else(|| LogFilters::kept(&properties, cx));
        Self::with(root, data, properties, filters, Some(SHOW_BRANCHES_IN_TAB), cx).behind(cx)
    }

    /// The log of the commits that an update brought, `start..end` (`GitUpdateInfoAsLog.MyLogUiFactory`): a plain one without the
    /// branches, which isn't kept. The paths of the Git settings page filter it, too.
    pub(crate) fn of_update(root: MachinePathBuf, data: Entity<LogData>, range: String, cx: &mut Context<Self>) -> Self {
        let properties = LogProperties::of_updates(&root);
        let paths = crate::update_info_filter::update_paths(&root);
        let filters = jolt_vcs_log::Filters { branch: Some(vec![range]), paths, ..Default::default() };
        let filters = LogFilters { filters, ..Default::default() };
        Self { keeps_filters: false, ..Self::with(root, data, properties, filters, None, cx) }.behind(cx)
    }

    /// Has it take in what was read once it comes to the front.
    fn behind(mut self, cx: &mut Context<Self>) -> Self {
        self.is_behind = self.data.read(cx).reading() > 0;
        self.update_progress(cx);
        self
    }

    /// Has it look as in a tab of the editor.
    pub(crate) fn in_editor(mut self, cx: &mut Context<Self>) -> Self {
        self.in_editor = true;
        self.details.update(cx, |details, _| details.set_pane(crate::commit_details::Pane::Editor));
        self
    }

    fn with(
        root: MachinePathBuf,
        data: Entity<LogData>,
        properties: LogProperties,
        filters: LogFilters,
        branches_property: Option<LogProperty>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&data, |this: &mut Self, data, event: &LogDataEvent, cx| match event {
            LogDataEvent::Reading => {
                this.update_progress(cx);
                cx.notify();
            }
            LogDataEvent::Read => {
                this.log_read(data, cx);
                this.update_progress(cx);
            }
        })
        .detach();
        let view = cx.weak_entity();
        let table = cx.new(|cx| {
            let view = view.clone();
            let empty_text = move |cx: &App| view.upgrade().map(|view| Self::empty_text(&view, cx)).unwrap_or_default();
            CommitTable::new(root.clone(), Vec::new(), empty_text, cx)
        });
        table_properties::apply(&properties, &table, cx);
        cx.observe_global::<LogPropertiesChanged>(|this: &mut Self, cx| {
            table_properties::apply(&this.properties, &this.table, cx);
            cx.notify();
        })
        .detach();
        let kept = properties.clone();
        cx.subscribe(&table, move |this: &mut Self, table, event: &CommitTableEvent, cx| match event {
            CommitTableEvent::SelectionChanged => this.selection_changed(cx),
            CommitTableEvent::ContextMenu(position) => cx.emit(LogRequest::ContextMenu(*position)),
            CommitTableEvent::GraphClicked(element) => this.graph_clicked(*element, cx),
            CommitTableEvent::DoubleClicked => {}
            CommitTableEvent::Perform(id) => this.perform_on_changes(id, cx),
            CommitTableEvent::LayoutChanged => table_properties::keep(&kept, table.read(cx)),
            CommitTableEvent::OpenCommit(hash) => this.show_commit(CommitTarget { hash: hash.clone(), path: None, is_text: true }, cx),
            CommitTableEvent::ViewGone => this.refilter(false, cx),
            CommitTableEvent::MoreAwaited => {
                this.request_more(cx);
            }
        })
        .detach();
        let branches_layout = TreeLayout::from_theme(cx);
        let branches_tree = cx.new(|cx| {
            let (view, measured) = (view.clone(), view.clone());
            let renderer = move |row: &TreeRow<String>, state: CellState, _: &mut Window, cx: &mut App| {
                let Some(view) = view.upgrade() else { return jolt_ui::tree::paint_nothing() };
                let foreground = tree::foreground(cx.theme());
                let cell = ColoredCell::new(state.row_height);
                let view = view.read(cx);
                // `SpeedSearchUtil.applySpeedSearchHighlighting`: the filter's matches in the text.
                let text = |text: &String| {
                    let ranges = view.branch_matcher().and_then(|matcher| matcher.match_ranges(text)).unwrap_or_default();
                    crate::branches_popup::highlighted(text, &ranges, foreground)
                };
                match view.branch_cells.get(&row.id) {
                    Some((Some(path), label)) => jolt_ui::tree::paint_element(cell.icon(*path).append_all(text(label))),
                    Some((None, label)) => jolt_ui::tree::paint_element(cell.append_all(text(label))),
                    None => jolt_ui::tree::paint_nothing(),
                }
            };
            // `TreeHoverListener` and `SmartExpander`, as `BranchesTreeComponent` installs them.
            let mut tree = Tree::new(branches_layout, renderer, cx).hover_painting(true).smart_expander(true).scrolls_sideways(false);
            tree.set_cell_width(move |row, window, cx| {
                let Some(view) = measured.upgrade() else { return 0. };
                let Some((icon, label)) = view.read(cx).branch_cells.get(&row.id) else { return 0. };
                let cell = ColoredCell::new(0.).append(Fragment::new(label.clone(), gpui::black()));
                icon.iter().fold(cell, |cell, path| cell.icon(*path)).preferred_width(window, cx)
            });
            tree
        });
        // The changes browser's tree (`VcsLogChangesBrowser`) in its scroll pane, which keeps a pixel at its top.
        let options = ChangesTreeOptions {
            kind: TreeKind::Browser,
            project: root.clone(),
            icon: commit_file_icon,
            inclusion: None,
            // `ChangesBrowserBase` registers Show Diff's shortcut on itself, and Edit Source has its own in its menu.
            actions: &["Diff.ShowDiff", OPEN_PREVIEW, "Diff.ShowStandaloneDiff", "EditSource", COPY_REVISION],
            opens: true,
        };
        let changes_tree = cx.new(|cx| ChangesTree::new(options, cx));
        changes_tree.update(cx, |tree, cx| tree.set_empty_text(Some("Select commit to view changes".into()), cx));
        // The branches tree's popup (`BranchesTreeComponent`'s `Git.Branch` actions for the ref) and
        // the changes browser's (`Vcs.RepositoryChangesBrowserMenu`).
        cx.subscribe(&branches_tree, |this: &mut Self, tree, event: &jolt_ui::tree::TreeEvent<String>, cx| {
            if let jolt_ui::tree::TreeEvent::SelectionChanged(_) | jolt_ui::tree::TreeEvent::ExpansionChanged(_) = event {
                this.branches_used(cx);
            }
            // The branches toolbar's actions follow the tree's selection.
            if let jolt_ui::tree::TreeEvent::SelectionChanged(_) = event {
                cx.notify();
            }
            if let jolt_ui::tree::TreeEvent::ContextMenu { id, position } = event
                && let Some(id) = id.as_ref().or(tree.read(cx).selected()).cloned()
                && let Some((group, name)) = id.split_once('/')
            {
                let kind = match group {
                    "Local" => RefKind::LocalBranch,
                    "Remote" => RefKind::RemoteBranch,
                    "Tags" => RefKind::Tag,
                    _ => return,
                };
                // A folder's node isn't a ref.
                if this.refs.refs.iter().any(|r| r.kind == kind && r.name == name) {
                    cx.emit(LogRequest::BranchMenu { kind, name: name.to_owned(), position: *position });
                }
            }
        })
        .detach();
        cx.subscribe(&changes_tree, |this: &mut Self, _, event: &ChangesTreeEvent, cx| match event {
            ChangesTreeEvent::ContextMenu(position) => cx.emit(LogRequest::ChangesMenu(*position)),
            ChangesTreeEvent::Open(_) => this.show_diff(cx),
            ChangesTreeEvent::Perform(id) if id == OPEN_PREVIEW => this.show_diff(cx),
            ChangesTreeEvent::Perform(id) => this.perform_on_changes(id, cx),
            // The toolbar's actions follow the selection, too.
            ChangesTreeEvent::SelectionChanged { .. } => {
                this.update_preview(cx);
                cx.notify();
            }
            _ => {}
        })
        .detach();
        let (show_details, only_affected) = (properties.is_on(SHOW_DETAILS), properties.is_on(SHOW_ONLY_AFFECTED));
        let options = graph_options::kept_options(&properties);
        let mut to_parents = LogOption::ChangesToParents.is_on(cx);
        cx.observe_global::<LogOptions>(move |this: &mut Self, cx| {
            let now = LogOption::ChangesToParents.is_on(cx);
            if std::mem::replace(&mut to_parents, now) != now {
                this.rebuild_changes(cx);
                this.update_preview(cx);
            }
            if !LogOption::DiffPreview.is_on(cx) {
                this.preview.update(cx, |preview, cx| preview.clear(cx));
                this.preview_is_due = true;
            }
            cx.notify();
        })
        .detach();
        let preview = cx.new(|cx| ChangePreview::of_tree(root.clone(), cx));
        cx.subscribe(&preview, |this: &mut Self, _, event: &ChangePreviewEvent, cx| {
            if let ChangePreviewEvent::WentTo(change) = event {
                this.select_shown(change, cx);
            }
        })
        .detach();
        let LogFilters { filters, text: AppliedText { text: applied_filter, is_regex: regex, match_case } } = filters;
        let text_filter = cx.new(jolt_ui::text_field::TextField::new);
        text_filter.update(cx, |field, cx| field.set_text(&applied_filter, cx));
        let text_history = jolt_settings::search_history(&text_filter, TEXT_HISTORY_KEY, cx);
        // `TextFilterField.onFocusLost` only applies the filter.
        text_history.update(cx, |history, _| history.remember_on_blur(false));
        let details = cx.new(|cx| CommitDetailsList::new(root.clone(), cx));
        cx.subscribe(&details, |this, _, OpenCommit(hash), cx| {
            this.show_commit(CommitTarget { hash: hash.clone(), path: None, is_text: false }, cx);
        })
        .detach();
        Self {
            filter: FilterState::new(filters, LogProperties::of_log(&root)),
            project_root: root,
            properties,
            branches_property,
            keeps_filters: true,
            is_in_front: false,
            in_editor: false,
            is_behind: false,
            data,
            refs: Arc::default(),
            table,
            branches_tree,
            branch_cells: HashMap::new(),
            branch_search: {
                let field = cx.new(jolt_ui::text_field::TextField::new);
                field.update(cx, |field, _| {
                    field.clear_on_escape();
                    // They go to the tree.
                    field.claim_keys(&["up", "down"]);
                });
                cx.subscribe(&field, |this: &mut Self, field, _: &jolt_ui::text_field::TextFieldEvent, cx| {
                    let pattern = field.read(cx).text().to_owned();
                    // `filterPattern.debounce(GitBranchesTreeUtil.FILTER_DEBOUNCE_MS)`.
                    this.branch_filtering = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(BRANCH_FILTER_DEBOUNCE).await;
                        this.update(cx, |this, cx| this.filter_branches(pattern, cx)).ok();
                    }));
                })
                .detach();
                field
            },
            branch_pattern: String::new(),
            branch_filtering: None,
            branch_no_hits: false,
            branches_look: Default::default(),
            changes_tree,
            preview,
            preview_is_due: true,
            preview_update: None,
            measured_filters: None,
            options,
            viewed: Viewed::default(),
            filtering: None,
            changing: None,
            count: CommitCount::default(),
            progress: log_layout::progress(cx),
            fetching: false,
            read_changes: None,
            shown_changes: Rc::default(),
            only_affected,
            affected_paths: None,
            shows_too_many: false,
            show_details,
            changes_cache: HashMap::new(),
            text_filter,
            text_history,
            applied_filter,
            filter_focused: Default::default(),
            regex,
            match_case,
            target: None,
            finding: None,
            awaits_first: false,
            go_to_ref: None,
            path_to_select: None,
            reading_selection: None,
            shown: Vec::new(),
            reading_changes: Progress::default(),
            details,
            options_popup: None,
            menu: ContextMenu::default(),
            compared: None,
            comparisons: 0,
            balloons: LabelBalloons::new(|this: &mut Self| &mut this.balloons),
        }
    }

    /// All that the log is filtered by.
    pub(crate) fn filters(&self) -> LogFilters {
        let text = AppliedText { text: self.applied_filter.clone(), is_regex: self.regex, match_case: self.match_case };
        LogFilters { filters: self.filter.set.clone(), text }
    }

    /// Whether the repository has remotes to fetch from.
    pub fn has_remotes(&self) -> bool {
        !self.refs.remotes.is_empty()
    }

    pub fn set_fetching(&mut self, fetching: bool, cx: &mut Context<Self>) {
        self.fetching = fetching;
        cx.notify();
    }

    /// Reads the log again, off the main thread.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.data.update(cx, |data, cx| data.refresh(cx));
    }

    /// The log was read: the selection follows its commits into the new one (`show_commits`).
    /// Whether a strip shows that the log is read or filtered. Looking for more commits doesn't count (`VcsLogUiUtil.isProgressVisible`).
    fn update_progress(&mut self, cx: &mut Context<Self>) {
        let is_filtering = self.filtering.as_ref().is_some_and(|filtering| !filtering.is_increase);
        let loads = self.data.read(cx).loading() || is_filtering;
        self.progress.update(cx, |progress, cx| progress.set_loading(loads, cx));
    }

    /// Shows a part that tells that the log is busy, for the debug port.
    pub(crate) fn show_busy(&mut self, part: &str, on: bool, cx: &mut Context<Self>) -> Result<(), String> {
        match part {
            "strip" => self.progress.update(cx, |progress, cx| progress.set_loading(on, cx)),
            "dots" => self.table.update(cx, |table, cx| table.show_more(on, cx)),
            "goto" => self.go_to_ref.as_ref().ok_or("the popup isn't open")?.show_busy(on, cx),
            _ => return Err("expected strip, dots or goto".into()),
        }
        Ok(())
    }

    /// Tells whether the tab is the one in front. Another one waits with what is read (`PostponableLogRefresher`).
    pub(crate) fn set_in_front(&mut self, is_in_front: bool, cx: &mut Context<Self>) {
        self.is_in_front = is_in_front;
        if is_in_front {
            self.catch_up(cx);
        }
    }

    /// Shows what was read while another tab was in front (`setValid`).
    pub(crate) fn catch_up(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.is_behind) {
            self.show_read(self.data.clone(), cx);
        }
    }

    fn log_read(&mut self, data: Entity<LogData>, cx: &mut Context<Self>) {
        if self.is_in_front {
            self.show_read(data, cx);
        } else {
            self.is_behind = true;
        }
    }

    /// Whether it shows the commit, collapsed or not.
    pub(crate) fn shows_commit(&self, hash: &str, cx: &mut App) -> gpui::Task<bool> {
        let Some(view) = self.table.read(cx).rows().view() else { return gpui::Task::ready(false) };
        let request = FindGitLogCommit { view, hash: hash.to_owned(), is_start: false, or_before: false };
        let place = workers::ask(&self.project_root, |_| request, cx);
        cx.background_spawn(async move { matches!(place.await.flatten(), Some(CommitPlace::Row(_) | CommitPlace::Collapsed(_))) })
    }

    fn show_read(&mut self, data: Entity<LogData>, cx: &mut Context<Self>) {
        if data.read(cx).error().is_none() {
            self.refs = data.read(cx).refs().clone();
            let _ = self.rebuild_branches(cx);
            self.refilter(false, cx);
        } else {
            self.target = None;
        }
        self.settle_go_to_ref(cx);
        cx.notify();
    }

    /// The repository's branches and tags.
    pub(crate) fn refs(&self) -> &Arc<LogRefs> {
        &self.refs
    }

    fn repository<'a>(&self, cx: &'a App) -> Option<&'a Repository> {
        self.data.read(cx).repository()
    }

    /// `GitLogBranchOperationsActionGroup` for one selected commit without branches but the
    /// current one (local or remote): `GitRebaseOntoCommitAction`'s text (GitBundle
    /// `branches.rebase.onto.selected.commit` with the current branch quoted), shown while the
    /// commit isn't in the current branch, and in the detached state.
    pub(crate) fn rebase_onto_text(&self, cx: &App) -> Option<String> {
        let table = self.table.read(cx);
        let row = table.selection().single_row()?;
        let shown = table.rows().row(row)?;
        let branched = self.refs.refs_of(&shown.commit.hash.to_string()).iter().any(|r| match r.kind {
            RefKind::LocalBranch => self.refs.current_branch.as_deref() != Some(r.name.as_str()),
            RefKind::RemoteBranch => true,
            RefKind::Tag => false,
        });
        if branched {
            return None;
        }
        // `getCurrentBranchTruncatedPresentation`: HEAD's commit while no branch is checked out.
        let current = match &self.refs.current_branch {
            Some(_) if shown.is_on_current_branch => return None,
            Some(branch) => branch,
            None => crate::change_diff::short_hash(self.refs.head.as_ref()?),
        };
        Some(message(GIT, "branches.rebase.onto.selected.commit", &[&crate::branches_popup::quoted(current)], cx))
    }

    /// Other filters look for few commits first (`CommitCountUpdate.RESET`).
    fn filters_changed(&mut self, cx: &mut Context<Self>) {
        if self.keeps_filters {
            self.filters().keep(&self.properties);
        }
        self.count = CommitCount::default();
        self.refilter(false, cx);
        cx.emit(LogRequest::DisplayNameChanged);
    }

    /// `VisiblePackRefresherImpl.MyTask`: has the log filtered. What shows stays until then. `is_increase` when more commits are
    /// looked for than before.
    fn refilter(&mut self, is_increase: bool, cx: &mut Context<Self>) {
        (self.filtering, self.changing) = (None, None);
        let LogFilters { filters, text } = self.filters();
        let show_long_edges = self.properties.is_on(view_options::LONG_EDGES);
        let query = LogQuery { text, filters, options: self.options, count: self.count, show_long_edges };
        let wanted = self.table.read(cx).wanted_rows(measured_for(&query) != self.measured_filters, cx);
        let asked = AskedView { query: query.clone(), kept: wanted.kept.clone(), is_change: false, clears_selection: false, waits: None };
        let view = workers::ask(&self.project_root, |folder| ShowGitLog { folder, query, wanted }, cx);
        let view = Box::pin(async move { view.await.flatten().map(ChangedGitLogView::View) });
        if let Some(task) = self.show_when_made(asked, view, cx) {
            self.filtering = Some(Filtering { is_increase, _task: task });
            self.update_progress(cx);
            self.table.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    /// Has others of the commits collapsed, or the graph drawn in another way. The table doesn't scroll.
    fn change_view(&mut self, change: GitLogViewChange, cx: &mut Context<Self>) {
        self.change_view_for(change, None, cx);
    }

    /// The same, where `waits` is gone once that shows. Nothing stays selected then.
    fn change_view_for(&mut self, change: GitLogViewChange, waits: Option<oneshot::Sender<()>>, cx: &mut Context<Self>) {
        let wanted = self.table.read(cx).wanted_rows(false, cx);
        let Some(kept) = wanted.kept.clone() else { return };
        let mut query = self.viewed.query.clone();
        if let GitLogViewChange::LongEdges(show_long_edges) = change {
            query.show_long_edges = show_long_edges;
        }
        let request = ChangeGitLogView { view: kept.view, change, wanted };
        let asked = AskedView { query, kept: Some(kept), is_change: true, clears_selection: waits.is_some(), waits };
        let view = workers::ask(&self.project_root, |_| request, cx);
        if let Some(task) = self.show_when_made(asked, view, cx) {
            self.changing = Some(task);
        }
    }

    /// Shows what the worker makes: at once if that takes no time, or else this gives what waits for it.
    fn show_when_made(
        &mut self,
        mut asked: AskedView,
        view: BoxFuture<'static, Option<ChangedGitLogView>>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Task<()>> {
        /// How often the selection is followed. Behind a slow connection it could go on changing for long.
        const MOST_FOLLOWED: usize = 3;
        let later = match workers::in_time(view, cx) {
            Ok(view) => {
                self.view_made(asked, view, cx);
                return None;
            }
            Err(later) => later,
        };
        Some(cx.spawn(async move |this, cx| {
            let mut made = later.await;
            for _ in 0..MOST_FOLLOWED {
                let Some(ChangedGitLogView::View(view)) = &mut made else { break };
                let number = view.number;
                let Ok(Some(rows)) = this.update(cx, |this, cx| this.follow_selection(&mut asked, number, cx)) else { break };
                view.kept = rows.await.flatten();
            }
            this.update(cx, |this, cx| this.view_made(asked, made, cx)).ok();
        }))
    }

    /// Where the selected rows are in another view, if others were selected when that was asked for.
    fn follow_selection(
        &self,
        asked: &mut AskedView,
        view: u64,
        cx: &mut App,
    ) -> Option<BoxFuture<'static, Option<Option<jolt_vcs_log::KeptRows>>>> {
        let table = self.table.read(cx);
        let kept = GitLogKept { view: table.rows().view()?, rows: table.rows_to_follow(cx) };
        let is_same = |asked: &GitLogKept| asked.view == kept.view && CommitTable::has_same_selection(&asked.rows, &kept.rows);
        if asked.kept.as_ref().is_some_and(is_same) {
            return None;
        }
        let request = FollowGitLogRows { before: kept.view, view, rows: kept.rows.clone() };
        asked.kept = Some(kept);
        Some(workers::ask(&self.project_root, |_| request, cx))
    }

    fn view_made(&mut self, asked: AskedView, made: Option<ChangedGitLogView>, cx: &mut Context<Self>) {
        if !asked.is_change {
            self.filtering = None;
        }
        self.changing = None;
        match made {
            Some(ChangedGitLogView::View(view)) => self.show_view(asked, view, cx),
            Some(ChangedGitLogView::Gone) => self.refilter(false, cx),
            Some(ChangedGitLogView::Unchanged) | None => {}
        }
        self.update_progress(cx);
        if let Some(target) = self.target.take() {
            self.show_commit(target, cx);
        }
    }

    /// More commits that the filters let through (`moreCommitsNeeded`). Whether there may be some.
    fn request_more(&mut self, cx: &mut Context<Self>) -> bool {
        if self.filtering.is_none() && self.viewed.can_request_more {
            self.count = self.count.next();
            self.refilter(true, cx);
            return true;
        }
        self.filtering.is_some()
    }

    /// `VcsLogGraphTable.updateDataPack`.
    fn show_view(&mut self, asked: AskedView, view: ViewOfLog, cx: &mut Context<Self>) {
        let AskedView { query, kept: before, is_change, clears_selection, waits } = asked;
        let ViewOfLog { number, reading, rows, graph_width, is_collapsible, can_request_more, stage, error, first, kept } = view;
        let permanent_changed = reading != self.viewed.reading;
        if !is_change {
            self.count = stage;
        }
        self.viewed = Viewed { reading, query, is_collapsible, can_request_more, error };
        // `updateDataPack`: other filters measure the dynamic columns again.
        let filters = measured_for(&self.viewed.query);
        if filters != self.measured_filters {
            self.measured_filters = filters;
            self.table.update(cx, |table, _| table.measure_columns_again());
        }
        self.update_comparison(permanent_changed, cx);
        let mut rows = CommitRows::of_view(number, rows, graph_width, first);
        rows.is_collapsible = is_collapsible;
        rows.can_request_more = can_request_more;
        rows.highlights = self.highlights(cx);
        rows.refs = self.refs.clone();
        rows.repository = self.repository(cx).cloned();
        self.table.update(cx, |table, cx| {
            let before = before.map(|before| before.rows).unwrap_or_default();
            table.set_rows(rows, (&before, kept.as_ref()), permanent_changed, !is_change, cx);
            if clears_selection {
                table.clear_selection(cx);
            }
        });
        // `VcsLogAsyncChangesTreeModel.affectedPaths`.
        if self.only_affected && self.affected_paths != self.filter.set.paths {
            self.rebuild_changes(cx);
            self.update_preview(cx);
        }
        if !is_change {
            self.settle_first(cx);
        }
        drop(waits);
        cx.notify();
    }

    fn highlights(&self, cx: &App) -> Highlights {
        let filters = &self.viewed.query.filters;
        let filtered_by_me = filters.user.as_ref().is_some_and(|values| values.iter().all(|value| value == jolt_vcs_log::filters::ME));
        let is_on = |property| self.properties.is_on(property);
        let highlights_branch =
            is_on(view_options::CURRENT_BRANCH) && jolt_vcs_log::filters::highlights_current_branch(filters.branch.as_deref(), &self.refs);
        Highlights {
            rows: if highlights_branch { HighlightedRows::CurrentBranch } else { HighlightedRows::None },
            are_mine_bold: is_on(view_options::MY_COMMITS) && !filtered_by_me && self.data.read(cx).highlights_mine(),
            are_merges_gray: is_on(view_options::MERGE_COMMITS),
            not_picked: self.compared.as_ref().and_then(|compared| compared.not_picked.clone()),
        }
    }

    /// Something else is to be highlighted.
    fn highlight_again(&mut self, cx: &mut Context<Self>) {
        let highlights = self.highlights(cx);
        self.table.update(cx, |table, cx| table.set_highlights(highlights, cx));
        cx.notify();
    }

    /// Selects the first commit if that is awaited and there is one, or gives it up when none will come.
    fn settle_first(&mut self, cx: &mut Context<Self>) {
        let is_empty = self.table.read(cx).rows().len() == 0;
        if self.awaits_first && !is_empty {
            self.table.update(cx, |table, cx| {
                table.take_focus(cx);
                table.jump_to_row(0, cx);
            });
        }
        self.awaits_first &= is_empty && self.data.read(cx).loading();
    }

    /// Shows a tab that was opened for the history of folders: only their changes, with the first commit selected
    /// (`VcsLogDirectoryHistoryProvider.showFileHistoryUi`).
    pub(crate) fn begin_as_history(&mut self, cx: &mut Context<Self>) {
        self.set_only_affected(true, cx);
        self.awaits_first = true;
        if self.filtering.is_none() && !self.is_behind {
            self.settle_first(cx);
        }
    }

    /// `VcsLogFilterUiEx.clearFilters`, the empty table's Reset Filters: no filter, the text
    /// filter's field emptied (`addSetFilterListener`).
    pub(crate) fn clear_filters(&mut self, cx: &mut Context<Self>) {
        self.text_filter.update(cx, |field, cx| field.set_text("", cx));
        self.applied_filter.clear();
        self.filter.set = Default::default();
        self.apply_filters(cx);
    }

    /// The log's tab name (`VcsLogTabsUtil.generateDisplayName`): VcsLogBundle `vcs.log.tab.name`,
    /// then the graph options' and the filters' presentation after a colon (`ContentUtilEx.getFullName`), shortened to 150
    /// characters. The text filter shows quoted (`VcsLogTextFilter.getDisplayText`); when its text
    /// is hashes, the hash filter's short hashes show instead (`getPresentation`).
    pub(crate) fn display_name(&self) -> String {
        const TAB_NAME: &str = "Log";
        let name = self.name_of_filters();
        if name.is_empty() { TAB_NAME.to_owned() } else { format!("{TAB_NAME}: {name}") }
    }

    /// What follows the colon, nothing without filters and options.
    pub(crate) fn name_of_filters(&self) -> String {
        let text = &self.applied_filter;
        let has_text = !text.trim().is_empty();
        let options = self.options.text_in_tab();
        if !has_text && self.filter.set.is_empty() && options.is_empty() {
            return String::new();
        }
        let filters = match jolt_vcs_log::text_filter::hashes(text).filter(|_| has_text) {
            // `VcsLogHashFilterImpl.getDisplayText`: `VcsLogUtil.getShortHash` of each.
            Some(hashes) => hashes.iter().map(|hash| crate::change_diff::short_hash(hash)).collect::<Vec<_>>().join(", "),
            None => log_filters::presentation(&self.filter.set, has_text.then(|| format!("'{text}'")), !options.is_empty()),
        };
        let presentation = [options, filters.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
        // `StringUtil.shortenTextWithEllipsis(presentation, 150, 20)`: three dots.
        jolt_ui::strings::shorten_text_with_symbol(&presentation, 150, 20, "...")
    }

    /// `TextFilterField.applyFilter`: the field's text becomes the filter's, unless it's the same
    /// (`isSameFilterAs`, blank texts alike).
    fn apply_text_filter(&mut self, cx: &mut Context<Self>) {
        let text = self.text_filter.read(cx).text().to_owned();
        let same = if text.trim().is_empty() { self.applied_filter.trim().is_empty() } else { text == self.applied_filter };
        if !same {
            self.applied_filter = text;
            self.apply_filters(cx);
        }
    }

    /// Selects a commit and centers it (`VcsLogUiEx.jumpTo`), once it is read, and one of its files (`selectFilePath`).
    pub(crate) fn show_commit(&mut self, target: CommitTarget, cx: &mut Context<Self>) {
        self.finding = None;
        let Some(view) = self.table.read(cx).rows().view() else { return self.await_commit(target, false, cx) };
        let request = FindGitLogCommit { view, hash: target.hash.clone(), is_start: target.is_text, or_before: false };
        let place = workers::ask(&self.project_root, |_| request, cx);
        let task = workers::then(place, self, cx, move |this, place, cx| {
            this.finding = None;
            this.commit_found(target, view, place.flatten(), cx);
        });
        if task.is_some() {
            self.finding = task;
        }
    }

    /// Goes on to a commit, whose place in a `view` is known now.
    fn commit_found(&mut self, target: CommitTarget, view: u64, place: Option<CommitPlace>, cx: &mut Context<Self>) {
        if self.table.read(cx).rows().view() != Some(view) {
            return self.show_commit(target, cx);
        }
        match place {
            Some(CommitPlace::Row(row)) => {
                let takes_focus = target.path.is_none();
                self.path_to_select = target.path;
                self.table.update(cx, |table, cx| {
                    if takes_focus {
                        table.take_focus(cx);
                    }
                    table.jump_to_row(row, cx);
                });
                self.settle_go_to_ref(cx);
            }
            Some(CommitPlace::Collapsed(_)) => {
                self.target = Some(target);
                self.change_view(GitLogViewChange::CollapseAll(false), cx);
            }
            Some(CommitPlace::FilteredOut(_)) => self.await_commit(target, true, cx),
            Some(CommitPlace::Unknown) => self.await_commit(target, false, cx),
            // The worker doesn't have the view any more.
            None => {
                self.target = Some(target);
                self.refilter(false, cx);
            }
        }
    }

    /// The commit doesn't show, but may come yet (`tryJumpTo`).
    fn await_commit(&mut self, target: CommitTarget, filtered_out: bool, cx: &mut Context<Self>) {
        self.target = Some(target);
        if self.data.read(cx).loading() || self.request_more(cx) {
            return;
        }
        if let Some(target) = self.target.take() {
            cx.emit(LogRequest::CommitNotShown { target, filtered_out });
        }
        self.settle_go_to_ref(cx);
    }

    /// Selects the file asked for once the commit's changes show (`MainFrame.myPathToSelect`).
    fn select_awaited_path(&mut self, cx: &mut Context<Self>) {
        if self.read_changes.is_some()
            && let Some(path) = self.path_to_select.take()
        {
            self.changes_tree.update(cx, |tree, cx| tree.select_shown(|file| file.path == path, cx));
        }
    }

    /// Goes to a commit with the filters gone (`vcs.log.commit.does.not.match.view.and.reset.link`).
    pub(crate) fn show_commit_without_filters(&mut self, target: CommitTarget, cx: &mut Context<Self>) {
        self.clear_filters(cx);
        self.show_commit(target, cx);
    }

    /// The panels for the selected commits (`CommitDetailsLoader`, for the details and for the
    /// changes): a selection of the same commits changes nothing, as the listeners load nothing
    /// new for it. Commits loaded before show at once (`CommitDetailsGetter`'s cache, which
    /// answers within the same event); otherwise the panels empty (`setEmptySelection`) until
    /// all of them load.
    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        self.reading_selection = None;
        let hashes = self.table.update(cx, |table, cx| table.selected_hashes(cx));
        self.reading_selection = workers::then(hashes, self, cx, |this, hashes, cx| {
            if let Some(hashes) = hashes {
                this.commits_selected(hashes, cx);
            }
        });
    }

    fn commits_selected(&mut self, hashes: Vec<CommitHash>, cx: &mut Context<Self>) {
        /// How many commits the worker is asked for at a time, so that others don't wait long once these aren't wanted any more.
        const AT_ONCE: usize = 50;
        if hashes == self.shown && !hashes.is_empty() {
            self.select_awaited_path(cx);
            return;
        }
        self.reading_changes.cancel();
        let repository = self.repository(cx).cloned();
        if let Some(repository) = &repository {
            let first = hashes.iter().copied().take(MAX_COMMITS_TO_LOAD).collect();
            self.details.update(cx, |details, cx| details.show(first, hashes.len(), &self.refs, repository, &self.project_root, cx));
        }
        if hashes.is_empty() {
            self.shown.clear();
            self.show_changes(None, cx);
            self.changes_tree.update(cx, |tree, cx| tree.set_empty_text(Some("Select commit to view changes".into()), cx));
            return;
        }
        self.shown = hashes.clone();
        self.shows_too_many = false;
        cx.notify();
        let Some(repository) = repository else { return };
        let missing: Vec<CommitHash> = hashes.iter().copied().filter(|hash| !self.changes_cache.contains_key(hash)).collect();
        if missing.is_empty() {
            return self.show_selected_changes(&HashMap::new(), cx);
        }
        self.show_changes(None, cx);
        let (worker, progress) = (workers::of_project(&self.project_root, cx), Progress::default());
        self.reading_changes = progress.clone();
        cx.spawn(async move |this, cx| {
            let mut loaded = HashMap::new();
            for missing in missing.chunks(AT_ONCE) {
                if progress.is_cancelled() {
                    break;
                }
                // Their parents, which the changes are to.
                let commits = worker.ask(ReadGitCommits { folder: worker.folder(), hashes: missing.to_vec() }).await.unwrap_or_default();
                let (repository, progress) = (repository.clone(), progress.clone());
                let read = cx.background_spawn(async move {
                    let mut read = Vec::new();
                    for commit in commits.iter().take_while(|_| !progress.is_cancelled()) {
                        let changes = CommitChanges::read(&repository, &commit.hash, &commit.parents).await.unwrap_or_default();
                        read.extend(CommitHash::parse(&commit.hash).map(|hash| (hash, changes)));
                    }
                    read
                });
                loaded.extend(read.await.into_iter().map(|(hash, changes)| (hash, Rc::new(changes))));
            }
            this.update(cx, |this, cx| {
                for (hash, changes) in &loaded {
                    this.cache_changes(*hash, changes.clone());
                }
                if this.shown == hashes {
                    this.show_selected_changes(&loaded, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The changes browser for the shown commits, from `loaded` or the cache: one commit's own,
    /// several commits' merged (`VcsLogAsyncChangesTreeModel.createChangesState`).
    fn show_selected_changes(&mut self, loaded: &HashMap<CommitHash, Rc<CommitChanges>>, cx: &mut Context<Self>) {
        let of_commit = |hash: &CommitHash| loaded.get(hash).or_else(|| self.changes_cache.get(hash)).cloned();
        let commits: Vec<Rc<CommitChanges>> = self.shown.iter().filter_map(of_commit).collect();
        let most = commits.iter().map(|changes| changes.size()).max().unwrap_or(0);
        if most > SHOWN_CHANGES_LIMIT && !self.shows_too_many {
            self.show_changes(None, cx);
            return self.offer_too_many_changes(commits.len(), most, cx);
        }
        let changes = match &commits[..] {
            [commit] => commit.clone(),
            commits => {
                let own: Vec<_> = commits.iter().map(|changes| changes.own.clone()).collect();
                Rc::new(CommitChanges { own: log_changes::collect_changes(&own), to_parents: Vec::new() })
            }
        };
        self.show_changes(Some(changes), cx);
    }

    /// The changes browser for the selected commits' changes, or empty while they load
    /// (`VcsLogAsyncChangesTreeModel.setEmptySelection`).
    fn show_changes(&mut self, changes: Option<Rc<CommitChanges>>, cx: &mut Context<Self>) {
        self.read_changes = changes;
        self.rebuild_changes(cx);
        if self.read_changes.is_some() {
            self.select_awaited_path(cx);
        }
        self.update_preview(cx);
    }

    /// The tree for what is read and the options (`VcsLogAsyncChangesTreeModel.buildTreeModelSync`).
    fn rebuild_changes(&mut self, cx: &mut Context<Self>) {
        let mut shown = self.read_changes.clone().unwrap_or_default();
        self.affected_paths = self.filter.set.paths.clone().filter(|_| self.only_affected);
        if let Some(paths) = &self.affected_paths {
            shown = Rc::new(CommitChanges::clone(&shown).affecting(paths));
        }
        let is_merge = !shown.to_parents.is_empty();
        if is_merge && !LogOption::ChangesToParents.is_on(cx) {
            shown = Rc::new(CommitChanges { own: shown.own.clone(), to_parents: Vec::new() });
        }
        self.shown_changes = shown.clone();
        let place = Place::new(&self.repository_root(cx), &self.project_root);
        let build = move |place: &Place, grouping| {
            if shown.to_parents.is_empty() {
                let own: Vec<_> = shown.own.iter().map(LogChange::as_change).collect();
                return stage_tree::commit_changes(&own, place, grouping);
            }
            stage_tree::merge_changes(&shown, place, grouping)
        };
        // `VcsLogChangesTreeComponents.updateStatusText`.
        let empty = match (is_merge, &self.affected_paths) {
            _ if self.read_changes.is_none() => None,
            (true, _) => Some(("vcs.log.changes.no.merge.conflicts.status", "vcs.log.changes.show.changes.to.parents.status.action")),
            (_, Some(_)) => {
                Some(("vcs.log.changes.no.changes.that.affect.selected.paths.status", "vcs.log.changes.show.all.paths.status.action"))
            }
            _ => None,
        };
        let view = cx.weak_entity();
        self.changes_tree.update(cx, |tree, cx| {
            tree.set_nodes(place, build, cx);
            tree.reset_state(cx);
            let Some((text, action)) = empty else { return tree.set_empty_text(None, cx) };
            let lines = move |cx: &App| {
                let view = view.clone();
                let act = move |_: &mut Window, cx: &mut App| {
                    if is_merge {
                        LogOption::ChangesToParents.set(true, cx);
                    } else {
                        view.update(cx, |this, cx| this.set_only_affected(false, cx)).ok();
                    }
                };
                vec![StatusLine::text(log_message(text, &[], cx), cx), StatusLine::link(log_message(action, &[], cx), act, cx)]
            };
            tree.set_empty_lines(lines, cx);
        });
        cx.notify();
    }

    /// `ChangesState.ManyChanges`: asks whether to show the changes of commits that have as many as `most`.
    fn offer_too_many_changes(&mut self, commits: usize, most: usize, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let lines = move |cx: &App| {
            let view = view.clone();
            let act = move |_: &mut Window, cx: &mut App| {
                let show = |this: &mut Self, cx: &mut Context<Self>| {
                    this.shows_too_many = true;
                    this.show_selected_changes(&HashMap::new(), cx);
                };
                view.update(cx, show).ok();
            };
            let (commits, most) = (commits.to_string(), jolt_ui::strings::format_int(most));
            vec![
                StatusLine::text(log_message("vcs.log.changes.too.many.status", &[&commits, &most], cx), cx),
                StatusLine::link(log_message("vcs.log.changes.too.many.show.anyway.status.action", &[], cx), act, cx),
            ]
        };
        self.changes_tree.update(cx, |tree, cx| tree.set_empty_lines(lines, cx));
    }

    /// `ShowOnlyAffectedChangesAction`.
    fn set_only_affected(&mut self, on: bool, cx: &mut Context<Self>) {
        self.only_affected = on;
        self.properties.turn(SHOW_ONLY_AFFECTED, on);
        self.rebuild_changes(cx);
        self.update_preview(cx);
    }

    fn repository_root(&self, cx: &App) -> MachinePathBuf {
        self.repository(cx).map(|repository| repository.root().to_path_buf()).unwrap_or_default()
    }

    /// The changes browser's presentation settings (`Vcs.Log.ChangesBrowser.PresentationSettings`), or those of its group of the
    /// comparison's places.
    fn changes_option_entries(&self, group: Option<&str>, cx: &App) -> Vec<jolt_ui::list_popup::ListEntry> {
        if group.is_some() {
            return table_properties::location_entries(LogOption::PreviewAtTheBottom.is_on(cx), cx);
        }
        let mut entries = self.changes_tree.read(cx).option_entries(cx);
        entries.extend(table_properties::layout_entries(self.show_details, LogOption::DiffPreview.is_on(cx), cx));
        entries
    }

    fn choose_changes_option(&mut self, id: &str, cx: &mut Context<Self>) {
        if id == table_properties::SHOW_DETAILS {
            self.show_details = !self.show_details;
            self.properties.turn(SHOW_DETAILS, self.show_details);
            cx.notify();
        } else if !LogOption::perform(id, cx) {
            self.changes_tree.update(cx, |tree, cx| tree.toggle_option(id, cx));
        }
    }

    /// Keeps a commit's loaded changes, up to `CHANGES_CACHE_SIZE` commits.
    fn cache_changes(&mut self, hash: CommitHash, changes: Rc<CommitChanges>) {
        if self.changes_cache.len() >= CHANGES_CACHE_SIZE {
            self.changes_cache.clear();
        }
        self.changes_cache.insert(hash, changes);
    }

    /// The branches tree's selection (`BranchesTreeSelection`): the refs selected, and whether HEAD
    /// is.
    fn branch_selection(&self, cx: &App) -> (Vec<(RefKind, String)>, bool) {
        let mut refs = Vec::new();
        let mut head = false;
        for id in self.branches_tree.read(cx).selection() {
            if id == "HEAD" {
                head = true;
                continue;
            }
            let Some((group, name)) = id.split_once('/') else { continue };
            let kind = match group {
                "Local" => RefKind::LocalBranch,
                "Remote" => RefKind::RemoteBranch,
                "Tags" => RefKind::Tag,
                _ => continue,
            };
            // A folder's node isn't a ref.
            if self.refs.refs.iter().any(|r| r.kind == kind && r.name == name) {
                refs.push((kind, name.to_owned()));
            }
        }
        (refs, head)
    }

    /// `NavigateLogToSelectedBranchAction` (`BranchesDashboardController.navigateLogToRef`): the
    /// selected ref's commit, or HEAD's, selected and centered in the log.
    fn navigate_log_to_selected_branch(&mut self, cx: &mut Context<Self>) {
        let (refs, head) = self.branch_selection(cx);
        let target = match refs.as_slice() {
            [(kind, name)] => self.refs.refs.iter().find(|r| r.kind == *kind && r.name == *name).map(|r| r.target.clone()),
            [] if head => self.refs.head.clone(),
            _ => None,
        };
        let Some((hash, view)) = target.zip(self.table.read(cx).rows().view()) else { return };
        let request = FindGitLogCommit { view, hash, is_start: false, or_before: false };
        let place = workers::ask(&self.project_root, |_| request, cx);
        let task = workers::then(place, self, cx, move |this, place, cx| {
            this.table.update(cx, |table, cx| {
                if let Some(Some(CommitPlace::Row(row))) = place.filter(|_| table.rows().view() == Some(view)) {
                    table.jump_to_row(row, cx);
                }
            });
        });
        task.into_iter().for_each(gpui::Task::detach);
    }

    /// Whether the branches show beside the log (`SHOW_GIT_BRANCHES_LOG_PROPERTY`).
    fn shows_branches(&self) -> bool {
        self.branches_property.is_some_and(|property| self.properties.is_on(property))
    }

    /// `HideBranchesAction`, and the button that brings them back. The focus goes on to what can have it.
    fn show_branches(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(property) = self.branches_property else { return };
        self.properties.turn(property, shown);
        if shown {
            window.focus(&self.branches_tree.focus_handle(cx), cx);
        } else if self.branches_tree.focus_handle(cx).contains_focused(window, cx) {
            window.focus(&self.table.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// The branches panel's toolbar (`BranchesInGitLogUiFactoryProvider`: Hide Branches, then
    /// `BranchesDashboardTreeComponent.createActionGroup`), a vertical toolbar whose overflow hides
    /// behind the expand icon at its bottom. The branch actions wait for a selected branch; Update
    /// Selected shows only with remotes, and Fetch waits for one. While the branches are hidden, the button that shows them.
    fn render_strip(&self, cx: &mut Context<Self>) -> AnyElement {
        // The actions' states for the tree's selection (`BranchesActionBase` and `RefActionBase`:
        // something selected; New Branch for HEAD or one branch, Delete for refs none of which
        // is current, Compare with Current for a branch that isn't, Navigate for one ref or HEAD).
        let (refs, head) = self.branch_selection(cx);
        let current =
            |(kind, name): &(RefKind, String)| *kind == RefKind::LocalBranch && self.refs.current_branch.as_deref() == Some(name.as_str());
        let branches: Vec<&(RefKind, String)> = refs.iter().filter(|(kind, _)| *kind != RefKind::Tag).collect();
        let new_branch = head && refs.is_empty() || (!head && branches.len() == 1 && refs.len() == 1);
        let delete = !refs.is_empty() && !refs.iter().any(current);
        let compare = branches.iter().any(|r| !current(r));
        let favorite = !refs.is_empty();
        let navigate = refs.len() == 1 && !head || refs.is_empty() && head;
        let has_rows = !self.branches_tree.read(cx).rows().is_empty();
        let emit = |action: &'static str| {
            let (refs, head) = (refs.clone(), head);
            cx.listener(move |_: &mut Self, _: &gpui::ClickEvent, _, cx: &mut Context<Self>| {
                cx.emit(LogRequest::BranchToolbar { action, refs: refs.clone(), head });
            })
        };
        let show = |shown| cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, window, cx| this.show_branches(shown, window, cx));
        if !self.shows_branches() {
            let (text, width) = (git_message("action.Git.Log.Show.Branches.text", cx), action_toolbar::vertical_width(cx.theme()));
            let button = ExpandStripeButton::new("log-show-branches", "expui/general/chevronRight.svg", text, width);
            return button.on_click(show(true)).into_any_element();
        }
        let toolbar = ActionToolbar::new("log-branches-toolbar")
            .vertical()
            .button(
                ActionButton::new("Git.Log.Hide.Branches", "expui/general/chevronLeft.svg")
                    .action("Git.Log.Hide.Branches", None)
                    .on_click(show(false)),
            )
            .separator()
            .button(
                ActionButton::new("Git.New.Branch.In.Log", general::ADD)
                    .help(branch_action_tooltip("DvcsBundle", "new.branch.action.text", Some("Git.New.Branch.In.Log"), cx))
                    .performs("Git.New.Branch.In.Log")
                    .disabled(!new_branch)
                    .on_click(emit("Git.New.Branch.In.Log")),
            )
            .when(!self.refs.remotes.is_empty(), |toolbar| {
                // `UpdateSelectedBranchAction` (`AllIcons.Actions.CheckOut`).
                toolbar.button(
                    ActionButton::new("Git.Update.Selected", "expui/vcs/update.svg")
                        .help(branch_action_tooltip("GitBundle", "action.Git.Update.Selected.text", Some("Git.Update.Selected"), cx))
                        .disabled(true)
                        .unported(),
                )
            })
            .button(
                ActionButton::new("Git.Delete.Branch", "expui/general/delete.svg")
                    .help(branch_action_tooltip("GitBundle", "action.Git.Delete.Branch.title", Some("SafeDelete"), cx))
                    .disabled(!delete)
                    .on_click(emit("Git.Delete.Branch")),
            )
            // `ShowBranchDiffAction` opens the branch comparison, which isn't ported.
            .button(
                ActionButton::new("Git.Compare.With.Current", "expui/vcs/diff.svg")
                    .help(branch_action_tooltip("GitBundle", "action.Git.Compare.With.Current.title", Some("Diff.ShowDiff"), cx))
                    .disabled(!compare)
                    .unported(),
            )
            .button(
                ActionButton::new("Git.Show.My.Branches", "expui/general/search.svg")
                    .help(branch_action_tooltip("GitBundle", "action.Git.Show.My.Branches.title", None, cx))
                    .unported(),
            )
            .button(
                ActionButton::new("Git.Fetch", "expui/vcs/fetch.svg")
                    .action("Git.Fetch", None)
                    .disabled(self.refs.remotes.is_empty() || self.fetching)
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(jolt_ui::PerformAction { id: "Git.Fetch".into() }), cx)),
            )
            .button(
                ActionButton::new("Git.Toggle.Favorite", "expui/nodes/star.svg")
                    .help(branch_action_tooltip("GitBundle", "action.Git.Toggle.Favorite.title", None, cx))
                    .disabled(!favorite)
                    .on_click(emit("Git.Toggle.Favorite")),
            )
            .button(
                ActionButton::new("Git.Log.Branches.Navigate.Log.To.Selected.Branch", general::LOCATE)
                    .action("Git.Log.Branches.Navigate.Log.To.Selected.Branch", None)
                    .disabled(!navigate)
                    .on_click(cx.listener(|this, _, _, cx| this.navigate_log_to_selected_branch(cx))),
            )
            .separator()
            .button(
                ActionButton::new("Git.Log.Branches.Settings", "expui/general/settings.svg")
                    .action("Git.Log.Branches.Settings", None)
                    .dropdown(true)
                    .unported(),
            )
            // The tree's expander (`DefaultTreeExpander`): with rows.
            .button(ActionButton::new("ExpandAll", "expui/general/expandAll.svg").action("ExpandAll", None).disabled(!has_rows).on_click(
                cx.listener(|this, _, _, cx| {
                    this.branches_tree.update(cx, |tree, cx| tree.expand_all(cx));
                    this.branches_used(cx);
                }),
            ))
            .button(
                ActionButton::new("CollapseAll", "expui/general/collapseAll.svg").action("CollapseAll", None).disabled(!has_rows).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.branches_tree.update(cx, |tree, cx| tree.collapse_all(cx));
                        this.branches_used(cx);
                    }),
                ),
            );
        div()
            .flex_none()
            .w(px(jolt_ui::action_toolbar::vertical_width(cx.theme())))
            .h_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .into_any_element()
    }

    /// The branches tree's structure (`BranchesTreeModel`): the current branch's node, then the
    /// local branches, the remote ones and the tags, branch names split into folders at `/`. The
    /// tree starts expanded.
    /// Builds the branches tree, filtered by the search field; returns the filter's best match.
    fn rebuild_branches(&mut self, cx: &mut Context<Self>) -> Option<(i32, String)> {
        let current = self.refs.current_branch.iter().map(|name| (RefKind::LocalBranch, name.clone()));
        let favorites: HashSet<(RefKind, String)> = self
            .refs
            .refs
            .iter()
            .map(|r| (r.kind, r.name.clone()))
            .chain(current)
            .filter(|(kind, name)| crate::branches_popup::is_favorite(*kind, name, cx))
            .collect();
        let mut cells: HashMap<String, (Option<&'static str>, String)> = HashMap::new();
        let mut roots = Vec::new();
        cells.insert("HEAD".into(), (None, "HEAD (Current Branch)".into()));
        roots.push(TreeNode::leaf("HEAD".to_string()));
        // `FilteringTree.computeAcceptCache` with `BranchesFilteringSpeedSearch`: a ref shows when its
        // name matches the filter; a folder (`Group`) when one of its refs does; a remote's folder
        // (`RemoteGroup`) also when the remote's name does; HEAD and the top-level groups always.
        let matcher = self.branch_matcher();
        let accepted = |name: &str| matcher.as_ref().is_none_or(|matcher| matcher.match_ranges(name).is_some());
        let mut best: Option<(i32, String)> = None;
        let groups = [("Local", RefKind::LocalBranch), ("Remote", RefKind::RemoteBranch), ("Tags", RefKind::Tag)];
        for (title, kind) in groups {
            let mut all: Vec<&str> = self.refs.refs.iter().filter(|r| r.kind == kind).map(|r| r.name.as_str()).collect();
            // `BranchesDashboardUtil.getLocalBranches`: the current branch too, even before its
            // first commit makes it a ref.
            if kind == RefKind::LocalBranch
                && let Some(current) = self.refs.current_branch.as_deref()
                && !all.contains(&current)
            {
                all.push(current);
            }
            if all.is_empty() {
                continue;
            }
            // `onMatchingChecked`: the best single-fragment match, by its degree.
            if let Some(matcher) = &matcher {
                for name in &all {
                    if let Some(degree) = matcher.single_match_degree(name)
                        && best.as_ref().is_none_or(|(best, _)| degree > *best)
                    {
                        best = Some((degree, format!("{title}/{name}")));
                    }
                }
            }
            let names: Vec<&str> = all
                .iter()
                .copied()
                .filter(|name| {
                    accepted(name) || (kind == RefKind::RemoteBranch && name.split_once('/').is_some_and(|(remote, _)| accepted(remote)))
                })
                .collect();
            // Folders before branches, each sorted (`BranchTreeNodeComparator`).
            let mut folders: BTreeMap<String, Vec<String>> = BTreeMap::new();
            let mut leaves: Vec<&str> = Vec::new();
            for name in names {
                match name.split_once('/') {
                    Some((folder, rest)) if kind != RefKind::Tag => folders.entry(folder.to_owned()).or_default().push(rest.to_owned()),
                    _ => leaves.push(name),
                }
            }
            // `GitBranchesTreeIconProvider.forRef`: the current branch (a favorite, as `main` and
            // `master` are by default), favorites, tags, then other branches. Favorites are the
            // branches popup's (`GitBranchManager`: the default names, master and main and
            // origin's, and those marked).
            let favorite = |name: &str| favorites.contains(&(kind, name.to_owned()));
            let leaf_icon = |name: &str| {
                let current = kind == RefKind::LocalBranch && self.refs.current_branch.as_deref() == Some(name);
                match kind {
                    _ if current && favorite(name) => "new/currentBranchFavoriteLabel.svg",
                    _ if current => "new/currentBranchLabel.svg",
                    _ if favorite(name) => "expui/nodes/star.svg",
                    RefKind::Tag => "new/branchLabel.svg",
                    _ => "expui/general/vcs.svg",
                }
            };
            let leaf = |name: &str, text: String, cells: &mut HashMap<String, (Option<&'static str>, String)>| {
                let id = format!("{title}/{name}");
                cells.insert(id.clone(), (Some(leaf_icon(name)), text));
                TreeNode::leaf(id)
            };
            // Favorites first (`BranchTreeNodeComparator`), then folders, then the other names.
            leaves.sort();
            // `BranchTreeNodeComparator`: the current branch, favorites, folders holding
            // favorites, other folders, then the other refs, each by name.
            let is_current = |name: &str| kind == RefKind::LocalBranch && self.refs.current_branch.as_deref() == Some(name);
            let (mut favorites, others): (Vec<&str>, Vec<&str>) = leaves.into_iter().partition(|name| favorite(name) || is_current(name));
            favorites.sort_by_key(|name| !is_current(name));
            let mut children: Vec<TreeNode<String>> = favorites.iter().map(|name| leaf(name, (*name).to_owned(), &mut cells)).collect();
            let mut folders: Vec<_> = folders.into_iter().collect();
            folders.sort_by_key(|(folder, names)| !names.iter().any(|child| favorite(&format!("{folder}/{child}"))));
            for (folder, names) in folders {
                let id = format!("{title}/{folder}");
                cells.insert(id.clone(), (Some(nodes::FOLDER), folder.clone()));
                let mut names = names;
                names.sort_by_key(|child| {
                    let name = format!("{folder}/{child}");
                    (!is_current(&name), !favorite(&name))
                });
                let kids = names.into_iter().map(|child| leaf(&format!("{folder}/{child}"), child, &mut cells)).collect();
                children.push(TreeNode::branch(id, kids));
            }
            children.extend(others.iter().map(|name| leaf(name, (*name).to_owned(), &mut cells)));
            cells.insert(title.into(), (None, title.into()));
            // A group the filter emptied is a leaf.
            roots.push(if children.is_empty() { TreeNode::leaf(title.to_string()) } else { TreeNode::branch(title.to_string(), children) });
        }
        self.branch_cells = cells;
        // `updateSpeedSearchBackground`: no ref left (`isEmptyModel`).
        self.branch_no_hits = matcher.is_some() && roots.iter().all(|root| root.children.is_empty());
        let filtering = matcher.is_some();
        self.branches_tree.update(cx, |tree, cx| {
            tree.set_roots(roots, cx);
            // `expandTreeOnSearchUpdateComplete`: every node while filtering.
            if filtering {
                tree.expand_all(cx);
            }
        });
        if !filtering {
            self.restore_branches(cx);
        }
        best
    }

    /// The branches tree's filter (`BranchesTreeMatcher`), while its search field has a pattern.
    fn branch_matcher(&self) -> Option<BranchesTreeMatcher> {
        (!self.branch_pattern.trim().is_empty()).then(|| BranchesTreeMatcher::new(&self.branch_pattern))
    }

    /// `BranchesFilteringSpeedSearch.refilter`: the tree filtered with the search field's pattern,
    /// then `updateSelection`: the best match selected when the pattern changed, unless the
    /// selection matches as well.
    fn filter_branches(&mut self, pattern: String, cx: &mut Context<Self>) {
        let changed = pattern != self.branch_pattern;
        self.branch_pattern = pattern;
        let best = self.rebuild_branches(cx);
        if let (true, Some(matcher), Some((degree, id))) = (changed, self.branch_matcher(), best) {
            // `tree.getText(selection)`: a ref's name; other nodes have none.
            let selected = self.branches_tree.read(cx).selected().cloned();
            let selection_degree = selected
                .as_deref()
                .and_then(|id| id.split_once('/'))
                .filter(|(_, name)| self.refs.refs.iter().any(|r| r.name == *name))
                .and_then(|(_, name)| matcher.degree(name))
                .unwrap_or(i32::MIN);
            if selection_degree < degree {
                self.branches_tree.update(cx, |tree, cx| tree.select(Some(id), cx));
            }
        }
        cx.notify();
    }

    /// `BranchesTreeSearchField.preprocessEventForTextField`: Up and Down go to the tree, as does
    /// Escape in an empty field.
    fn branch_search_key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let empty = self.branch_search.read(cx).text().is_empty();
        if !(matches!(key, "up" | "down") || (key == "escape" && empty)) {
            return;
        }
        cx.stop_propagation();
        window.focus(&gpui::Focusable::focus_handle(&self.branches_tree, cx), cx);
        if key != "escape" {
            self.branches_tree.update(cx, |tree, cx| tree.move_selection(key == "down", cx));
        }
    }

    /// `createFocusFilterFieldAction`: from the tree to its field, and from there back to the tree.
    fn toggle_branch_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tree = self.branches_tree.focus_handle(cx);
        let next = if tree.contains_focused(window, cx) { self.branch_search.focus_handle(cx) } else { tree };
        window.focus(&next, cx);
    }

    fn render_branches(&self, cx: &mut Context<Self>) -> AnyElement {
        // `FilteringSpeedSearch.noHits`: `LightColors.RED`, the theme's `SearchField.errorBackground`.
        let theme = cx.theme();
        let no_hits = theme.color_or("SearchField.errorBackground", if theme.is_dark() { 0x743A3A } else { 0xFFCCCC });
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context(BRANCHES_KEY_CONTEXT)
            .on_action(cx.listener(|this, action: &jolt_ui::PerformAction, window, cx| {
                if action.id == FIND {
                    this.toggle_branch_search(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            // The search field (`BranchesTreeSearchField`, a `SearchTextField` without history).
            .child(
                div()
                    .relative()
                    .flex_none()
                    .h(px(search_field::height(cx)))
                    .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| this.branch_search_key(event, window, cx)))
                    .child(
                        SearchFieldWithExtension::new("Branch or tag")
                            .editor(self.branch_search.clone())
                            .when_some(self.field_background(cx), |field, color| field.background(color))
                            .when(self.branch_no_hits, |field| field.background(no_hits)),
                    ),
            )
            .child(self.under_toolbar(self.branches_tree.clone(), self.branches_tree.read(cx).is_scrolled(), cx))
            .into_any_element()
    }

    /// The search fields' background in the editor: the one they are made with (`DarculaSearchFieldWithExtensionUI.installUI`), as only
    /// a tool window sets the backgrounds in it again, which gives them the text fields' (`SearchFieldWithExtension.setBackground`).
    fn field_background(&self, cx: &App) -> Option<gpui::Hsla> {
        self.in_editor.then(|| cx.theme().color_chain(&["SearchFieldWithExtension.background", "*.background"], 0x191A1C))
    }

    /// A tree under its toolbar. `EditorCompositePanel.setComponent` takes away the borders of all scroll panes in an editor.
    fn under_toolbar(&self, tree: impl IntoElement, is_scrolled: bool, cx: &App) -> gpui::Div {
        match self.in_editor {
            true => div().flex_1().min_h_0().child(tree),
            false => under_toolbar(tree, is_scrolled, cx.theme()),
        }
    }

    /// The log's toolbar (`VcsLogComponents.createActionsToolbar`), a `MigLayout` row of three:
    /// the text filter with its options, the filters and the log toolbar group (`AutoLayoutStrategy`,
    /// what does not fit behind the expand icon), and the right corner group at its own width. The
    /// first two give up equal amounts when the row is narrower than they want. With the least width of the row.
    fn render_filters(&self, window: &mut Window, cx: &mut Context<Self>) -> (AnyElement, f32) {
        // `onFocusLost`: leaving the field applies its text.
        let focused = self.text_filter.read(cx).is_focused(window);
        if self.filter_focused.replace(focused) && !focused {
            cx.defer_in(window, |this, _, cx| this.apply_text_filter(cx));
        }

        // `SearchFieldWithExtension`: the search field (shrinking first) and the text filter's
        // options at its right end.
        let options = TEXT_FILTER_OPTIONS.len() as f32 * jolt_ui::action_toolbar::BUTTON_WIDTH;
        let text_filter_width = search_field::preferred_width(options, window, cx);
        // The text field's (`TextFilterField.getMinimumSize`, at least 150) and the options toolbar's
        // (`AutoLayoutStrategy.calcMinimumSize`, the expand icon).
        let least_text_filter = search_field::least_width(Some(TEXT_FILTER_MIN_WIDTH), jolt_ui::action_toolbar::EXPAND_ICON_SIZE, cx);
        let text_filter = div()
            .flex_none()
            .h(px(search_field::height(cx)))
            // `textEditor.addActionListener`: Enter applies the text.
            .on_action(cx.listener(|this, action: &jolt_ui::PerformAction, window, cx| {
                if action.id.as_ref() == "EditorEnter" && this.text_filter.read(cx).is_focused(window) {
                    this.apply_text_filter(cx);
                    this.text_history.update(cx, |history, cx| history.remember(cx));
                } else {
                    cx.propagate();
                }
            }))
            .child(
                SearchFieldWithExtension::new("Text or hash")
                    .editor(self.text_filter.clone())
                    .history(&self.text_history)
                    .when_some(self.field_background(cx), |field, color| field.background(color))
                    // `createTooltipText`: VcsLogBundle `vcs.log.filter.text.hash.tooltip` and the
                    // shortcut of `Vcs.Log.FocusTextFilter`.
                    .tooltip(
                        jolt_ui::help_tooltip::HelpTooltip::new("Filter by Commit Message or Hashes")
                            .shortcut(jolt_ui::popup_menu::ActionShortcuts::text("Vcs.Log.FocusTextFilter", cx)),
                    )
                    // `onFieldCleared`: no filter at once.
                    .on_clear({
                        let view = cx.entity().downgrade();
                        move |_, cx| {
                            view.update(cx, |this, cx| {
                                this.applied_filter.clear();
                                this.apply_filters(cx);
                            })
                            .ok();
                        }
                    })
                    .extension(div().flex().children(TEXT_FILTER_OPTIONS.iter().enumerate().map(|(index, (id, icon_path, action))| {
                        let on = if index == 0 { self.regex } else { self.match_case };
                        // The options' selected look, as the find bar's (`SearchOption.selectedBackground`,
                        // and its hovered and pressed backgrounds).
                        let selected_background = cx.theme().color_or("SearchOption.selectedBackground", 0x2E4D89);
                        let selected_hovered = cx.theme().color_or("SearchOption.selectedHoveredBackground", 0x2F5EB9);
                        let selected_pressed = cx.theme().color_or("SearchOption.selectedPressedBackground", 0x2F5EB9);
                        let selected_foreground = cx.theme().color_or("Label.foreground", 0xDFE1E5);
                        div().w(px(jolt_ui::action_toolbar::BUTTON_WIDTH)).flex().justify_center().child(
                            ActionButton::new(*id, *icon_path)
                                .action(*action, None)
                                .selected(on, selected_background, selected_foreground)
                                .selected_states(selected_hovered, selected_pressed)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if index == 0 {
                                        this.regex = !this.regex;
                                    } else {
                                        this.match_case = !this.match_case;
                                    }
                                    this.apply_filters(cx);
                                })),
                        )
                    }))),
            );

        // The filters (`VcsLogPopupComponent`s, `FilterComponent`): their name, their value, 3
        // pixels and the icon, 4 around. The toolbar is as tall as its tallest item, a filter, and
        // its insets.
        let filter_height = jolt_ui::filter_component::FilterComponent::preferred_height(cx);
        let toolbar_insets = jolt_ui::action_toolbar::insets(cx.theme());
        let main_height = filter_height.max(jolt_ui::action_toolbar::BUTTON_HEIGHT) + toolbar_insets.top + toolbar_insets.bottom;
        let mut toolbar = ActionToolbar::new("log-filters").height(main_height);
        for kind in FilterKind::ALL {
            let (width, component) = self.filter_component(kind, window, cx);
            toolbar = toolbar.custom(width, component);
        }
        // `VcsLogClassicFilterUi.createGraphComponent`: the graph options, a popup group
        // (`VcsLogGraphOptionsChooserGroup`, `VcsLogIcons.IntelliSort`), and after a separator the
        // log toolbar group (`Vcs.Log.Toolbar.Internal`), which shows nothing in a tool window.
        let toolbar = toolbar.button(self.graph_options_button(cx));
        let toolbar = if self.in_editor {
            // `OpenAnotherLogTabAction.getText`.
            let text = crate::main_menu::own_text(OPEN_IN_EDITOR, cx).map(|text| text.text).unwrap_or_default();
            let another = ActionButton::new("log-in-editor", "expui/general/openNewTab.svg").action(OPEN_IN_EDITOR, None).tooltip(text);
            toolbar.separator().button(another.on_click(cx.listener(|_, _, _, cx| cx.emit(LogRequest::OpenInEditor))))
        } else {
            toolbar
        };
        let main_width = toolbar.preferred_width(cx.theme());

        // `Vcs.Log.Toolbar.RightCorner` (Resume Indexing shows only while indexing is paused).
        let mut corner = ActionToolbar::new("log-corner");
        for entry in jolt_ui::popup_menu::ActionGroups::entries("Vcs.Log.Toolbar.RightCorner", cx) {
            let jolt_ui::popup_menu::MenuEntry::Item(item) = entry else { continue };
            if item.id == "Vcs.Log.ResumeIndexing" {
                continue;
            }
            let jolt_ui::popup_menu::MenuIcon::Path(path) = item.icon.clone() else { continue };
            let id = item.id.clone();
            let works = matches!(id.as_ref(), "Vcs.Log.Refresh" | "Vcs.CherryPick" | PRESENTATION_SETTINGS | GO_TO_REF);
            let button = ActionButton::new(SharedString::from(format!("log-{}", item.id)), path);
            // `VcsCherryPickAction.update`: Git's cherry-picker's title (`GitCherryPicker.getActionTitle`).
            let button = if item.id == "Vcs.CherryPick" {
                button.help(branch_action_tooltip("DvcsBundle", "cherry.pick.action.text", None, cx)).performs(item.id.clone())
            } else {
                button.action(item.id.clone(), None)
            };
            let button = if works { button } else { button.unported() };
            let button = button
                .dropdown(item.submenu.is_some())
                // `VcsCherryPickAction`: with commits selected.
                .disabled(item.id == "Vcs.CherryPick" && self.table.read(cx).selection().is_empty());
            corner = corner.button(if id == PRESENTATION_SETTINGS {
                let view = cx.weak_entity();
                button.on_click_bounds(move |bounds, window, cx| {
                    view.update(cx, |this, cx| this.show_view_options(bounds, window, cx)).ok();
                })
            } else {
                button.on_click(cx.listener(move |this, _, window, cx| match id.as_ref() {
                    // `RefreshLogAction`.
                    "Vcs.Log.Refresh" => this.refresh(cx),
                    "Vcs.CherryPick" => cx.emit(LogRequest::CherryPick),
                    GO_TO_REF => this.show_go_to_ref(window, cx),
                    _ => {}
                }))
            });
        }

        let least_toolbar = jolt_ui::action_toolbar::EXPAND_ICON_SIZE + toolbar_insets.left + toolbar_insets.right;
        let corner_width = corner.preferred_width(cx.theme());
        let parts = [Part::new(text_filter_width, least_text_filter), Part::new(main_width, least_toolbar), Part::fixed(corner_width)];
        let height = search_field::height(cx);
        // `MigLayout`'s "center": each part centered in the row's height, a half pixel rounded down the row.
        let [main_top, corner_top] = [main_height, jolt_ui::action_toolbar::height(cx.theme())].map(|part| px(mig_center(height, part)));
        let row = div().flex_none().h(px(height)).child(jolt_ui::size_aware::size_aware(move |size, _, _| {
            let widths = jolt_ui::shares::shares(&parts, size.width.into());
            div()
                .size_full()
                .flex()
                .overflow_hidden()
                .child(text_filter.w(px(widths[0])))
                .child(div().flex_none().mt(main_top).w(px(widths[1])).child(toolbar))
                .child(div().flex_1())
                .child(div().flex_none().mt(corner_top).w(px(widths[2])).child(corner))
        }));
        (row.into_any_element(), least_text_filter + least_toolbar + corner_width)
    }

    /// `GraphCommitCellController.performMouseClick`: a click on the graph expands the collapse
    /// there (`LINEAR_EXPAND_CASE`: the commits between its ends shown again) or collapses its
    /// linear fragment (`LINEAR_COLLAPSE_CASE` with `getLongFragment`: the commits inside hidden
    /// behind a dotted edge). The selection stays and the table doesn't scroll
    /// (`handleGraphAnswer`).
    fn graph_clicked(&mut self, element: GraphElement, cx: &mut Context<Self>) {
        self.change_view(GitLogViewChange::Clicked(element), cx);
    }

    /// `VcsLogMainGraphTable.updateEmptyText`: "Loading commits…" while the log loads
    /// (`MyProgressListener`); with no commits and no filters, Commit Local Changes and its
    /// shortcut; with no commit matching the filters, `VcsLogFilterUiEx.setCustomEmptyText`'s text
    /// with Reset Filters below it (`appendResetFiltersActionToEmptyText`).
    fn empty_text(view: &Entity<Self>, cx: &App) -> Vec<StatusLine> {
        let this = view.read(cx);
        if this.data.read(cx).loading() || this.filtering.as_ref().is_some_and(|filtering| !filtering.is_increase) {
            return vec![StatusLine::text("Loading commits\u{2026}", cx)];
        }
        if let Some(error) = &this.viewed.error {
            let error = jolt_ui::text_metrics::shorten_with_ellipsis(&error.replace('\n', " "), 150, 0);
            let weak = view.downgrade();
            let reset = move |_: &mut Window, cx: &mut App| {
                weak.update(cx, |this, cx| this.clear_filters(cx)).ok();
            };
            return vec![StatusLine::text(error, cx), StatusLine::link("Reset filters", reset, cx)];
        }
        if measured_for(&this.viewed.query).is_some() {
            let weak = view.downgrade();
            let reset = move |_: &mut Window, cx: &mut App| {
                weak.update(cx, |this, cx| this.clear_filters(cx)).ok();
            };
            return vec![StatusLine::text("No commits matching filters", cx), StatusLine::link("Reset filters", reset, cx)];
        }
        let mut link = StatusLine::link(
            "Commit local changes",
            |window, cx| window.dispatch_action(Box::new(jolt_ui::PerformAction { id: "CheckinProject".into() }), cx),
            cx,
        );
        if let Some(shortcut) = jolt_ui::popup_menu::ActionShortcuts::text("CheckinProject", cx) {
            link = link.append_text(format!(" ({shortcut})"), cx);
        }
        vec![StatusLine::text("No changes committed.", cx), link]
    }

    /// What the repository's log is read into.
    pub(crate) fn data(&self) -> &Entity<LogData> {
        &self.data
    }

    /// The commits table.
    pub(crate) fn table(&self) -> &Entity<CommitTable> {
        &self.table
    }

    /// `ShowDiffAction` in the commits' changes: the selected changes against their first
    /// parents, or all of them with none selected (`ChangesBrowserBase.canShowDiff`).
    /// `ChangesBrowserBase.showDiff` with `VcsTreeModelData.getListSelectionOrAll`: the changes
    /// under the selected nodes in the tree's order when there are several, else all of them from
    /// the first selected one.
    fn show_diff(&mut self, cx: &mut Context<Self>) {
        if let Some((chain, index)) = self.files(cx).and_then(|files| files.preview_chain(cx)) {
            cx.emit(crate::commit_view::ShowDiff(chain, index));
        }
    }

    /// Focuses the changes tree, as the diff preview gives it the focus back.
    pub(crate) fn focus_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&gpui::Focusable::focus_handle(&self.changes_tree, cx), cx);
    }

    /// Lets the diff preview follow the changes' selection and the shown commits' changes
    /// (`VcsLogEditorDiffPreview`'s tracker), if it is open, and the one beside the changes.
    fn update_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(change) = self.read_changes.as_ref().and_then(|_| self.preview_change(cx)) {
            cx.emit(change);
        }
        self.preview_is_due = true;
        self.preview_update = None;
        cx.notify();
    }

    fn preview_change(&self, cx: &App) -> Option<PreviewChange> {
        let (chain, index) = self.files(cx)?.preview_chain(cx)?;
        let has_one_selected = self.changes_tree.read(cx).selected_files(cx).len() == 1;
        Some(PreviewChange { chain, index, has_one_selected, from_refresh: false })
    }

    /// Has the comparison beside the changes, which shows, follow them soon if it has to.
    fn follow_with_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.preview_is_due) {
            return;
        }
        self.preview_update = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PREVIEW_DELAY).await;
            let follow = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                let change = this.preview_change(cx);
                this.preview.update(cx, |preview, cx| preview.follow(change, window, cx));
            };
            this.update_in(cx, follow).ok();
        }));
    }

    /// The diff preview shows `request` now, which the changes' selection follows (`VcsLogDiffPreviewHandler.selectChange`).
    pub(crate) fn select_shown(&mut self, request: &ChangeRequest, cx: &mut Context<Self>) {
        if let Some((kind, path)) = self.files(cx).and_then(|files| files.shown_by(request)) {
            self.changes_tree.update(cx, |tree, cx| tree.select_shown(|file| file.kind == kind && file.path == path, cx));
        }
    }

    /// The commits' files that show.
    pub(crate) fn files<'a>(&'a self, cx: &'a App) -> Option<CommitFiles<'a>> {
        Some(CommitFiles {
            root: self.repository(cx)?.root(),
            changes: &self.shown_changes,
            tree: self.changes_tree.read(cx),
            commit: self.shown.first().map(CommitHash::to_string),
        })
    }

    /// `VcsLogUtil.getAffectedPaths`: what a comparison of whole commits is limited to.
    pub(crate) fn compared_paths(&self) -> Option<Vec<String>> {
        self.filter.set.paths.clone().filter(|_| self.only_affected)
    }

    pub(crate) fn changes_tree(&self) -> &Entity<ChangesTree> {
        &self.changes_tree
    }

    /// The files for actions from elsewhere while the log has the focus (`VIRTUAL_FILE_ARRAY`).
    pub(crate) fn selected_files(&self, window: &Window, cx: &App) -> Vec<MachinePathBuf> {
        use gpui::Focusable as _;
        if self.changes_tree.focus_handle(cx).contains_focused(window, cx) {
            self.changes_tree.read(cx).files_on_disk(cx)
        } else if self.table.focus_handle(cx).contains_focused(window, cx) {
            self.repository(cx).map(|repository| repository.root().to_owned()).into_iter().collect()
        } else {
            Vec::new()
        }
    }

    /// The menu of the commits' files (`VcsLogChangesBrowser.createPopupMenuActions`).
    pub(crate) fn changes_menu(&self, cx: &App) -> Vec<MenuEntry> {
        let commits = self.table.read(cx).action_commits_count();
        // The commits' roots tell the version control system.
        self.files(cx).map(|files| files.menu(LOG_MENU, commits, commits > 0, cx)).unwrap_or_default()
    }

    /// An action of the changes browser, from its popup menu or the keyboard.
    pub(crate) fn perform_on_changes(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            REWORD | COPY_REVISION => cx.emit(LogRequest::Perform(id.to_owned().into())),
            "Diff.ShowDiff" => self.show_diff(cx),
            id if id == LogOption::ChangesToParents.action() => LogOption::ChangesToParents.toggle(cx),
            _ => {
                if let Some(request) = self.files(cx).and_then(|files| files.request(id, cx)) {
                    cx.emit(LogRequest::Files(request));
                }
            }
        }
    }

    fn render_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let changes = self.changes_tree.clone();
        // The changes browser's toolbars (`TreeActionsToolbarPanel`, 36 pixels tall): diff, revert,
        // the file's history and view options, then expand and collapse at the right.
        // Diff shows the selected changes, or all of them with none selected
        // (`ChangesBrowserBase.canShowDiff`); revert acts on the changes under the selected nodes
        // (`SELECTED_CHANGES`), and the history on exactly one of them
        // (`TabbedShowHistoryForRevisionAction.getFileAndRevision`); expand and collapse need a
        // tree with rows (`DefaultTreeExpander.isEnabled`).
        let changes_view = cx.weak_entity();
        let expand = changes_view.clone();
        let options = changes_view.clone();
        let (has_rows, selected_changes) = {
            let tree = self.changes_tree.read(cx);
            (tree.has_rows(cx), tree.selected_files(cx).len())
        };
        let change_selected = selected_changes > 0;
        let can = |id: &str| self.files(cx).is_some_and(|files| files.can_perform(id, cx));
        let toolbar = ActionToolbar::new("log-changes-toolbar")
            .height(36.)
            .button(
                ActionButton::new("log-diff", "expui/vcs/diff.svg")
                    .action("Diff.ShowDiff", None)
                    .disabled(!can("Diff.ShowDiff"))
                    .on_click(cx.listener(|this, _, _, cx| this.show_diff(cx))),
            )
            .button(
                ActionButton::new("log-revert", "expui/vcs/revert.svg")
                    .action(REVERT, None)
                    .disabled(!change_selected)
                    .on_click(cx.listener(|this, _, _, cx| this.perform_on_changes(REVERT, cx))),
            )
            // `TabbedShowHistoryForRevisionAction` shows only with a VCS for the browser: that of the
            // shown changes' roots (`VcsLogChangesTreeComponents.getSelectedVcs`), so once a commit's
            // changes are in.
            .when(self.read_changes.is_some(), |toolbar| {
                toolbar.button(
                    ActionButton::new("log-history", "expui/general/history.svg")
                        .action(HISTORY, None)
                        .disabled(!can(HISTORY))
                        .on_click(cx.listener(|this, _, _, cx| this.perform_on_changes(HISTORY, cx))),
                )
            })
            // `HAS_AFFECTED_FILES`.
            .when(self.filter.set.paths.is_some(), |toolbar| {
                let button = ActionButton::new("log-only-affected", nodes::FOLDER)
                    .action("Vcs.Log.ShowOnlyAffectedChanges", None)
                    .on_click(cx.listener(|this, _, _, cx| this.set_only_affected(!this.only_affected, cx)));
                toolbar.button(button.selected(self.only_affected, cx.theme().color_or("ActionButton.pressedBackground", 0x4E5157), None))
            })
            // `Vcs.Log.ChangesBrowser.PresentationSettings`.
            .button(
                ActionButton::new("log-view-options", "expui/general/show.svg")
                    .action("ChangesView.ViewOptions", None)
                    .dropdown(true)
                    .on_click_bounds(move |bounds, window, cx| {
                        let (entries, choose) = (Self::changes_option_entries, Self::choose_changes_option);
                        options
                            .update(cx, |_, cx| PopupChain::open_groups_below(bounds, entries, choose, Self::options_popup, window, cx))
                            .ok();
                    }),
            )
            .spacer()
            .button(ActionButton::new("log-expand", general::EXPAND_ALL).action("ExpandAll", None).disabled(!has_rows).on_click(
                move |_, _, cx| {
                    expand.update(cx, |this, cx| this.changes_tree.update(cx, |tree, cx| tree.expand_all(cx))).ok();
                },
            ))
            .button(ActionButton::new("log-collapse", general::COLLAPSE_ALL).action("CollapseAll", None).disabled(!has_rows).on_click(
                move |_, _, cx| {
                    changes_view.update(cx, |this, cx| this.changes_tree.update(cx, |tree, cx| tree.collapse_all(cx))).ok();
                },
            ));
        let is_scrolled = changes.read(cx).is_scrolled(cx);
        let changes = self.under_toolbar(changes, is_scrolled, cx);
        let browser = div().size_full().flex().flex_col().child(toolbar).child(changes);
        // `ShowDetailsAction` off: the changes take the details' place too.
        if !self.show_details {
            return browser.into_any_element();
        }
        let least = log_layout::least_with_toolbar(jolt_ui::action_toolbar::height(cx.theme()));
        log_layout::with_details("log-details-splitter", browser, least, &self.details).into_any_element()
    }
}

impl GoToRefOwner for GitLogView {
    fn commits(&self) -> &Entity<CommitTable> {
        &self.table
    }

    fn go_to_ref_popup(&mut self) -> &mut Option<crate::go_to_ref::Shown> {
        &mut self.go_to_ref
    }

    fn go_to_commit(&mut self, target: CommitTarget, cx: &mut Context<Self>) {
        self.show_commit(target, cx);
    }

    fn awaits_commit(&self) -> bool {
        self.target.is_some() || self.finding.is_some()
    }

    fn forget_awaited(&mut self) {
        (self.target, self.finding) = (None, None);
    }

    fn tell_no_hash(&mut self, text: String, cx: &mut Context<Self>) {
        cx.emit(LogRequest::NotAHash(text));
    }
}

impl Render for GitLogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let divider = theme.color_or("OnePixelDivider.background", 0x26282C);
        let info = window_theme::info_foreground(theme);
        let data = self.data.read(cx);
        if data.repository().is_none() || data.error().is_some() {
            let text = data.error().cloned().unwrap_or_else(|| "No commits".into());
            return div().size_full().flex().items_center().justify_center().text_color(info).child(text).into_any_element();
        }
        let strip = self.branches_property.is_some().then(|| self.render_strip(cx));
        let branches = self.shows_branches().then(|| self.render_branches(cx));
        let (filters, least_log) = self.render_filters(window, cx);
        let details = self.render_details(cx);
        // The strip, then the branches (their panel's own line at the left, `SideBorder.LEFT`)
        // split from the log, whose table is split from the details.
        let panel = |branches| {
            let line = div().flex_none().w(px(1.)).h_full().bg(divider);
            div().size_full().flex().child(line).child(div().flex_1().min_w_0().child(branches))
        };
        let table = log_layout::with_progress(&self.table, &self.progress);
        let log = div().size_full().flex().flex_col().child(filters).child(table);
        let least_changes = log_layout::least_with_toolbar(jolt_ui::action_toolbar::height(cx.theme()));
        let main = Splitter::new("log-changes-splitter", false, CHANGES_PROPORTION, log, details).minimum_sizes(least_log, least_changes);
        let least = gpui::Size {
            width: least_log + jolt_ui::splitter::DIVIDER_WIDTH + least_changes,
            height: log_layout::least_with_details(least_changes, self.show_details)
                .max(search_field::height(cx) + log_layout::TABLE_LEAST_HEIGHT),
        };
        let mut main = main.into_any_element();
        if LogOption::DiffPreview.is_on(cx) {
            self.follow_with_preview(window, cx);
            let at_the_bottom = LogOption::PreviewAtTheBottom.is_on(cx);
            main = log_layout::with_preview("log-preview-splitter", at_the_bottom, main, least, &self.preview).into_any_element();
        }
        let beside = match branches {
            Some(branches) => {
                let split = Splitter::new("log-branches-splitter", false, BRANCHES_PROPORTION, panel(branches), main);
                split.minimum_sizes(1. + search_field::least_width(None, 0., cx), least.width).into_any_element()
            }
            None => main,
        };
        let content = div().flex_1().min_w_0().h_full().child(beside);
        // `UIUtil.getPanelBackground`: a tool window has its own behind all of it.
        let background = self.in_editor.then(|| cx.theme().color_or("Panel.background", 0x191A1C));
        let view = div()
            .size_full()
            .when_some(background, |view, color| view.bg(color))
            .flex()
            .children(strip)
            .child(content)
            .children(self.balloons.render(&cx.entity(), window, cx))
            .children(self.menu.render(window));
        let open_in_editor = cx.listener(|_, action: &jolt_ui::PerformAction, _, cx| match action.id.as_ref() {
            OPEN_IN_EDITOR => cx.emit(LogRequest::OpenInEditor),
            _ => cx.propagate(),
        });
        self.with_go_to_ref(view, cx).on_action(open_in_editor).into_any_element()
    }
}

/// A commit's file icon: the file's own, or by its name when it is gone (`VcsUtil.getIcon`).
pub(crate) fn commit_file_icon(path: &MachinePath) -> &'static str {
    crate::project_view::file_icon_for(path)
}

/// The offset `MigLayout`'s "center" gives a part `height` tall in a row `row` tall: the room
/// halved, a half pixel rounded down.
fn mig_center(row: f32, height: f32) -> f32 {
    ((row - height) / 2. + 0.5).floor()
}

/// `GitBranchesTreeUtil.FILTER_DEBOUNCE_MS`.
const BRANCH_FILTER_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(100);

/// `GitBranchesMatcherWrapper.MATCH_OFFSET`.
const MATCH_OFFSET: i32 = 10000;

/// `BranchesTreeMatcher`: a matcher for each word of the pattern (`FixingLayoutMatcher("*word",
/// IGNORE_CASE)` in a `GitBranchesMatcherWrapper`); a name matches when any word does, with the
/// longest of their matches.
struct BranchesTreeMatcher {
    matchers: Vec<jolt_ui::name_matcher::MinusculeMatcher>,
}

impl BranchesTreeMatcher {
    fn new(pattern: &str) -> Self {
        let matcher =
            |word: &str| jolt_ui::name_matcher::build_matcher(&format!("*{word}"), jolt_ui::name_matcher::MatchingMode::IgnoreCase);
        let words: Vec<&str> = pattern.split(' ').filter(|word| !word.is_empty()).map(str::trim).collect();
        let matchers = if words.is_empty() { vec![matcher("")] } else { words.into_iter().map(matcher).collect() };
        Self { matchers }
    }

    /// `match`: the matched ranges, by characters, of the word that matches the most.
    fn match_ranges(&self, name: &str) -> Option<Vec<std::ops::Range<usize>>> {
        self.matchers
            .iter()
            .filter_map(|matcher| matcher.matching_fragments(name))
            .max_by_key(|fragments| fragments.iter().map(|range| range.len()).sum::<usize>())
    }

    /// `matchingDegree`: one word's degree, raised the earlier its match starts; with more words,
    /// a partial match's 1.
    fn degree(&self, name: &str) -> Option<i32> {
        let fragments = self.match_ranges(name)?;
        Some(match self.matchers.as_slice() {
            [matcher] => {
                let degree = matcher.matching_degree_with_fragments(name, false, Some(&fragments));
                fragments.first().map_or(degree, |first| degree + MATCH_OFFSET - first.start as i32)
            }
            _ => 1,
        })
    }

    /// The degree of a name that matches in one fragment (`onMatchingChecked`'s `singleMatch`).
    fn single_match_degree(&self, name: &str) -> Option<i32> {
        (self.match_ranges(name)?.len() == 1).then(|| self.degree(name)).flatten()
    }
}

/// The tooltip of an action the code makes (`BranchesDashboardActions`, `VcsCherryPickAction`): its
/// text from `bundle`, its first count's form for a choice, and the first shortcut of the action
/// whose shortcuts it takes.
fn branch_action_tooltip(bundle: &str, key: &str, shortcut_of: Option<&str>, cx: &App) -> jolt_ui::help_tooltip::HelpTooltip {
    let text = jolt_ui::popup_menu::ActionTexts::message(&format!("messages.{bundle}"), key, &["0"], cx).unwrap_or_default();
    jolt_ui::help_tooltip::HelpTooltip::new(text).shortcut(shortcut_of.and_then(|id| jolt_ui::popup_menu::ActionShortcuts::text(id, cx)))
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use jolt_ui::list_popup::ListEntry;

    use super::*;

    /// Where files are listed: the commit's own as a dot, and the first letters of a parent's subject.
    fn listed(view: &Entity<GitLogView>, cx: &TestAppContext) -> Vec<String> {
        view.read_with(cx, |view, _| {
            let of = |parent: Option<usize>| parent.map_or(".", |at| &view.shown_changes.to_parents[at].subject[..1]);
            view.shown_changes.all().map(|(parent, change)| format!("{} {}", of(parent), change.as_change().path.display())).collect()
        })
    }

    /// A further tab has filters of its own, which come back, and shows what was read only once it is in front.
    #[gpui::test]
    fn a_further_tab_waits_until_it_is_in_front(cx: &mut TestAppContext) {
        crate::test_support::connect(cx);
        let (_folder, repository) = crate::test_support::repository(&[("a.txt", "a\n")]);
        let root = repository.root().to_owned();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::test_support::load_texts(cx);
        });
        crate::test_support::commit(MachinePath::new(&root), &[("b.txt", "b\n")], "second");
        let main = cx.new(|cx| GitLogView::new(root.clone().into(), cx));
        main.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked();
        let data = main.read_with(cx, |view, _| view.data().clone());
        let filters =
            LogFilters { filters: jolt_vcs_log::Filters { paths: Some(vec!["b.txt".into()]), ..Default::default() }, ..Default::default() };
        let subjects = |view: &Entity<GitLogView>, cx: &TestAppContext| {
            view.read_with(cx, |view, cx| {
                let rows = view.table.read(cx).rows();
                (0..rows.len()).map(|row| rows.row(row).unwrap().commit.subject.clone()).collect::<Vec<_>>()
            })
        };
        let show = |view: &Entity<GitLogView>, cx: &mut TestAppContext| {
            view.update(cx, |view, cx| view.set_in_front(true, cx));
            cx.run_until_parked();
        };

        let tab = cx.new(|cx| GitLogView::in_tab(root.clone().into(), data.clone(), 1, Some(filters.clone()), cx));
        cx.run_until_parked();
        assert_eq!((subjects(&main, cx).len(), subjects(&tab, cx).len()), (2, 0));
        show(&tab, cx);
        assert_eq!(subjects(&tab, cx), ["second"]);

        tab.update(cx, |view, cx| view.set_in_front(false, cx));
        crate::test_support::commit(MachinePath::new(&root), &[("b.txt", "bb\n")], "third");
        main.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked();
        assert_eq!((subjects(&main, cx).len(), subjects(&tab, cx)), (3, vec!["second".to_owned()]));
        show(&tab, cx);
        assert_eq!(subjects(&tab, cx), ["third", "second"]);

        let again = cx.new(|cx| GitLogView::in_tab(root.clone().into(), data.clone(), 1, None, cx));
        assert!(again.read_with(cx, |view, _| view.filters()) == filters);

        // One for the history of folders selects its first commit.
        let history = cx.new(|cx| GitLogView::in_tab(root.clone().into(), data, 2, Some(filters), cx));
        history.update(cx, |view, cx| view.begin_as_history(cx));
        show(&history, cx);
        history.read_with(cx, |view, cx| {
            assert!(view.only_affected && !view.awaits_first);
            assert_eq!(view.table.read(cx).selection().single_row(), Some(0));
        });
        assert!(main.read_with(cx, |view, _| view.filters().is_empty()));
    }

    /// The Find shortcut goes from the branches to their field and back.
    #[gpui::test]
    fn find_goes_to_the_branches_field(cx: &mut TestAppContext) {
        let (_folder, repository) = crate::test_support::repository(&[("a.txt", "a\n")]);
        let root = repository.root().to_owned();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::test_support::load_texts(cx);
            for id in crate::component_keymap_actions() {
                let actions = id.1.into_iter().filter(|action| [FIND, GO_TO_REF].contains(action));
                cx.bind_keys(
                    actions.map(|action| gpui::KeyBinding::new("cmd-f", jolt_ui::PerformAction { id: action.into() }, Some(id.0))),
                );
            }
        });
        let (view, mut cx) = cx.add_window_view(|_, cx| GitLogView::new(root.into(), cx));
        view.update(&mut cx, |view, cx| view.refresh(cx));
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |view, cx| view.show_branches(true, window, cx));
        });
        cx.run_until_parked_with_frame();
        let mut focused_after = |keys: &str| {
            cx.simulate_keystrokes(keys);
            cx.run_until_parked_with_frame();
            let popups = cx.windows().len() - 1;
            cx.update(|window, cx| {
                let view = view.read(cx);
                let (tree, field) = (view.branches_tree.focus_handle(cx), view.branch_search.focus_handle(cx));
                (tree.contains_focused(window, cx), field.contains_focused(window, cx), popups)
            })
        };
        assert_eq!(focused_after("cmd-f"), (false, true, 0));
        assert_eq!(focused_after("cmd-f"), (true, false, 0));
        assert_eq!(focused_after("cmd-f escape"), (true, false, 0));
        // Beside them it asks where to go.
        cx.update(|window, cx| window.focus(&view.read(cx).table.focus_handle(cx), cx));
        cx.simulate_keystrokes("cmd-f");
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 2);
    }

    #[gpui::test]
    fn a_merge_shows_its_own_changes_and_those_to_its_parents(cx: &mut TestAppContext) {
        crate::test_support::connect(cx);
        let dir = std::env::temp_dir().join(format!("jolt-log-merge-{}", std::process::id()));
        let (repository, hash, _) = log_changes::tests::merge(MachinePath::new(&dir));
        let root = repository.root().to_path_buf();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let view = cx.new(|cx| GitLogView::new(root.into(), cx));
        view.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked();
        view.update(cx, |view, cx| view.show_commit(CommitTarget { hash: hash.clone(), path: None, is_text: false }, cx));
        cx.run_until_parked();
        let own = [". added", ". both", ". gone", ". moved", ". new"];
        assert_eq!(listed(&view, cx), own);

        cx.update(|cx| LogOption::ChangesToParents.set(true, cx));
        cx.run_until_parked();
        let left = ["l added", "l both", "l gone", "l moved", "l new", "l right"];
        let right = ["r added", "r both", "r gone", "r left", "r moved", "r new"];
        assert_eq!(listed(&view, cx), [&own[..], &left, &right].concat());

        // The preview goes through all of them, other comparisons only with one of a parent's selected.
        let sizes = |cx: &mut TestAppContext| {
            view.read_with(cx, |view, cx| {
                {
                    let files = view.files(cx).unwrap();
                    [files.preview_chain(cx), files.chain(cx)]
                }
                .map(|chain| chain.map(|(chain, at)| (chain.len(), at)))
            })
        };
        assert_eq!(sizes(cx), [Some((17, 0)), Some((5, 0))]);
        let shown = view.read_with(cx, |view, cx| view.files(cx).unwrap().preview_chain(cx).unwrap().0[6].clone());
        assert_eq!((shown.path(), shown.tag), (Some(MachinePath::new(&repository.root().join("both"))), 1));
        view.update(cx, |view, cx| view.select_shown(&shown, cx));
        assert_eq!(sizes(cx), [Some((17, 6)), Some((17, 6))]);
        let selected = |cx: &mut TestAppContext| view.read_with(cx, |view, cx| view.files(cx).unwrap().selected(cx));
        assert_eq!(selected(cx).len(), 1);

        // Only what the filter's paths affect.
        view.update(cx, |view, cx| {
            view.filter.set.paths = Some(vec!["left".into(), "gone".into()]);
            view.set_only_affected(true, cx);
        });
        assert_eq!(listed(&view, cx), [". gone", "l gone", "r gone", "r left"]);
        view.update(cx, |view, cx| view.set_only_affected(false, cx));
        assert_eq!(listed(&view, cx).len(), 17);
        cx.update(|cx| LogOption::ChangesToParents.set(false, cx));
        cx.run_until_parked();
        assert_eq!(listed(&view, cx), own);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[gpui::test]
    fn the_preview_follows_the_selected_changes(cx: &mut TestAppContext) {
        crate::test_support::connect(cx);
        let dir = tempfile::tempdir().unwrap();
        let (repository, hash, _) = log_changes::tests::merge(MachinePath::new(dir.path()));
        let root = repository.root().to_path_buf();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let (view, mut cx) = cx.add_window_view(|_, cx| GitLogView::new(root.clone().into(), cx));
        let cx = &mut cx;
        view.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked_with_frame();
        let show = |hash: &str, cx: &mut gpui::VisualTestContext| {
            let target = CommitTarget { hash: hash.to_owned(), path: None, is_text: false };
            view.update(cx, |view, cx| view.show_commit(target, cx));
        };
        // The file that the preview shows, once it has followed.
        let shown = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked_with_frame();
            cx.advance_clock(PREVIEW_DELAY);
            cx.run_until_parked_with_frame();
            let path = view
                .read_with(cx, |view, cx| view.preview.read(cx).asked().and_then(|request| request.path().map(MachinePath::to_path_buf)));
            path.map(|path| path.strip_prefix(&root).unwrap().display().to_string())
        };
        let select = |names: &'static [&str], cx: &mut gpui::VisualTestContext| {
            view.update(cx, |view, cx| view.changes_tree.update(cx, |tree, cx| tree.select_files(names, cx)));
        };
        show(&hash, cx);
        assert_eq!(shown(cx), None);
        cx.update(|_, cx| LogOption::DiffPreview.set(true, cx));
        assert_eq!(shown(cx).as_deref(), Some("added"));
        select(&["gone"], cx);
        assert_eq!(shown(cx).as_deref(), Some("gone"));
        // It stays at one of several, and goes to the first of others.
        select(&["both", "gone"], cx);
        assert_eq!(shown(cx).as_deref(), Some("gone"));
        select(&["both", "new"], cx);
        assert_eq!(shown(cx).as_deref(), Some("both"));

        // Another commit's files aren't selected, whatever was before.
        select(&["both"], cx);
        let parent = crate::test_support::git(MachinePath::new(&root), &["rev-parse", &format!("{hash}~1")]);
        show(&parent, cx);
        assert!(shown(cx).is_some());
        assert_eq!(view.read_with(cx, |view, cx| view.files(cx).unwrap().selected(cx).len()), 0);

        cx.update(|_, cx| LogOption::DiffPreview.set(false, cx));
        assert_eq!(shown(cx), None);
    }

    #[gpui::test]
    fn the_previews_place_is_an_option_while_it_shows(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(dir.path()));
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let view = cx.new(|cx| GitLogView::new(dir.path().to_path_buf().into(), cx));
        let options = |group: Option<&str>, cx: &mut TestAppContext| {
            let entries = view.read_with(cx, |view, cx| view.changes_option_entries(group, cx));
            let id = |entry: ListEntry| match entry {
                ListEntry::Item(item) => Some((item.id.to_string(), item.submenu)),
                _ => None,
            };
            entries.into_iter().filter_map(id).collect::<Vec<_>>()
        };
        use table_properties::{PREVIEW_LOCATION, PREVIEW_TO_THE_BOTTOM, PREVIEW_TO_THE_RIGHT, SHOW_DETAILS, SHOW_DIFF_PREVIEW};
        let layout = [(SHOW_DETAILS.to_owned(), false), (SHOW_DIFF_PREVIEW.to_owned(), false)];
        assert_eq!(options(None, cx)[2..], layout);
        view.update(cx, |view, cx| view.choose_changes_option(SHOW_DIFF_PREVIEW, cx));
        assert_eq!(options(None, cx)[4..], [(PREVIEW_LOCATION.to_owned(), true)]);
        let places = [PREVIEW_TO_THE_BOTTOM, PREVIEW_TO_THE_RIGHT].map(|id| (id.to_owned(), false));
        assert_eq!(options(Some(PREVIEW_LOCATION), cx), places);
        view.update(cx, |view, cx| view.choose_changes_option(PREVIEW_TO_THE_RIGHT, cx));
        assert!(cx.update(|cx| !LogOption::PreviewAtTheBottom.is_on(cx)));
    }
}
