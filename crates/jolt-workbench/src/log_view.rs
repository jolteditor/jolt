// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/MainFrame.java
// - plugins/git4idea/backend/src/ui/branch/dashboard/BranchesTreeModel.kt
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

mod view_options;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement, Pixels, Render,
    SharedString, Styled, Window, div, px,
};
use jolt_git::{Commit, RefKind, Repository};
use jolt_ui::current_theme::{tree, window as window_theme};
use jolt_ui::icons::{general, nodes};
use jolt_ui::search_field::{self, SearchFieldWithExtension};
use jolt_ui::splitter::Splitter;
use jolt_ui::{ActionButton, ActiveTheme};

use jolt_ui::action_toolbar::{self, ActionToolbar};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::expand_stripe_button::ExpandStripeButton;
use jolt_ui::label_balloon::LabelBalloons;
use jolt_ui::list_popup::PopupChain;
use jolt_ui::tree::{CellState, Tree, TreeLayout, TreeNode, TreeRow};

use crate::change_diff::ChangeRequest;
use crate::change_preview::{ChangePreview, ChangePreviewEvent};
use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, OPEN_PREVIEW, TreeKind, under_toolbar};
use crate::commit_details_list::{CommitDetailsList, OpenCommit};
use crate::commit_table::{CommitRows, CommitTable, CommitTableEvent, HighlightedRows};
use crate::commit_view::PreviewChange;
use crate::context_menus;
use crate::filter_popups::{FilterKind, FilterOwner, FilterState};
use crate::log_changes::{self, CommitChanges, LogChange};
use crate::log_data::{Collapsed, LogData, LogDataEvent, WholeLog};
use crate::log_filters;
use crate::log_graph::{self, GraphElement};
use crate::log_layout;
use crate::log_refs::LogRefs;
use crate::main_menu::{git_message, log_message, message};
use crate::stage_tree::{self, Kind, Place};
use crate::table_properties;
use jolt_settings::log_properties::LogProperty;
use jolt_settings::{LogOption, LogOptions, LogProperties, LogPropertiesChanged};
use jolt_ui::status_text::StatusLine;

/// Where the project keeps whether the commit details show (`CommonUiProperties.SHOW_DETAILS`).
const GIT: &str = "messages.GitBundle";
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
type MeasuredFilters = (Option<(String, bool, bool)>, log_filters::Filters);

/// `VcsLogClassicFilterUi.VCS_LOG_TEXT_FILTER_HISTORY`.
const TEXT_HISTORY_KEY: &str = "Vcs.Log.Text.Filter.History";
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
    /// A right click on a ref in the branches tree.
    BranchMenu {
        kind: RefKind,
        name: String,
        position: gpui::Point<Pixels>,
    },
    /// A right click in the changes browser.
    ChangesMenu(gpui::Point<Pixels>),
    /// `ShowStandaloneDiffAction` in the changes browser: a tab of its own.
    StandaloneDiff(Vec<ChangeRequest>, usize),
    /// `OpenRepositoryVersionAction`: files as commits have them.
    OpenVersions(Vec<ChangeRequest>),
    /// `TabbedShowHistoryForRevisionAction`: the history of a file up to a commit.
    ShowHistory(PathBuf, String),
    /// Files to edit.
    EditFiles(Vec<PathBuf>),
    /// `CreatePatchFromChangesAction`: a patch of the changes, right into the clipboard or not.
    CreatePatch {
        changes: Vec<ChangeRequest>,
        copies: bool,
    },
    /// `RevertCommittedStuffAbstractAction`: files' changes to make here too, or to take back.
    ApplyChanges {
        changes: Vec<ChangeRequest>,
        reverse: bool,
    },
    /// `GetVersionAction`: the changes' files as the commit has them.
    GetVersions(Vec<ChangeRequest>),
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
}

/// A commit to go to, and the file to select among its changes, from the repository's root.
#[derive(Clone, Debug)]
pub struct CommitTarget {
    pub hash: String,
    pub path: Option<PathBuf>,
    /// It was asked for by a text, which may be a reference too (`jumpToHash`): the message about a commit that isn't shown says so.
    pub is_text: bool,
}

/// The number of the list that a change of `kind` is in ([`ChangeRequest::tag`]).
fn tag_of(kind: Kind) -> usize {
    match kind {
        Kind::ToParent(parent) => parent + 1,
        _ => 0,
    }
}

impl gpui::EventEmitter<LogRequest> for GitLogView {}

pub struct GitLogView {
    /// The repository's log, which the histories of files read too, and what it last read.
    data: Entity<LogData>,
    log: WholeLog,
    /// The commit to go to once the log is read.
    target: Option<CommitTarget>,
    path_to_select: Option<PathBuf>,
    /// The commits table.
    table: Entity<CommitTable>,
    /// What clicks on the graph collapsed (`CollapsedController`'s `CollapsedGraph`), until the
    /// shown commits are filtered or read again, which builds a new graph.
    collapsed: Collapsed,
    /// The selected commits the details and changes were last asked for, by hash.
    shown: Vec<String>,
    /// The selected commits' details.
    details: Entity<CommitDetailsList>,
    options_popup: Option<PopupChain>,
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
    changes_cache: HashMap<String, Rc<CommitChanges>>,
    /// The branches tree's search field (`BranchesTreeSearchField`), the pattern the tree was
    /// last filtered with (`BranchesFilteringSpeedSearch`, a `FILTER_DEBOUNCE_MS` after typing)
    /// and the pending filtering.
    branch_search: Entity<jolt_ui::text_field::TextField>,
    branch_pattern: String,
    branch_filtering: Option<gpui::Task<()>>,
    /// Whether the filter left no ref, which the field shows (`noHits`).
    branch_no_hits: bool,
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
    project_root: PathBuf,
    properties: LogProperties,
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
    /// The commits touching the Paths filter's paths, as Git found them for those paths; read
    /// again for new paths and after the log is read again.
    path_commits: Option<(Vec<String>, HashSet<String>)>,
    /// A fetch runs, which disables Fetch (`GitFetch.update`).
    fetching: bool,
}

impl FilterOwner for GitLogView {
    fn log_data(&self) -> &Entity<LogData> {
        &self.data
    }

    fn whole_log(&self) -> &WholeLog {
        &self.log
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
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let data = cx.new(|_| LogData::new(root.clone()));
        cx.subscribe(&data, |this: &mut Self, data, event: &LogDataEvent, cx| match event {
            LogDataEvent::Reading => {
                this.path_commits = None;
                cx.notify();
            }
            LogDataEvent::Read => this.log_read(data, cx),
        })
        .detach();
        let view = cx.weak_entity();
        let table = cx.new(|cx| {
            let view = view.clone();
            let empty_text = move |cx: &App| view.upgrade().map(|view| Self::empty_text(&view, cx)).unwrap_or_default();
            CommitTable::new(Vec::new(), empty_text, cx)
        });
        let properties = LogProperties::of_log(&root);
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
            actions: &["Diff.ShowDiff", OPEN_PREVIEW, "Diff.ShowStandaloneDiff", "EditSource"],
            opens: true,
        };
        let changes_tree = cx.new(|cx| ChangesTree::new(options, cx));
        changes_tree.update(cx, |tree, cx| tree.set_empty_text(Some("Select commit to view changes".into()), cx));
        // The branches tree's popup (`BranchesTreeComponent`'s `Git.Branch` actions for the ref) and
        // the changes browser's (`Vcs.RepositoryChangesBrowserMenu`).
        cx.subscribe(&branches_tree, |this: &mut Self, tree, event: &jolt_ui::tree::TreeEvent<String>, cx| {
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
                if this.log.refs.refs.iter().any(|r| r.kind == kind && r.name == name) {
                    cx.emit(LogRequest::BranchMenu { kind, name: name.to_owned(), position: *position });
                }
            }
        })
        .detach();
        cx.subscribe(&changes_tree, |this: &mut Self, _, event: &ChangesTreeEvent, cx| match event {
            ChangesTreeEvent::ContextMenu(position) => cx.emit(LogRequest::ChangesMenu(*position)),
            ChangesTreeEvent::Open => this.show_diff(cx),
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
        let text_filter = cx.new(jolt_ui::text_field::TextField::new);
        let text_history = jolt_settings::search_history(&text_filter, TEXT_HISTORY_KEY, cx);
        // `TextFilterField.onFocusLost` only applies the filter.
        text_history.update(cx, |history, _| history.remember_on_blur(false));
        let details = cx.new(|cx| CommitDetailsList::new(root.clone(), cx));
        cx.subscribe(&details, |this, _, OpenCommit(hash), cx| {
            this.show_commit(CommitTarget { hash: hash.clone(), path: None, is_text: false }, cx);
        })
        .detach();
        let mut view = Self {
            project_root: root,
            properties,
            data,
            log: WholeLog::default(),
            table,
            branches_tree,
            branch_cells: HashMap::new(),
            branch_search: {
                let field = cx.new(jolt_ui::text_field::TextField::new);
                field.update(cx, |field, _| field.clear_on_escape());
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
            changes_tree,
            preview,
            preview_is_due: true,
            preview_update: None,
            measured_filters: None,
            filter: Default::default(),
            path_commits: None,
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
            applied_filter: String::new(),
            filter_focused: Default::default(),
            regex: false,
            match_case: false,
            target: None,
            path_to_select: None,
            collapsed: Collapsed::default(),
            shown: Vec::new(),
            details,
            options_popup: None,
            compared: None,
            comparisons: 0,
            balloons: LabelBalloons::new(|this: &mut Self| &mut this.balloons),
        };
        view.refresh(cx);
        view
    }

    /// Whether the repository has remotes to fetch from.
    pub fn has_remotes(&self) -> bool {
        !self.log.refs.remotes.is_empty()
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
    fn log_read(&mut self, data: Entity<LogData>, cx: &mut Context<Self>) {
        let target = self.target.take();
        if data.read(cx).error().is_none() {
            self.log = data.read(cx).log().clone();
            let _ = self.rebuild_branches(cx);
            self.refilter(true, cx);
            if let Some(target) = target {
                self.show_commit(target, cx);
            }
        }
        cx.notify();
    }

    fn repository<'a>(&self, cx: &'a App) -> Option<&'a Repository> {
        self.data.read(cx).repository()
    }

    /// The repository's branches and tags.
    pub(crate) fn refs(&self) -> &LogRefs {
        &self.log.refs
    }

    /// The branches with a commit among theirs, `HEAD` with them.
    pub(crate) fn containing_branches(&self, hash: &str) -> Vec<String> {
        self.log.containing_branches(&[hash]).pop().unwrap_or_default()
    }

    /// `GitLogBranchOperationsActionGroup` for one selected commit without branches but the
    /// current one (local or remote): `GitRebaseOntoCommitAction`'s text (GitBundle
    /// `branches.rebase.onto.selected.commit` with the current branch quoted), shown while the
    /// commit isn't in the current branch, and in the detached state.
    pub(crate) fn rebase_onto_text(&self, cx: &App) -> Option<String> {
        let table = self.table.read(cx);
        let row = table.selection().single_row()?;
        let commit = table.rows().commits.get(row)?;
        let branched = self.log.refs.refs_of(&commit.hash).iter().any(|r| match r.kind {
            RefKind::LocalBranch => self.log.refs.current_branch.as_deref() != Some(r.name.as_str()),
            RefKind::RemoteBranch => true,
            RefKind::Tag => false,
        });
        if branched {
            return None;
        }
        // `getCurrentBranchTruncatedPresentation`: HEAD's commit while no branch is checked out.
        let current = match &self.log.refs.current_branch {
            Some(_) if table.rows().on_current_branch.contains(&row) => return None,
            Some(branch) => branch,
            None => crate::change_diff::short_hash(self.log.refs.head.as_ref()?),
        };
        Some(message(GIT, "branches.rebase.onto.selected.commit", &[&crate::branches_popup::quoted(current)], cx))
    }

    /// The filter over the loaded commits (`log_filter::filter` with the applied text and the
    /// regular expression and match case options); the selection follows its commits while the
    /// filter keeps them.
    fn filters_changed(&mut self, cx: &mut Context<Self>) {
        self.refilter(false, cx);
    }

    /// `VcsLogGraphTable.updateDataPack`: the shown commits for the filters, `permanent_changed`
    /// when the log itself was read again.
    fn refilter(&mut self, permanent_changed: bool, cx: &mut Context<Self>) {
        // A new visible graph (`PermanentGraphImpl.createVisibleGraph`) starts with nothing collapsed.
        self.collapsed = Collapsed::default();
        self.show_commits(permanent_changed, true, cx);
    }

    /// The shown commits for the filters and what the graph has collapsed; the scroll position
    /// kept by the commit at the top (`SelectionSnapshot.restore`) when `scroll`, else as it is.
    fn show_commits(&mut self, permanent_changed: bool, scroll: bool, cx: &mut Context<Self>) {
        // The Paths filter asks Git (`VcsLogFiltererImpl.filterByDetails` through the log
        // provider): the shown commits stay until it answers.
        if let Some(paths) = self.filter.set.paths.clone()
            && self.path_commits.as_ref().is_none_or(|(loaded, _)| *loaded != paths)
        {
            self.load_path_commits(paths, permanent_changed, cx);
            return;
        }
        let (commits, highlight) = crate::log_filter::filter(&self.log.commits, &self.applied_filter, self.regex, self.match_case);
        let mut commits = self.filter_by_others(commits, cx);
        if self.collapsible() {
            commits.retain(|commit| !self.collapsed.hidden.contains(&commit.hash));
        }
        // `updateDataPack`: other filters measure the dynamic columns again.
        let text = (!self.applied_filter.trim().is_empty()).then(|| (self.applied_filter.clone(), self.regex, self.match_case));
        let filters = (text.is_some() || !self.filter.set.is_empty()).then(|| (text, self.filter.set.clone()));
        if filters != self.measured_filters {
            self.measured_filters = filters;
            self.table.update(cx, |table, _| table.measure_columns_again());
        }
        self.update_comparison(permanent_changed, cx);
        let filtered_by_me = self.filter.set.user.as_ref().is_some_and(|values| values.iter().all(|value| value == log_filters::ME));
        let highlights = |property| self.properties.is_on(property);
        let highlights_branch = highlights(view_options::CURRENT_BRANCH)
            && log_filters::highlights_current_branch(self.filter.set.branch.as_deref(), &self.log.refs);
        let show_long_edges = self.properties.is_on(view_options::LONG_EDGES);
        let collapsed = self.collapsible().then_some(&self.collapsed);
        let rows = CommitRows {
            highlight,
            bold_users: if filtered_by_me || !highlights(view_options::MY_COMMITS) {
                HashSet::new()
            } else {
                self.data.read(cx).bold_users()
            },
            highlighted: if highlights_branch { HighlightedRows::CurrentBranch } else { HighlightedRows::None },
            repository: self.data.read(cx).repository().cloned(),
            grays_merges: highlights(view_options::MERGE_COMMITS),
            not_picked: self.compared.as_ref().and_then(|compared| compared.not_picked.clone()),
            ..self.log.graph().visible_rows(commits, &self.log.refs, collapsed, show_long_edges)
        };
        self.table.update(cx, |table, cx| table.set_rows(rows, permanent_changed, scroll, cx));
        // `VcsLogAsyncChangesTreeModel.affectedPaths`.
        if self.only_affected && self.affected_paths != self.filter.set.paths {
            self.rebuild_changes(cx);
            self.update_preview(cx);
        }
        cx.emit(LogRequest::DisplayNameChanged);
        cx.notify();
    }

    /// The commits the Branch, User and Date filters leave of `commits` (`VisiblePackBuilder`):
    /// those the matching branches reach (`getMatchingHeads`, with the revision and range
    /// filters), by the users and in the dates set.
    fn filter_by_others(&self, commits: Vec<Commit>, cx: &App) -> Vec<Commit> {
        if self.filter.set.is_empty() {
            return commits;
        }
        let reachable: Option<HashSet<String>> = self.filter.set.branch.as_ref().map(|values| {
            let graph = self.log.graph();
            let (rows, parents) = (&graph.rows, &graph.parents);
            let head = self.log.refs.head.as_deref().and_then(|hash| rows.get(hash).copied());
            // A ref or a hash to its row (`VcsLogRefs`, `findCommitId`).
            let resolve = |name: &str| -> Option<usize> {
                if name == "HEAD" {
                    return head;
                }
                self.log
                    .refs
                    .refs
                    .iter()
                    .find(|r| r.name == name && r.kind != RefKind::Tag)
                    .or_else(|| self.log.refs.refs.iter().find(|r| r.name == name))
                    .and_then(|r| rows.get(r.target.as_str()).copied())
                    .or_else(|| rows.get(name).copied())
            };
            let filter = log_filters::BranchFilter::new(values, &log_filters::branch_names(&self.log.refs.refs));
            let mut heads: Vec<usize> = Vec::new();
            if filter.has_branches() {
                heads.extend(head.filter(|_| filter.matches("HEAD")));
                heads.extend(
                    self.log
                        .refs
                        .refs
                        .iter()
                        .filter(|r| r.kind != RefKind::Tag && filter.matches(&r.name))
                        .filter_map(|r| rows.get(r.target.as_str()).copied()),
                );
            }
            heads.extend(filter.revisions.iter().filter_map(|hash| rows.get(hash.as_str()).copied()));
            let mut visible = log_filters::reachable(parents, heads);
            // `VcsLogRangeFilter`: what the range's end reaches and its start doesn't.
            for (from, to) in &filter.ranges {
                let to = log_filters::reachable(parents, resolve(to));
                let from = log_filters::reachable(parents, resolve(from));
                for row in 0..visible.len() {
                    visible[row] |= to[row] && !from[row];
                }
            }
            self.log.commits.iter().zip(visible).filter(|(_, visible)| *visible).map(|(commit, _)| commit.hash.clone()).collect()
        });
        let users = self.filter.set.user.as_ref().map(|values| {
            let current = self.data.read(cx).me().map(|(name, email)| log_filters::User::new(name, email));
            (values, log_filters::UserResolver::new(&log_filters::all_users(&self.log.commits), current))
        });
        commits
            .into_iter()
            .filter(|commit| {
                reachable.as_ref().is_none_or(|reachable| reachable.contains(&commit.hash))
                    && users.as_ref().is_none_or(|(values, resolver)| resolver.matches(values, commit))
                    && self.filter.set.date.is_none_or(|date| date.matches(commit))
                    && (self.filter.set.paths.is_none()
                        || self.path_commits.as_ref().is_some_and(|(_, commits)| commits.contains(&commit.hash)))
            })
            .collect()
    }

    /// Reads the commits touching `paths`, then filters again.
    fn load_path_commits(&mut self, paths: Vec<String>, permanent_changed: bool, cx: &mut Context<Self>) {
        let Some(repository) = self.repository(cx).cloned() else { return };
        let plain: Vec<String> = paths.iter().map(|path| log_filters::plain_path(path).to_owned()).collect();
        let task = cx.background_spawn(async move { repository.commits_touching(&plain) });
        cx.spawn(async move |this, cx| {
            let commits = task.await.unwrap_or_default();
            this.update(cx, |this, cx| {
                if this.filter.set.paths.as_ref() == Some(&paths) {
                    this.path_commits = Some((paths, commits));
                    this.refilter(permanent_changed, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Whether any filter is set (`VcsLogFilterCollection.isEmpty`, negated).
    fn has_filters(&self) -> bool {
        !self.applied_filter.trim().is_empty() || !self.filter.set.is_empty()
    }

    /// `VcsLogFilterUiEx.clearFilters`, the empty table's Reset Filters: no filter, the text
    /// filter's field emptied (`addSetFilterListener`).
    fn clear_filters(&mut self, cx: &mut Context<Self>) {
        self.text_filter.update(cx, |field, cx| field.set_text("", cx));
        self.applied_filter.clear();
        self.filter.set = Default::default();
        self.apply_filters(cx);
    }

    /// The log's tab name (`VcsLogTabsUtil.generateDisplayName`): VcsLogBundle `vcs.log.tab.name`,
    /// then the filters' presentation after a colon (`ContentUtilEx.getFullName`), shortened to 150
    /// characters. The text filter shows quoted (`VcsLogTextFilter.getDisplayText`); when its text
    /// is hashes, the hash filter's short hashes show instead (`getPresentation`).
    pub(crate) fn display_name(&self) -> String {
        const TAB_NAME: &str = "Log";
        let text = &self.applied_filter;
        let has_text = !text.trim().is_empty();
        if !has_text && self.filter.set.is_empty() {
            return TAB_NAME.to_owned();
        }
        let presentation = match crate::log_filter::hashes(text).filter(|_| has_text) {
            // `VcsLogHashFilterImpl.getDisplayText`: `VcsLogUtil.getShortHash` of each.
            Some(hashes) => hashes.iter().map(|hash| crate::change_diff::short_hash(hash)).collect::<Vec<_>>().join(", "),
            None => log_filters::presentation(&self.filter.set, has_text.then(|| format!("'{text}'"))),
        };
        // `StringUtil.shortenTextWithEllipsis(presentation, 150, 20)`: three dots.
        format!("{TAB_NAME}: {}", jolt_ui::strings::shorten_text_with_symbol(&presentation, 150, 20, "..."))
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

    /// `GitCommitEditingActionBase.checkCommitsEditingAvailability`: what keeps the history of the selected commits from being
    /// changed, if anything does.
    pub(crate) fn why_not_editable(&self, cx: &App) -> Option<String> {
        let commits = self.table.read(cx).action_commits();
        let (first, last) = (commits.first()?, commits.last()?);
        if self.log.refs.head.is_none() {
            let count = commits.len().to_string();
            return Some(message(GIT, "rebase.log.multiple.commit.editing.action.cant.find.head", &[&count], cx));
        }
        if let Some(merge) = commits.iter().find(|commit| commit.parents.len() > 1) {
            let count = merge.parents.len().to_string();
            return Some(message(GIT, "rebase.log.commit.editing.action.disabled.parents.description", &[&count], cx));
        }
        // `checkCommitsCanBeEdited`.
        let containing = self.log.containing_branches(&[&first.hash, &last.hash]);
        if containing.iter().any(|branches| !branches.iter().any(|name| name == "HEAD")) {
            return Some(message(GIT, "rebase.log.commit.editing.action.commit.not.in.head.error.text", &[], cx));
        }
        let patterns = crate::update_process::git_options(cx).protected_branches;
        let protected = self.log.refs.protected_remote_branch(&containing.concat(), &patterns)?;
        Some(message(GIT, "rebase.log.commit.editing.action.commit.pushed.to.protected.branch.error.text", &[protected], cx))
    }

    /// Selects a commit and centers it (`VcsLogUiEx.jumpTo`), once it is read, and one of its files (`selectFilePath`).
    pub(crate) fn show_commit(&mut self, target: CommitTarget, cx: &mut Context<Self>) {
        if self.data.read(cx).loading() {
            self.target = Some(target);
            return;
        }
        if self.collapsed.hidden.contains(&target.hash) {
            self.collapsed = Collapsed::default();
            self.show_commits(false, false, cx);
        }
        if let Some(row) = self.table.read(cx).rows().commits.iter().position(|commit| commit.hash == target.hash) {
            if target.path.is_none() {
                let (view, focus) = (cx.entity_id(), self.table.focus_handle(cx));
                cx.defer(move |cx| {
                    cx.with_window(view, |window, cx| window.focus(&focus, cx));
                });
            }
            self.path_to_select = target.path;
            self.table.update(cx, |table, cx| table.jump_to_row(row, cx));
            return;
        }
        let filtered_out = self.log.commits.iter().any(|commit| commit.hash == target.hash);
        if !filtered_out && self.data.update(cx, |data, cx| data.read_more(cx)) {
            // An older commit: the log reads more of them.
            self.target = Some(target);
            return;
        }
        cx.emit(LogRequest::CommitNotShown { target, filtered_out });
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
        let commits: Vec<Commit> = self.table.read(cx).selected_commits().into_iter().cloned().collect();
        let hashes: Vec<String> = commits.iter().map(|commit| commit.hash.clone()).collect();
        if hashes == self.shown && !hashes.is_empty() {
            self.select_awaited_path(cx);
            return;
        }
        let repository = self.repository(cx).cloned();
        if let Some(repository) = &repository {
            let (log, commits) = (self.log.clone(), commits.iter().collect::<Vec<_>>());
            self.details.update(cx, |details, cx| details.show(&commits, log, repository, cx));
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
        let missing: Vec<Commit> = commits.into_iter().filter(|commit| !self.changes_cache.contains_key(&commit.hash)).collect();
        if missing.is_empty() {
            self.show_selected_changes(&HashMap::new(), cx);
        } else {
            self.show_changes(None, cx);
            let task = cx.background_spawn(async move {
                let read = |commit: &Commit| CommitChanges::read(&repository, &commit.hash, &commit.parents).unwrap_or_default();
                missing.into_iter().map(|commit| (read(&commit), commit.hash)).collect::<Vec<_>>()
            });
            cx.spawn(async move |this, cx| {
                let loaded = task.await;
                this.update(cx, |this, cx| {
                    let loaded = loaded.into_iter().map(|(changes, hash)| (hash, Rc::new(changes)));
                    let loaded: HashMap<String, Rc<CommitChanges>> = loaded.collect();
                    for (hash, changes) in &loaded {
                        this.cache_changes(hash.clone(), changes.clone());
                    }
                    if this.shown == hashes {
                        this.show_selected_changes(&loaded, cx);
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// The changes browser for the shown commits, from `loaded` or the cache: one commit's own,
    /// several commits' merged (`VcsLogAsyncChangesTreeModel.createChangesState`).
    fn show_selected_changes(&mut self, loaded: &HashMap<String, Rc<CommitChanges>>, cx: &mut Context<Self>) {
        let of_commit = |commit: &Commit| loaded.get(&commit.hash).or_else(|| self.changes_cache.get(&commit.hash)).cloned();
        let commits: Vec<Rc<CommitChanges>> = self.table.read(cx).selected_commits().into_iter().filter_map(of_commit).collect();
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

    fn repository_root(&self, cx: &App) -> PathBuf {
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
    fn cache_changes(&mut self, hash: String, changes: Rc<CommitChanges>) {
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
            if self.log.refs.refs.iter().any(|r| r.kind == kind && r.name == name) {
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
            [(kind, name)] => self.log.refs.refs.iter().find(|r| r.kind == *kind && r.name == *name).map(|r| r.target.clone()),
            [] if head => self.log.refs.head.clone(),
            _ => None,
        };
        self.table.update(cx, |table, cx| {
            if let Some(row) = target.and_then(|hash| table.rows().commits.iter().position(|commit| commit.hash == hash)) {
                table.jump_to_row(row, cx);
            }
        });
    }

    /// Whether the branches show beside the log (`SHOW_GIT_BRANCHES_LOG_PROPERTY`).
    fn shows_branches(&self) -> bool {
        self.properties.is_on(SHOW_BRANCHES)
    }

    /// `HideBranchesAction`, and the button that brings them back. The focus goes on to what can have it.
    fn show_branches(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.properties.turn(SHOW_BRANCHES, shown);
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
        let current = |(kind, name): &(RefKind, String)| {
            *kind == RefKind::LocalBranch && self.log.refs.current_branch.as_deref() == Some(name.as_str())
        };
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
                    .disabled(!new_branch)
                    .on_click(emit("Git.New.Branch.In.Log")),
            )
            .when(!self.log.refs.remotes.is_empty(), |toolbar| {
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
                    .disabled(self.log.refs.remotes.is_empty() || self.fetching)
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
            .button(
                ActionButton::new("ExpandAll", "expui/general/expandAll.svg")
                    .action("ExpandAll", None)
                    .disabled(!has_rows)
                    .on_click(cx.listener(|this, _, _, cx| this.branches_tree.update(cx, |tree, cx| tree.expand_all(cx)))),
            )
            .button(
                ActionButton::new("CollapseAll", "expui/general/collapseAll.svg")
                    .action("CollapseAll", None)
                    .disabled(!has_rows)
                    .on_click(cx.listener(|this, _, _, cx| this.branches_tree.update(cx, |tree, cx| tree.collapse_all(cx)))),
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
        let current = self.log.refs.current_branch.iter().map(|name| (RefKind::LocalBranch, name.clone()));
        let favorites: HashSet<(RefKind, String)> = self
            .log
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
            let mut all: Vec<&str> = self.log.refs.refs.iter().filter(|r| r.kind == kind).map(|r| r.name.as_str()).collect();
            // `BranchesDashboardUtil.getLocalBranches`: the current branch too, even before its
            // first commit makes it a ref.
            if kind == RefKind::LocalBranch
                && let Some(current) = self.log.refs.current_branch.as_deref()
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
                let current = kind == RefKind::LocalBranch && self.log.refs.current_branch.as_deref() == Some(name);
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
            let is_current = |name: &str| kind == RefKind::LocalBranch && self.log.refs.current_branch.as_deref() == Some(name);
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
            let first = tree.roots().is_empty();
            tree.set_roots(roots, cx);
            // `expandTreeOnSearchUpdateComplete`: every node while filtering.
            if first || filtering {
                tree.expand_all(cx);
            }
        });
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
                .filter(|(_, name)| self.log.refs.refs.iter().any(|r| r.name == *name))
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

    fn render_branches(&self, cx: &mut Context<Self>) -> AnyElement {
        // `FilteringSpeedSearch.noHits`: `LightColors.RED`, the theme's `SearchField.errorBackground`.
        let theme = cx.theme();
        let no_hits = theme.color_or("SearchField.errorBackground", if theme.is_dark() { 0x743A3A } else { 0xFFCCCC });
        div()
            .size_full()
            .flex()
            .flex_col()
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
                            .when(self.branch_no_hits, |field| field.background(no_hits)),
                    ),
            )
            .child(under_toolbar(self.branches_tree.clone(), self.branches_tree.read(cx).is_scrolled(), cx.theme()))
            .into_any_element()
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
            .flex_shrink(1. / text_filter_width)
            .flex_basis(px(text_filter_width))
            .min_w(px(least_text_filter))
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
        let mut items_width = 0.;
        for kind in FilterKind::ALL {
            let (width, component) = self.filter_component(kind, window, cx);
            items_width += width;
            toolbar = toolbar.custom(width, component);
        }
        let main_width = toolbar_insets.left + toolbar_insets.right + items_width + jolt_ui::action_toolbar::BUTTON_WIDTH;
        // `VcsLogClassicFilterUi.createGraphComponent`: the graph options, a popup group
        // (`VcsLogGraphOptionsChooserGroup`, `VcsLogIcons.IntelliSort`). The separator and the
        // log toolbar group after it (`Vcs.Log.Toolbar.Internal`) show nothing in a tool window.
        let toolbar = toolbar.button(ActionButton::new("log-graph-options", "new/intelliSort.svg").dropdown(true).unported());

        // `Vcs.Log.Toolbar.RightCorner` (Resume Indexing shows only while indexing is paused).
        let mut corner = ActionToolbar::new("log-corner");
        for entry in jolt_ui::popup_menu::ActionGroups::entries("Vcs.Log.Toolbar.RightCorner", cx) {
            let jolt_ui::popup_menu::MenuEntry::Item(item) = entry else { continue };
            if item.id == "Vcs.Log.ResumeIndexing" {
                continue;
            }
            let jolt_ui::popup_menu::MenuIcon::Path(path) = item.icon.clone() else { continue };
            let id = item.id.clone();
            let works = matches!(id.as_ref(), "Vcs.Log.Refresh" | "Vcs.CherryPick" | PRESENTATION_SETTINGS);
            let button = ActionButton::new(SharedString::from(format!("log-{}", item.id)), path);
            // `VcsCherryPickAction.update`: Git's cherry-picker's title (`GitCherryPicker.getActionTitle`).
            let button = if item.id == "Vcs.CherryPick" {
                button.help(branch_action_tooltip("DvcsBundle", "cherry.pick.action.text", None, cx))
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
                button.on_click(cx.listener(move |this, _, _, cx| match id.as_ref() {
                    // `RefreshLogAction`.
                    "Vcs.Log.Refresh" => this.refresh(cx),
                    "Vcs.CherryPick" => cx.emit(LogRequest::CherryPick),
                    _ => {}
                }))
            });
        }

        let least_toolbar = jolt_ui::action_toolbar::EXPAND_ICON_SIZE + toolbar_insets.left + toolbar_insets.right;
        let corner_width = corner.preferred_width(cx.theme());
        let row = div()
            .flex_none()
            .h(px(search_field::height(cx)))
            .flex()
            .overflow_hidden()
            // `MigLayout`'s "center": each part centered in the row's height, a half pixel rounded
            // down the row.
            .child(text_filter)
            .child(
                div()
                    .mt(px(mig_center(search_field::height(cx), main_height)))
                    .flex_shrink(1. / main_width)
                    .flex_basis(px(main_width))
                    .min_w(px(least_toolbar))
                    .child(toolbar),
            )
            .child(div().flex_1())
            .child(
                div()
                    .mt(px(mig_center(search_field::height(cx), jolt_ui::action_toolbar::height(cx.theme()))))
                    .flex_none()
                    .w(px(corner_width))
                    .child(corner),
            );
        (row.into_any_element(), least_text_filter + least_toolbar + corner_width)
    }

    /// The commits filtered by branches alone (`VisiblePackBuilder` matches no commits), so the
    /// graph is `CollapsedController`'s, whose clicks collapse; other filters make it
    /// `FilteredController`'s, which takes no actions.
    fn collapsible(&self) -> bool {
        self.applied_filter.trim().is_empty()
            && self.filter.set.user.is_none()
            && self.filter.set.date.is_none()
            && self.filter.set.paths.is_none()
    }

    /// `GraphCommitCellController.performMouseClick`: a click on the graph expands the collapse
    /// there (`LINEAR_EXPAND_CASE`: the commits between its ends shown again) or collapses its
    /// linear fragment (`LINEAR_COLLAPSE_CASE` with `getLongFragment`: the commits inside hidden
    /// behind a dotted edge). The selection stays and the table doesn't scroll
    /// (`handleGraphAnswer`).
    fn graph_clicked(&mut self, element: GraphElement, cx: &mut Context<Self>) {
        let table = self.table.read(cx);
        let rows = table.rows();
        if let Some((up, down)) = table.collapse_edge(element) {
            let (up_hash, down_hash) = (rows.commits[up].hash.clone(), rows.commits[down].hash.clone());
            let graph = self.log.graph();
            let (Some(&up), Some(&down)) = (graph.rows.get(up_hash.as_str()), graph.rows.get(down_hash.as_str())) else { return };
            let middle = log_graph::LiteGraph::new(&log_graph::usual_edges(&graph.parents)).middle_nodes(up, down, true);
            for row in middle {
                self.collapsed.hidden.remove(&self.log.commits[row].hash);
            }
            self.collapsed.edges.retain(|(a, b)| *a != up_hash || *b != down_hash);
        } else if let Some((up, down)) = rows.lite_graph.long_fragment_of(element, &table.pinned_rows()) {
            let hidden: HashSet<String> =
                rows.lite_graph.middle_nodes(up, down, true).into_iter().map(|row| rows.commits[row].hash.clone()).collect();
            self.collapsed.edges.retain(|(a, b)| !hidden.contains(a) && !hidden.contains(b));
            self.collapsed.hidden.extend(hidden);
            self.collapsed.edges.push((rows.commits[up].hash.clone(), rows.commits[down].hash.clone()));
        } else {
            return;
        }
        self.show_commits(false, false, cx);
    }

    /// `VcsLogMainGraphTable.updateEmptyText`: "Loading commits…" while the log loads
    /// (`MyProgressListener`); with no commits and no filters, Commit Local Changes and its
    /// shortcut; with no commit matching the filters, `VcsLogFilterUiEx.setCustomEmptyText`'s text
    /// with Reset Filters below it (`appendResetFiltersActionToEmptyText`).
    fn empty_text(view: &Entity<Self>, cx: &App) -> Vec<StatusLine> {
        let this = view.read(cx);
        if this.data.read(cx).loading() {
            return vec![StatusLine::text("Loading commits\u{2026}", cx)];
        }
        if this.has_filters() {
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
        if let Some((chain, index)) = self.preview_chain(cx) {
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
        let (chain, index) = self.preview_chain(cx)?;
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
        let Some(repository) = self.repository(cx) else { return };
        let is_shown = |(kind, change): &(Kind, &LogChange)| {
            tag_of(*kind) == request.tag && ChangeRequest::compared(repository.root(), change).is_same_change(request)
        };
        if let Some((kind, change)) = self.changes_by_kind().find(is_shown) {
            let path = change.as_change().path;
            self.changes_tree.update(cx, |tree, cx| tree.select_shown(|file| file.kind == kind && file.path == path, cx));
        }
    }

    /// The changes that a comparison goes through, each with its node's kind, and the place of the one it starts at: several
    /// selected ones, or all from the selected one on. Without `everywhere` those to a merge's parents are only among them when one
    /// of them is selected (`VcsTreeModelData.getListSelectionOrAll`).
    fn listed_changes(&self, everywhere: bool, cx: &App) -> (Vec<(Kind, &LogChange)>, usize) {
        let (files, index) = self.changes_tree.read(cx).selection_or_all(cx);
        let selected = self.changes_tree.read(cx).selected_files(cx);
        let all = everywhere || selected.len() > 1 || selected.first().is_some_and(|file| !file.kind.expands_by_default());
        let changes: HashMap<(Kind, PathBuf), &LogChange> =
            self.changes_by_kind().map(|(kind, change)| ((kind, change.as_change().path), change)).collect();
        let files = files.into_iter().filter(|file| all || file.kind.expands_by_default());
        (files.filter_map(|file| Some((file.kind, *changes.get(&(file.kind, file.path.clone()))?))).collect(), index)
    }

    /// `VcsLogUtil.getAffectedPaths`: what a comparison of whole commits is limited to.
    pub(crate) fn compared_paths(&self) -> Option<Vec<String>> {
        self.filter.set.paths.clone().filter(|_| self.only_affected)
    }

    /// The changes shown, each with the kind of its node.
    fn changes_by_kind(&self) -> impl Iterator<Item = (Kind, &LogChange)> {
        self.shown_changes.all().map(|(parent, change)| (parent.map_or(Kind::Committed, Kind::ToParent), change))
    }

    /// The chain of a comparison in a tab of its own (`ChangesBrowserBase.showDiff`).
    fn diff_chain(&self, cx: &App) -> Option<(Vec<ChangeRequest>, usize)> {
        let repository = self.repository(cx)?;
        let (changes, index) = self.listed_changes(false, cx);
        let chain: Vec<_> = changes.into_iter().map(|(_, change)| ChangeRequest::compared(repository.root(), change)).collect();
        (!chain.is_empty()).then_some((chain, index))
    }

    /// The chain of the diff preview (`VcsLogDiffPreviewHandler`), which goes through a merge's own changes and those to its
    /// parents.
    fn preview_chain(&self, cx: &App) -> Option<(Vec<ChangeRequest>, usize)> {
        let repository = self.repository(cx)?;
        let (changes, index) = self.listed_changes(true, cx);
        let request =
            |(kind, change): (Kind, &LogChange)| ChangeRequest { tag: tag_of(kind), ..ChangeRequest::compared(repository.root(), change) };
        let chain: Vec<_> = changes.into_iter().map(request).collect();
        (!chain.is_empty()).then_some((chain, index))
    }

    /// The selected changes.
    fn selected_changes(&self, cx: &App) -> Vec<ChangeRequest> {
        let Some(repository) = self.repository(cx) else { return Vec::new() };
        let selected = self.changes_tree.read(cx).selected_files(cx);
        let selected: HashSet<_> = selected.into_iter().map(|file| (file.kind, file.path.clone())).collect();
        let changes = self.changes_by_kind().filter(|(kind, change)| selected.contains(&(*kind, change.as_change().path)));
        changes.map(|(_, change)| ChangeRequest::revisions(repository.root(), change)).collect()
    }

    /// The changes to make a patch of (`VcsDataKeys.CHANGES`): the selected ones, or all. Each file is among them once, where
    /// IntelliJ lists it again for each of a merge's parents.
    fn changes_for_patch(&self, cx: &App) -> Vec<ChangeRequest> {
        let selected = self.selected_changes(cx);
        let Some(repository) = self.repository(cx).filter(|_| selected.is_empty()) else { return selected };
        let mut files = HashSet::new();
        let changes = self.shown_changes.all().filter(|(_, change)| files.insert(change.as_change().path));
        changes.map(|(_, change)| ChangeRequest::revisions(repository.root(), change)).collect()
    }

    /// Those that leave a file (`OpenRepositoryVersionAction.hasValidChanges`).
    fn versions(&self, cx: &App) -> Vec<ChangeRequest> {
        self.selected_changes(cx).into_iter().filter(|request| request.after.is_some()).collect()
    }

    /// The file and the commit whose history `TabbedShowHistoryForRevisionAction` shows (`getFileAndRevision`): those of the one
    /// selected change; of a deleted file, where it was, in the commit selected.
    fn file_and_revision(&self, cx: &App) -> Option<(PathBuf, String)> {
        let [change] = <[_; 1]>::try_from(self.selected_changes(cx)).ok()?;
        let of = |(revision, path)| match revision {
            crate::change_diff::Revision::Commit(hash) => Some((path, hash)),
            _ => None,
        };
        match change.after {
            Some(after) => of(after),
            None => {
                let (path, before) = of(change.before?)?;
                let commits = self.table.read(cx).action_commits();
                Some((path, commits.first().map_or(before, |commit| commit.hash.clone())))
            }
        }
    }

    /// The selected changes' files that are there now (`ChangesUtil.iterateFiles`).
    fn files_to_edit(&self, cx: &App) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for (_, path) in self.selected_changes(cx).into_iter().flat_map(|request| [request.before, request.after]).flatten() {
            if path.is_file() && !files.contains(&path) {
                files.push(path);
            }
        }
        files
    }

    /// The files for actions from elsewhere while the log has the focus (`VIRTUAL_FILE_ARRAY`).
    pub(crate) fn selected_files(&self, window: &Window, cx: &App) -> Vec<PathBuf> {
        use gpui::Focusable as _;
        if self.changes_tree.focus_handle(cx).contains_focused(window, cx) {
            self.files_to_edit(cx)
        } else if self.table.focus_handle(cx).contains_focused(window, cx) {
            self.repository(cx).map(|repository| repository.root().to_owned()).into_iter().collect()
        } else {
            Vec::new()
        }
    }

    /// The chain of `ShowDiffWithLocalAction`, or `ShowDiffBeforeWithLocalAction` (`before`).
    fn chain_with_local(&self, before: bool, cx: &App) -> Option<(Vec<ChangeRequest>, usize)> {
        let root = self.repository(cx)?.root();
        let (changes, index) = self.listed_changes(false, cx);
        let compared: Vec<_> = changes.into_iter().map(|(_, change)| ChangeRequest::revisions(root, change).with_local(before)).collect();
        // `ListSelection.map`.
        let index = compared[..index].iter().flatten().count();
        let chain: Vec<_> = compared.into_iter().flatten().collect();
        (!chain.is_empty()).then(|| (chain, index))
    }

    /// Which of the changes' actions can run.
    pub(crate) fn can_perform_on_changes(&self, id: &str, cx: &App) -> bool {
        match id {
            "Diff.ShowDiff" => self.can_show_diff(cx),
            "Vcs.OpenRepositoryVersion" => !self.versions(cx).is_empty(),
            "Vcs.EditSource" => !self.files_to_edit(cx).is_empty(),
            "Vcs.ShowHistoryForRevision" => self.file_and_revision(cx).is_some(),
            "Vcs.ShowDiffWithLocal" => self.chain_with_local(false, cx).is_some(),
            "Vcs.ShowDiffWithLocal.Before" => self.chain_with_local(true, cx).is_some(),
            context_menus::CREATE_PATCH | context_menus::COPY_AS_PATCH => self.shown_changes.all().next().is_some(),
            "Vcs.RevertSelectedChanges" | "Vcs.ApplySelectedChanges" | "Vcs.GetVersion" => !self.selected_changes(cx).is_empty(),
            _ => false,
        }
    }

    /// Whether Show Diff has something to show (`ChangesBrowserBase.canShowDiff`).
    pub(crate) fn can_show_diff(&self, cx: &App) -> bool {
        !self.listed_changes(false, cx).0.is_empty()
    }

    /// An action of the changes browser, from its popup menu or the keyboard.
    pub(crate) fn perform_on_changes(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            "Diff.ShowDiff" => self.show_diff(cx),
            "Diff.ShowStandaloneDiff" => {
                if let Some((chain, index)) = self.diff_chain(cx) {
                    cx.emit(LogRequest::StandaloneDiff(chain, index));
                }
            }
            "Vcs.ShowDiffWithLocal" | "Vcs.ShowDiffWithLocal.Before" => {
                if let Some((chain, index)) = self.chain_with_local(id == "Vcs.ShowDiffWithLocal.Before", cx) {
                    cx.emit(LogRequest::StandaloneDiff(chain, index));
                }
            }
            id if id == LogOption::ChangesToParents.action() => LogOption::ChangesToParents.toggle(cx),
            "Vcs.EditSource" | "EditSource" => cx.emit(LogRequest::EditFiles(self.files_to_edit(cx))),
            context_menus::CREATE_PATCH | context_menus::COPY_AS_PATCH => {
                cx.emit(LogRequest::CreatePatch { changes: self.changes_for_patch(cx), copies: id == context_menus::COPY_AS_PATCH })
            }
            "Vcs.OpenRepositoryVersion" => cx.emit(LogRequest::OpenVersions(self.versions(cx))),
            "Vcs.RevertSelectedChanges" | "Vcs.ApplySelectedChanges" => {
                cx.emit(LogRequest::ApplyChanges { changes: self.selected_changes(cx), reverse: id == "Vcs.RevertSelectedChanges" })
            }
            "Vcs.GetVersion" => cx.emit(LogRequest::GetVersions(self.selected_changes(cx))),
            "Vcs.ShowHistoryForRevision" => {
                if let Some((path, hash)) = self.file_and_revision(cx) {
                    cx.emit(LogRequest::ShowHistory(path, hash));
                }
            }
            _ => log::info!("action {id} is not ported yet"),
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
        let toolbar = ActionToolbar::new("log-changes-toolbar")
            .height(36.)
            .button(
                ActionButton::new("log-diff", "expui/vcs/diff.svg")
                    .action("Diff.ShowDiff", None)
                    .disabled(!self.can_show_diff(cx))
                    .on_click(cx.listener(|this, _, _, cx| this.show_diff(cx))),
            )
            .button(
                ActionButton::new("log-revert", "expui/vcs/revert.svg")
                    .action("Vcs.RevertSelectedChanges", None)
                    .disabled(!change_selected)
                    .on_click(cx.listener(|this, _, _, cx| this.perform_on_changes("Vcs.RevertSelectedChanges", cx))),
            )
            // `TabbedShowHistoryForRevisionAction` shows only with a VCS for the browser: that of the
            // shown changes' roots (`VcsLogChangesTreeComponents.getSelectedVcs`), so once a commit's
            // changes are in.
            .when(self.read_changes.is_some(), |toolbar| {
                toolbar.button(
                    ActionButton::new("log-history", "expui/general/history.svg")
                        .action("Vcs.ShowHistoryForRevision", None)
                        .disabled(self.file_and_revision(cx).is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.perform_on_changes("Vcs.ShowHistoryForRevision", cx))),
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
        let browser = div().size_full().flex().flex_col().child(toolbar).child(under_toolbar(changes, is_scrolled, cx.theme()));
        // `ShowDetailsAction` off: the changes take the details' place too.
        if !self.show_details {
            return browser.into_any_element();
        }
        let least = log_layout::least_with_toolbar(jolt_ui::action_toolbar::height(cx.theme()));
        log_layout::with_details("log-details-splitter", browser, least, &self.details).into_any_element()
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
        let strip = self.render_strip(cx);
        let branches = self.shows_branches().then(|| self.render_branches(cx));
        let (filters, least_log) = self.render_filters(window, cx);
        let details = self.render_details(cx);
        // The strip, then the branches (their panel's own line at the left, `SideBorder.LEFT`)
        // split from the log, whose table is split from the details.
        let panel = |branches| {
            let line = div().flex_none().w(px(1.)).h_full().bg(divider);
            div().size_full().flex().child(line).child(div().flex_1().min_w_0().child(branches))
        };
        let log = div().size_full().flex().flex_col().child(filters).child(self.table.clone());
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
        div().size_full().flex().child(strip).child(content).children(self.balloons.render(&cx.entity(), window, cx)).into_any_element()
    }
}

/// A commit's file icon: the file's own, or by its name when it is gone (`VcsUtil.getIcon`).
pub(crate) fn commit_file_icon(path: &Path) -> &'static str {
    if path.is_file() {
        return crate::project_view::file_icon_for(path);
    }
    crate::project_view::file_icon(&path.file_name().unwrap_or_default().to_string_lossy())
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

    #[gpui::test]
    fn a_merge_shows_its_own_changes_and_those_to_its_parents(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("jolt-log-merge-{}", std::process::id()));
        let (repository, hash, _) = log_changes::tests::merge(&dir);
        let root = repository.root().to_path_buf();
        jolt_settings::ProjectProperties::keep_in_memory(&root);
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let view = cx.new(|cx| GitLogView::new(root, cx));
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
                [view.preview_chain(cx), view.diff_chain(cx)].map(|chain| chain.map(|(chain, at)| (chain.len(), at)))
            })
        };
        assert_eq!(sizes(cx), [Some((17, 0)), Some((5, 0))]);
        let shown = view.read_with(cx, |view, cx| view.preview_chain(cx).unwrap().0[6].clone());
        assert_eq!((shown.path(), shown.tag), (Some(repository.root().join("both").as_path()), 1));
        view.update(cx, |view, cx| view.select_shown(&shown, cx));
        assert_eq!(sizes(cx), [Some((17, 6)), Some((17, 6))]);
        let selected = |cx: &mut TestAppContext| view.read_with(cx, |view, cx| view.selected_changes(cx));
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
        let dir = tempfile::tempdir().unwrap();
        let (repository, hash, _) = log_changes::tests::merge(dir.path());
        let root = repository.root().to_path_buf();
        jolt_settings::ProjectProperties::keep_in_memory(&root);
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let (view, mut cx) = cx.add_window_view(|_, cx| GitLogView::new(root.clone(), cx));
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
            let path =
                view.read_with(cx, |view, cx| view.preview.read(cx).asked().and_then(|request| request.path().map(Path::to_path_buf)));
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
        let parent = view.read_with(cx, |view, cx| view.table.read(cx).selected_commits()[0].parents[0].clone());
        show(&parent, cx);
        assert!(shown(cx).is_some());
        assert_eq!(view.read_with(cx, |view, cx| view.selected_changes(cx).len()), 0);

        cx.update(|_, cx| LogOption::DiffPreview.set(false, cx));
        assert_eq!(shown(cx), None);
    }

    #[gpui::test]
    fn the_previews_place_is_an_option_while_it_shows(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        jolt_settings::ProjectProperties::keep_in_memory(dir.path());
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let view = cx.new(|cx| GitLogView::new(dir.path().to_path_buf(), cx));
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
