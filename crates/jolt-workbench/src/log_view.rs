// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/MainFrame.java
// - plugins/git4idea/backend/src/ui/branch/dashboard/BranchesTreeModel.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/committed/EditSourceFromChangesBrowserAction.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/ShowDiffWithLocalAction.java

//! The Git tool window's Log tab (`MainFrame`): the branches at the left, the commits with their
//! graph in the middle, and the selected commit's changes and details at the right.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::Local;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement, Pixels, Render, SharedString,
    Styled, Window, div, px,
};
use jolt_git::{Commit, RefKind, Repository};
use jolt_ui::current_theme::{tree, window as window_theme};
use jolt_ui::icons::{general, nodes};
use jolt_ui::search_field::{self, SearchFieldWithExtension};
use jolt_ui::splitter::Splitter;
use jolt_ui::{ActionButton, ActiveTheme};

use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::colored_text::ColoredCell;
use jolt_ui::tree::{CellState, Tree, TreeLayout, TreeNode, TreeRow};

use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, TreeKind, toggle_entry, with_more_view_options};
use crate::commit_details_list::CommitDetailsList;
use crate::commit_table::cells::LogColumn;
use crate::commit_table::{CommitRows, CommitTable, CommitTableEvent};
use crate::log_changes::{self, LogChange};
use crate::log_data::{Collapsed, LogData, LogDataEvent, WholeLog};
use crate::log_filters;
use crate::log_graph::{self, GraphElement};
use crate::stage_tree::{self, Place};
use jolt_settings::ProjectProperties;
use jolt_ui::status_text::StatusLine;

/// Where the project keeps whether the commit details show (`CommonUiProperties.SHOW_DETAILS`).
const SHOW_DETAILS: &str = "Vcs.Log.SHOW_DETAILS";
/// How many commits' changes stay loaded.
const CHANGES_CACHE_SIZE: usize = 1000;
/// The splitters' default proportions: the branches beside the log
/// (`BranchesInGitLogUiFactoryProvider`, "vcs.branch.view.splitter.proportion"), the table beside
/// the details and the changes over the commit details (`MainFrame`, `CHANGES_SPLITTER_PROPORTION`
/// and `DETAILS_SPLITTER_PROPORTION`).
const BRANCHES_PROPORTION: f32 = 0.3;
const CHANGES_PROPORTION: f32 = 0.7;
const DETAILS_PROPORTION: f32 = 0.7;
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

/// The log's filters, in the toolbar's order (`VcsLogClassicFilterUi.createActionGroup`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FilterKind {
    Branch,
    User,
    Date,
    Paths,
}

impl FilterKind {
    const ALL: [Self; 4] = [Self::Branch, Self::User, Self::Date, Self::Paths];

    /// VcsLogBundle `vcs.log.branch.filter.label`, `user`, `date` and `vcs.log.filter.popup.paths`.
    fn name(self) -> &'static str {
        match self {
            Self::Branch => "Branch",
            Self::User => "User",
            Self::Date => "Date",
            Self::Paths => "Paths",
        }
    }
}

/// The key context of the filters' popups, where the keymap's Delete clears their filter
/// (`VcsLogPopupComponent.showPopupMenu`'s `registerCustomShortcutSet`).
pub const FILTER_POPUP_KEY_CONTEXT: &str = "GitLogFilterPopup";
/// `VcsLogClassicFilterUi.VCS_LOG_TEXT_FILTER_HISTORY`.
const TEXT_HISTORY_KEY: &str = "Vcs.Log.Text.Filter.History";
/// The actions bound there.
pub const FILTER_POPUP_ACTIONS: [&str; 1] = ["$Delete"];
/// `UserLogSpeedSearchPopup` and `BranchLogSpeedSearchPopup`'s least widths.
const USER_POPUP_MIN_WIDTH: f32 = 200.;
const BRANCH_POPUP_MIN_WIDTH: f32 = 250.;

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
    /// A right click in the changes browser, on a file or folder (`selected`) or below them.
    ChangesMenu {
        selected: bool,
        position: gpui::Point<Pixels>,
    },
    /// `ShowStandaloneDiffAction` in the changes browser: a tab of its own.
    StandaloneDiff(Vec<crate::change_diff::ChangeRequest>, usize),
    /// `OpenRepositoryVersionAction`: files as commits have them.
    OpenVersions(Vec<crate::change_diff::ChangeRequest>),
    /// Files to edit.
    EditFiles(Vec<PathBuf>),
    /// The filters changed, and with them the log's tab name (`onDisplayNameChange`).
    DisplayNameChanged,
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
    /// Whether the selected commits' changes are read.
    changes_read: bool,
    /// The selected commits' changes (`VcsLogUtil.collectChanges`), for their comparisons.
    commit_changes: Vec<LogChange>,
    /// Whether the commit details show below the changes (`CommonUiProperties.SHOW_DETAILS`).
    show_details: bool,
    /// The changes of commits loaded so far, by hash.
    changes_cache: HashMap<String, Vec<jolt_git::Change>>,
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
    /// The branches tree (`BranchesTreeComponent`), each node's icon and text.
    branches_tree: Entity<Tree<String>>,
    branch_cells: HashMap<String, (Option<&'static str>, String)>,
    /// The selected commit's changes (`VcsLogChangesBrowser`'s tree).
    changes_tree: Entity<ChangesTree>,
    /// The filters the table's columns were measured for.
    measured_filters: Option<MeasuredFilters>,
    /// The Branch, User and Date filters (`VcsLogClassicFilterUi`'s models), the values filtered
    /// by lately, and the filter popup showing.
    filters: log_filters::Filters,
    recent_filters: log_filters::Recent,
    filter_popup: Option<jolt_ui::list_popup::PopupChain>,
    /// The commits touching the Paths filter's paths, as Git found them for those paths; read
    /// again for new paths and after the log is read again.
    path_commits: Option<(Vec<String>, HashSet<String>)>,
    /// A fetch runs, which disables Fetch (`GitFetch.update`).
    fetching: bool,
}

impl gpui::EventEmitter<crate::commit_view::ShowDiff> for GitLogView {}
impl gpui::EventEmitter<crate::commit_view::PreviewChange> for GitLogView {}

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
            CommitTable::new(vec![LogColumn::Commit, LogColumn::Author, LogColumn::Date], empty_text, cx)
        });
        cx.subscribe(&table, |this: &mut Self, _, event: &CommitTableEvent, cx| match event {
            CommitTableEvent::SelectionChanged => this.selection_changed(cx),
            CommitTableEvent::ContextMenu(position) => cx.emit(LogRequest::ContextMenu(*position)),
            CommitTableEvent::GraphClicked(element) => this.graph_clicked(*element, cx),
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
            actions: &["Diff.ShowDiff", "Diff.ShowStandaloneDiff", "EditSource"],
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
        cx.subscribe(&changes_tree, |this: &mut Self, tree, event: &ChangesTreeEvent, cx| match event {
            ChangesTreeEvent::ContextMenu(position) => {
                let selected = tree.read(cx).tree().read(cx).selected().is_some();
                cx.emit(LogRequest::ChangesMenu { selected, position: *position });
            }
            ChangesTreeEvent::Open => this.show_diff(cx),
            ChangesTreeEvent::Perform(id) => this.perform_on_changes(id, cx),
            // The toolbar's actions follow the selection, too.
            ChangesTreeEvent::SelectionChanged { .. } => {
                this.update_preview(cx);
                cx.notify();
            }
            _ => {}
        })
        .detach();
        let show_details = ProjectProperties::get(&root, SHOW_DETAILS).and_then(|value| value.as_bool()).unwrap_or(true);
        let text_filter = cx.new(jolt_ui::text_field::TextField::new);
        let text_history = jolt_settings::search_history(&text_filter, TEXT_HISTORY_KEY, cx);
        // `TextFilterField.onFocusLost` only applies the filter.
        text_history.update(cx, |history, _| history.remember_on_blur(false));
        let mut view = Self {
            project_root: root,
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
            measured_filters: None,
            filters: Default::default(),
            recent_filters: Default::default(),
            filter_popup: None,
            path_commits: None,
            fetching: false,
            changes_read: false,
            commit_changes: Vec::new(),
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
            details: cx.new(CommitDetailsList::new),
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

    /// The local branches at a commit that can be checked out (`GitCheckoutActionGroup`).
    pub(crate) fn checkout_branches(&self, hash: &str) -> Vec<String> {
        self.log.refs.checkout_branches(hash)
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
        match &self.log.refs.current_branch {
            Some(branch) if !table.rows().on_current_branch.contains(&row) => Some(format!("Rebase '{branch}' onto Selected Commit")),
            Some(_) => None,
            // `getCurrentBranchTruncatedPresentation` in the detached state: the revision.
            None => {
                self.log.refs.head.as_ref().map(|head| format!("Rebase '{}' onto Selected Commit", crate::change_diff::short_hash(head)))
            }
        }
    }

    /// The filter over the loaded commits (`log_filter::filter` with the applied text and the
    /// regular expression and match case options); the selection follows its commits while the
    /// filter keeps them.
    fn apply_filters(&mut self, cx: &mut Context<Self>) {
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
        if let Some(paths) = self.filters.paths.clone()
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
        let filters = (text.is_some() || !self.filters.is_empty()).then(|| (text, self.filters.clone()));
        if filters != self.measured_filters {
            self.measured_filters = filters;
            self.table.update(cx, |table, _| table.measure_columns_again());
        }
        let filtered_by_me = self.filters.user.as_ref().is_some_and(|values| values.iter().all(|value| value == log_filters::ME));
        let rows = CommitRows {
            highlight,
            bold_users: if filtered_by_me { HashSet::new() } else { self.data.read(cx).bold_users() },
            ..self.log.visible_rows(commits, self.collapsible().then_some(&self.collapsed))
        };
        self.table.update(cx, |table, cx| table.set_rows(rows, permanent_changed, scroll, cx));
        cx.emit(LogRequest::DisplayNameChanged);
        cx.notify();
    }

    /// The commits the Branch, User and Date filters leave of `commits` (`VisiblePackBuilder`):
    /// those the matching branches reach (`getMatchingHeads`, with the revision and range
    /// filters), by the users and in the dates set.
    fn filter_by_others(&self, commits: Vec<Commit>, cx: &App) -> Vec<Commit> {
        if self.filters.is_empty() {
            return commits;
        }
        let reachable: Option<HashSet<String>> = self.filters.branch.as_ref().map(|values| {
            let rows = self.log.rows();
            let parents = self.log.parents(&rows);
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
            let mut visible = log_filters::reachable(&parents, heads);
            // `VcsLogRangeFilter`: what the range's end reaches and its start doesn't.
            for (from, to) in &filter.ranges {
                let to = log_filters::reachable(&parents, resolve(to));
                let from = log_filters::reachable(&parents, resolve(from));
                for row in 0..visible.len() {
                    visible[row] |= to[row] && !from[row];
                }
            }
            self.log.commits.iter().zip(visible).filter(|(_, visible)| *visible).map(|(commit, _)| commit.hash.clone()).collect()
        });
        let users = self.filters.user.as_ref().map(|values| {
            let current = self.data.read(cx).me().map(|(name, email)| log_filters::User::new(name, email));
            (values, log_filters::UserResolver::new(&log_filters::all_users(&self.log.commits), current))
        });
        commits
            .into_iter()
            .filter(|commit| {
                reachable.as_ref().is_none_or(|reachable| reachable.contains(&commit.hash))
                    && users.as_ref().is_none_or(|(values, resolver)| resolver.matches(values, commit))
                    && self.filters.date.is_none_or(|date| date.matches(commit))
                    && (self.filters.paths.is_none()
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
                if this.filters.paths.as_ref() == Some(&paths) {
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
        !self.applied_filter.trim().is_empty() || !self.filters.is_empty()
    }

    /// `VcsLogFilterUiEx.clearFilters`, the empty table's Reset Filters: no filter, the text
    /// filter's field emptied (`addSetFilterListener`).
    fn clear_filters(&mut self, cx: &mut Context<Self>) {
        self.text_filter.update(cx, |field, cx| field.set_text("", cx));
        self.applied_filter.clear();
        self.filters = Default::default();
        self.apply_filters(cx);
    }

    /// A filter component's text (`FilterPopupComponent.getCurrentText`), when it is set.
    fn filter_value(&self, kind: FilterKind) -> Option<String> {
        match kind {
            FilterKind::Branch => self.filters.branch.as_ref().map(|values| log_filters::values_text(&log_filters::branch_values(values))),
            FilterKind::User => self.filters.user.as_ref().map(|values| log_filters::values_text(&log_filters::localized_users(values))),
            FilterKind::Date => self.filters.date.map(|date| date.text()),
            FilterKind::Paths => self.filters.paths.as_ref().map(|paths| log_filters::paths_text(paths)),
        }
    }

    /// `FilterPopupComponent.getToolTip`.
    fn filter_tooltip(&self, kind: FilterKind, cx: &App) -> Option<SharedString> {
        let text = match kind {
            FilterKind::Branch => log_filters::branch_values(self.filters.branch.as_ref()?).join(", "),
            FilterKind::User => log_filters::localized_users(self.filters.user.as_ref()?).join(", "),
            FilterKind::Date => return None,
            FilterKind::Paths => {
                let title = crate::main_menu::message("messages.VcsLogBundle", "vcs.log.filter.tooltip.folders", &[], cx);
                log_filters::paths_tooltip(&title, self.filters.paths.as_ref()?)
            }
        };
        Some(text.into())
    }

    /// `FilterPopupComponent.createResetAction`: the filter cleared.
    fn reset_filter(&mut self, kind: FilterKind, cx: &mut Context<Self>) {
        match kind {
            FilterKind::Branch => self.filters.branch = None,
            FilterKind::User => self.filters.user = None,
            FilterKind::Date => self.filters.date = None,
            FilterKind::Paths => self.filters.paths = None,
        }
        self.apply_filters(cx);
    }

    /// `PredefinedValueAction.actionPerformed`: the filter set to the values, remembered among
    /// the recent ones when the action does.
    fn set_filter_values(&mut self, kind: FilterKind, values: Vec<String>, add_to_recent: bool, cx: &mut Context<Self>) {
        match kind {
            FilterKind::Branch => self.filters.branch = Some(values.clone()),
            FilterKind::User => self.filters.user = Some(values.clone()),
            FilterKind::Paths => self.filters.paths = Some(values.clone()),
            FilterKind::Date => return,
        }
        if add_to_recent {
            self.recent_filters.add(kind.name(), values);
        }
        self.apply_filters(cx);
    }

    /// `SelectPathsInTreeAction.actionPerformed`: the repository's tree with the filter's paths
    /// checked; OK sets the filter to the checked ones and remembers them (`setStructureFilter`).
    fn show_structure_chooser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repository(cx).map(|repository| repository.root().to_owned()) else { return };
        let initial = self.filters.paths.clone().unwrap_or_default();
        let view = cx.entity().downgrade();
        crate::structure_chooser::show(&root, initial, window, cx, move |values, cx| {
            view.update(cx, |this, cx| this.set_filter_values(FilterKind::Paths, values, true, cx)).ok();
        });
    }

    /// `SelectMultipleValuesAction.actionPerformed`: the filter's values, one a line, in a
    /// `MultilinePopupBuilder` popup under the component; finished, the values typed set the
    /// filter (and are remembered), or clear it when there are none.
    fn show_select_popup(&mut self, kind: FilterKind, origin: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let values = match kind {
            FilterKind::Branch => self.filters.branch.as_ref().map(|values| log_filters::branch_values(values)),
            FilterKind::User => self.filters.user.as_ref().map(|values| log_filters::localized_users(values)),
            // `EditPathsAction`: the paths in order, one a line (`path2Text`).
            FilterKind::Paths => self.filters.paths.clone().map(|mut paths| {
                paths.sort_by(|a, b| log_filters::plain_path(a).cmp(log_filters::plain_path(b)));
                paths
            }),
            FilterKind::Date => {
                let (after, before) = self.filters.date.map_or((None, None), |date| (date.after, date.before));
                let view = cx.entity().downgrade();
                crate::date_filter_dialog::show(after, before, window, cx, move |after, before, cx| {
                    view.update(cx, |this, cx| {
                        this.filters.date = Some(log_filters::DateFilter { after, before });
                        this.apply_filters(cx);
                    })
                    .ok();
                });
                return;
            }
        };
        let separators: &'static [char] = if kind == FilterKind::Paths { &['\n'] } else { crate::multiline_popup::SEPARATORS };
        let root = self.repository(cx).map(|repository| repository.root().to_owned());
        // `getAllValues`.
        let completed = match kind {
            FilterKind::Branch => {
                let names = log_filters::branch_names(&self.log.refs.refs).into_iter().collect();
                Some(crate::multiline_popup::completion(names, Some(log_filters::typed_branch)))
            }
            FilterKind::User => {
                let users = log_filters::user_names(&log_filters::all_users(&self.log.commits));
                let names = std::iter::once(log_filters::ME_TEXT.to_owned()).chain(users).collect();
                Some(crate::multiline_popup::completion(names, None))
            }
            _ => None,
        };
        let view = cx.entity().downgrade();
        crate::multiline_popup::MultilinePopup::open(
            values.unwrap_or_default().join("\n"),
            separators,
            completed,
            origin,
            window,
            move |values, cx| {
                let Some(values) = values else { return };
                view.update(cx, |this, cx| {
                    // `parseLocalizedValues`: "me" is the current user.
                    let values: Vec<String> = match kind {
                        FilterKind::User => values
                            .into_iter()
                            .map(|value| if value == log_filters::ME_TEXT { log_filters::ME.to_owned() } else { value })
                            .collect(),
                        // `text2Path`: relative to the root, a folder when it ends with a slash or
                        // is one.
                        FilterKind::Paths => values.into_iter().map(|value| structure_path(&value, root.as_deref())).collect(),
                        _ => values,
                    };
                    if values.is_empty() {
                        this.reset_filter(kind, cx);
                    } else {
                        this.set_filter_values(kind, values, true, cx);
                    }
                })
                .ok();
            },
            cx,
        );
    }

    /// `VcsLogPopupComponent.showPopupMenu`: the filter's actions in a list popup under its
    /// component (`showUnderneathOf`), with the reset shortcut advertised at its bottom and
    /// bound in it.
    fn show_filter_popup(&mut self, kind: FilterKind, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListPopupEvent, ListStyle, PopupChain, SearchShow};
        if let Some(popup) = self.filter_popup.take() {
            popup.close(cx);
        }
        // Each level's actions, by their ids.
        let mut steps: Vec<(SharedString, FilterChoice)> = Vec::new();
        // `SelectMultipleValuesAction` (Branch, User), the Date's period dialog and the Paths'
        // `EditPathsAction`; the last two aren't ported.
        let select = ListItem::new("select", "Select\u{2026}");
        let mut entries = vec![ListEntry::Item(select)];
        steps.push(("select".into(), FilterChoice::Select));
        let min_width = match kind {
            FilterKind::Branch => {
                let actions = log_filters::branch_actions(&self.log.refs.refs, self.recent_filters.get(kind.name()), |kind, name| {
                    crate::branches_popup::is_favorite(kind, name, cx)
                });
                entries.extend(branch_entries(&actions, "b", &mut steps));
                // `BranchLogSpeedSearchPopup.createSpeedSearchActionGroup`: while searching, each
                // submenu's branches under its name instead of the submenu.
                for (index, action) in actions.iter().enumerate() {
                    if let log_filters::BranchAction::Group { text, actions } = action {
                        entries.push(ListEntry::Header(text.clone().into()));
                        let mut flat = Vec::new();
                        let items = branch_entries(actions, &format!("b{index}."), &mut flat);
                        entries.extend(items.into_iter().map(|entry| match entry {
                            ListEntry::Item(item) => ListEntry::Item(item.search(SearchShow::OnlyWhileSearching)),
                            entry => entry,
                        }));
                    }
                }
                BRANCH_POPUP_MIN_WIDTH
            }
            FilterKind::User => {
                // `UserFilterPopupComponent.createActionGroup`: me, when the current user is known,
                // then the recent values.
                // While searching (`UserLogSpeedSearchPopup.shouldBeShowing`), single values show
                // only from the searchable group.
                if self.data.read(cx).me().is_some() {
                    entries.push(ListEntry::Item(ListItem::new("me", log_filters::ME_TEXT).search(SearchShow::NotWhileSearching)));
                    steps.push(("me".into(), FilterChoice::Values(vec![log_filters::ME.to_owned()], true)));
                }
                entries.extend(recent_entries(self.recent_filters.get(kind.name()), &mut steps, |values| {
                    log_filters::action_name(&log_filters::localized_users(values))
                }));
                // `createSpeedSearchActionGroup`: me, then every user, shown only while searching.
                entries.push(ListEntry::Item(ListItem::new("me", log_filters::ME_TEXT).search(SearchShow::OnlyWhileSearching)));
                entries.push(ListEntry::Separator);
                for (index, user) in log_filters::user_names(&log_filters::all_users(&self.log.commits)).into_iter().enumerate() {
                    let id = SharedString::from(format!("u{index}"));
                    entries.push(ListEntry::Item(ListItem::new(id.clone(), user.clone()).search(SearchShow::OnlyWhileSearching)));
                    steps.push((id, FilterChoice::Values(vec![user], true)));
                }
                USER_POPUP_MIN_WIDTH
            }
            FilterKind::Date => {
                for (index, (text, after)) in log_filters::date_presets(Local::now()).into_iter().enumerate() {
                    let id = SharedString::from(format!("d{index}"));
                    entries.push(ListEntry::Item(ListItem::new(id.clone(), text)));
                    steps.push((id, FilterChoice::Date(log_filters::DateFilter { after: Some(after), before: None })));
                }
                0.
            }
            FilterKind::Paths => {
                // `StructureFilterPopupComponent.createActionGroup`: Select, Select in Tree, then
                // the recent paths (`SelectFromHistoryAction`), the current one checked.
                entries.push(ListEntry::Item(ListItem::new("tree", "Select in Tree\u{2026}")));
                steps.push(("tree".into(), FilterChoice::SelectInTree));
                let recent = self.recent_filters.get(kind.name());
                if !recent.is_empty() {
                    entries.push(ListEntry::Header("Recent".into()));
                }
                for (index, paths) in recent.iter().enumerate() {
                    let id = SharedString::from(format!("p{index}"));
                    let mut item = ListItem::new(id.clone(), log_filters::paths_text(paths));
                    if self.filters.paths.as_ref() == Some(paths) {
                        item = item.icon("expui/actions/checked.svg");
                    }
                    entries.push(ListEntry::Item(item));
                    steps.push((id, FilterChoice::Values(paths.clone(), true)));
                }
                0.
            }
        };
        let steps = std::rc::Rc::new(steps);
        let shortcut = jolt_ui::popup_menu::ActionShortcuts::text("$Delete", cx).unwrap_or_default();
        // The Branch filter's renderer (`PopupListElementRendererWithIcon`): the icon, its gap
        // (`ActionsList.icon.gap`) and a text label with a border of 1.
        let colored_renderer = (kind == FilterKind::Branch).then(|| jolt_ui::list_popup::ColoredRenderer {
            icon_gap: cx.theme().int("ActionsList.icon.gap", 6) as f32,
            column_gap: 0.,
            icon_when_any: true,
        });
        // `SelectFromHistoryAction`: its check (`AllIcons.Actions.Checked`, 16 in the New UI) in a
        // slot of `CHECKBOX_ICON_SIZE` (15).
        let sized_icons = (kind == FilterKind::Paths).then_some((15., 16.));
        let style =
            ListStyle { min_width, key_context: Some(FILTER_POPUP_KEY_CONTEXT), colored_renderer, sized_icons, ..Default::default() };
        let view = cx.entity().downgrade();
        let reset_view = view.clone();
        let make_popup = {
            let reset_view = reset_view.clone();
            let steps = steps.clone();
            // The root has the least width and the ad; its steps neither.
            move |entries: Vec<ListEntry>, root: bool, cx: &mut App| {
                let reset_view = reset_view.clone();
                let steps = steps.clone();
                let style = if root { style } else { ListStyle { min_width: 0., ..style } };
                let ad = root.then(|| format!("Press {shortcut} to clear the filter"));
                cx.new(|cx| {
                    let popup = ListPopup::new(None, entries, cx).with_style(style);
                    // `FlatSpeedSearchPopup`: typing filters the Branch and User popups.
                    let popup = if matches!(kind, FilterKind::Branch | FilterKind::User) { popup.with_speed_search() } else { popup };
                    let popup = match ad {
                        Some(ad) => popup.with_ad_text(ad),
                        None => popup,
                    };
                    popup
                        // `resetFilter` and `cancel`.
                        .with_on_action(move |id, cx| {
                            if id != "$Delete" {
                                return false;
                            }
                            reset_view
                                .update(cx, |this, cx| {
                                    if let Some(popup) = this.filter_popup.take() {
                                        popup.close(cx);
                                    }
                                    this.reset_filter(kind, cx);
                                })
                                .ok();
                            true
                        })
                        // `MyBranchLogSpeedSearchPopup.handleSelect`: a branch's star toggles its
                        // favorite, the popup staying open.
                        .with_on_icon_click(move |id, cx| {
                            let Some((_, FilterChoice::Branch { kind: Some(ref_kind), name, .. })) =
                                steps.iter().find(|(step, _)| step == id)
                            else {
                                return None;
                            };
                            crate::branches_popup::toggle_favorite(*ref_kind, name, cx);
                            Some(branch_icons(crate::branches_popup::is_favorite(*ref_kind, name, cx)))
                        })
                })
            }
        };
        let popup = make_popup(entries, true, cx);
        // `AbstractPopup.calcHorizontalAlignment`: the popup's content lined up with the
        // component's (its insets, less the popup's selection insets).
        let component_left = jolt_ui::filter_component::BORDER_SIZE + 2.;
        let origin = window.bounds().origin + jolt_ui::popup_window::underneath(bounds, component_left, cx);
        let main_window = window.window_handle();
        let chain = PopupChain::open(
            popup,
            origin,
            window,
            move |chain, level, event, cx| {
                let ListPopupEvent::Chosen(id) = event else { return };
                let Some((_, choice)) = steps.iter().find(|(step, _)| step == id) else { return };
                match choice {
                    FilterChoice::Group(entries) => {
                        let popup = make_popup(entries.clone(), false, cx);
                        chain.open_step(level, popup, cx);
                    }
                    FilterChoice::SelectInTree => {
                        chain.close(cx);
                        let view = view.clone();
                        cx.defer(move |cx| {
                            main_window
                                .update(cx, |_, window, cx| {
                                    view.update(cx, |this, cx| this.show_structure_chooser(window, cx)).ok();
                                })
                                .ok();
                        });
                    }
                    FilterChoice::Select => {
                        chain.close(cx);
                        // Once the list's windows are gone, so that the frame's activation as they
                        // close doesn't count as a click outside the new popup.
                        let view = view.clone();
                        cx.defer(move |cx| {
                            main_window
                                .update(cx, |_, window, cx| {
                                    view.update(cx, |this, cx| this.show_select_popup(kind, origin, window, cx)).ok();
                                })
                                .ok();
                        });
                    }
                    choice => {
                        chain.close(cx);
                        let choice = choice.clone();
                        view.update(cx, |this, cx| match choice {
                            FilterChoice::Values(values, add_to_recent) => this.set_filter_values(kind, values, add_to_recent, cx),
                            FilterChoice::Branch { values, .. } => this.set_filter_values(kind, values, true, cx),
                            FilterChoice::Date(date) => {
                                this.filters.date = Some(date);
                                this.apply_filters(cx);
                            }
                            FilterChoice::Group(_) | FilterChoice::Select | FilterChoice::SelectInTree => {}
                        })
                        .ok();
                    }
                }
            },
            |_| {},
            cx,
        );
        self.filter_popup = Some(chain);
    }

    /// The log's tab name (`VcsLogTabsUtil.generateDisplayName`): VcsLogBundle `vcs.log.tab.name`,
    /// then the filters' presentation after a colon (`ContentUtilEx.getFullName`), shortened to 150
    /// characters. The text filter shows quoted (`VcsLogTextFilter.getDisplayText`); when its text
    /// is hashes, the hash filter's short hashes show instead (`getPresentation`).
    pub(crate) fn display_name(&self) -> String {
        const TAB_NAME: &str = "Log";
        let text = &self.applied_filter;
        let has_text = !text.trim().is_empty();
        if !has_text && self.filters.is_empty() {
            return TAB_NAME.to_owned();
        }
        let presentation = match crate::log_filter::hashes(text).filter(|_| has_text) {
            // `VcsLogHashFilterImpl.getDisplayText`: `VcsLogUtil.getShortHash` of each.
            Some(hashes) => hashes.iter().map(|hash| crate::change_diff::short_hash(hash)).collect::<Vec<_>>().join(", "),
            None => log_filters::presentation(&self.filters, has_text.then(|| format!("'{text}'"))),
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

    /// `GitCommitEditingActionBase.checkCommitsEditingAvailability` for the selected commits: a
    /// `HEAD` (`checkIsHeadBranch`), no merge commit among them (`checkNotMergeCommit`), and the
    /// first and the last of them in `HEAD` (`checkCommitsCanBeEdited`).
    pub fn commits_editable(&self, cx: &App) -> bool {
        let table = self.table.read(cx);
        let (commits, on_current_branch) = (&table.rows().commits, &table.rows().on_current_branch);
        let rows: Vec<usize> = table.selection().rows().collect();
        let (Some(&first), Some(&last)) = (rows.first(), rows.last()) else { return false };
        self.log.refs.head.is_some()
            && rows.iter().all(|&row| commits.get(row).is_some_and(|commit| commit.parents.len() <= 1))
            && [first, last].iter().all(|row| on_current_branch.contains(row))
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
        if self.changes_read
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
        cx.notify();
        let Some(repository) = repository else { return };
        let missing: Vec<String> = hashes.iter().filter(|hash| !self.changes_cache.contains_key(*hash)).cloned().collect();
        if missing.is_empty() {
            self.show_selected_changes(&HashMap::new(), cx);
        } else {
            self.show_changes(None, cx);
            let task = cx.background_spawn(async move {
                missing.into_iter().map(|hash| (hash.clone(), repository.commit_changes(&hash).unwrap_or_default())).collect::<Vec<_>>()
            });
            cx.spawn(async move |this, cx| {
                let loaded = task.await;
                this.update(cx, |this, cx| {
                    for (hash, changes) in &loaded {
                        this.cache_changes(hash.clone(), changes.clone());
                    }
                    if this.shown == hashes {
                        this.show_selected_changes(&loaded.into_iter().collect(), cx);
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// The changes browser for the shown commits, from `loaded` or the cache: one commit's own,
    /// several commits' merged (`VcsLogAsyncChangesTreeModel.createChangesState`).
    fn show_selected_changes(&mut self, loaded: &HashMap<String, Vec<jolt_git::Change>>, cx: &mut Context<Self>) {
        let mut per_commit: Vec<Vec<LogChange>> = self
            .table
            .read(cx)
            .selected_commits()
            .into_iter()
            .map(|commit| {
                let changes = loaded.get(&commit.hash).or_else(|| self.changes_cache.get(&commit.hash));
                let parent = commit.parents.first().map(String::as_str);
                changes.into_iter().flatten().map(|change| LogChange::committed(change, &commit.hash, parent)).collect()
            })
            .collect();
        let changes = if per_commit.len() == 1 { per_commit.pop().unwrap_or_default() } else { log_changes::collect_changes(&per_commit) };
        self.show_changes(Some(changes), cx);
    }

    /// The changes browser for the selected commits' changes, or empty while they load
    /// (`VcsLogAsyncChangesTreeModel.setEmptySelection`).
    fn show_changes(&mut self, changes: Option<Vec<LogChange>>, cx: &mut Context<Self>) {
        self.changes_read = changes.is_some();
        self.commit_changes = changes.unwrap_or_default();
        let changes: Vec<jolt_git::Change> = self.commit_changes.iter().map(LogChange::as_change).collect();
        let place = Place::new(&self.repository_root(cx), &self.project_root);
        self.changes_tree.update(cx, |tree, cx| {
            tree.set_nodes(place, move |place, grouping| stage_tree::commit_changes(&changes, place, grouping), cx);
            tree.expand_all(cx);
        });
        if self.changes_read {
            self.select_awaited_path(cx);
            self.update_preview(cx);
        } else {
            self.changes_tree.update(cx, |tree, cx| tree.set_empty_text(None, cx));
        }
        cx.notify();
    }

    fn repository_root(&self, cx: &App) -> PathBuf {
        self.repository(cx).map(|repository| repository.root().to_path_buf()).unwrap_or_default()
    }

    /// The layout's toggles in the changes browser's presentation settings (`Vcs.Log.LayoutConfiguration`).
    fn layout_entries(&self, cx: &App) -> Vec<jolt_ui::list_popup::ListEntry> {
        use jolt_ui::list_popup::ListEntry;
        let mut preview = toggle_entry("Vcs.Log.ShowDiffPreview", "Show Diff Preview", false, cx);
        if let ListEntry::Item(item) = &mut preview {
            item.unported = true;
        }
        vec![
            // VcsLogBundle `group.Vcs.Log.LayoutConfiguration.separator.text`.
            ListEntry::Header("Layout".into()),
            toggle_entry("Vcs.Log.ShowDetailsAction", "Show Details", self.show_details, cx),
            preview,
        ]
    }

    /// Keeps a commit's loaded changes, up to `CHANGES_CACHE_SIZE` commits.
    fn cache_changes(&mut self, hash: String, changes: Vec<jolt_git::Change>) {
        if self.changes_cache.len() >= CHANGES_CACHE_SIZE {
            self.changes_cache.clear();
        }
        self.changes_cache.insert(hash, changes);
    }

    /// The branches panel's toolbar (`BranchesInGitLogUiFactoryProvider`: Hide Branches, then
    /// `BranchesDashboardTreeComponent.createActionGroup`), a vertical toolbar whose overflow hides
    /// behind the expand icon at its bottom. The branch actions wait for a selected branch; Update
    /// Selected shows only with remotes, and Fetch waits for one.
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
        let toolbar = ActionToolbar::new("log-branches-toolbar")
            .vertical()
            .button(
                ActionButton::new("Git.Log.Hide.Branches", "expui/general/chevronLeft.svg")
                    .action("Git.Log.Hide.Branches", None)
                    .unported(),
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
    /// first two give up equal amounts when the row is narrower than they want.
    fn render_filters(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // `onFocusLost`: leaving the field applies its text.
        let focused = self.text_filter.read(cx).is_focused(window);
        if self.filter_focused.replace(focused) && !focused {
            cx.defer_in(window, |this, _, cx| this.apply_text_filter(cx));
        }

        // `SearchFieldWithExtension`: the search field (shrinking first) and the text filter's
        // options at its right end.
        let options = TEXT_FILTER_OPTIONS.len() as f32 * jolt_ui::action_toolbar::BUTTON_WIDTH;
        let text_filter_width = search_field::preferred_width(options, window, cx);
        let text_filter = div()
            .flex_shrink(1. / text_filter_width)
            .flex_basis(px(text_filter_width))
            // Its least width: the text field's (`TextFilterField.getMinimumSize`, at least 150) and
            // the options toolbar's (`AutoLayoutStrategy.calcMinimumSize`, the expand icon), in the
            // field's borders.
            .min_w(px(2. * search_field::BORDER_INSET
                + 2. * search_field::CONTENT_INSET
                + TEXT_FILTER_MIN_WIDTH
                + jolt_ui::action_toolbar::EXPAND_ICON_SIZE))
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
            let value = self.filter_value(kind);
            let tooltip = self.filter_tooltip(kind, cx);
            let width = jolt_ui::filter_component::FilterComponent::preferred_width(kind.name(), value.as_deref(), window, cx);
            items_width += width;
            let view = cx.entity().downgrade();
            toolbar = toolbar.custom(width, move |_, _| {
                let (popup_view, reset_view) = (view.clone(), view.clone());
                jolt_ui::filter_component::FilterComponent::new(SharedString::from(format!("log-filter-{}", kind.name())), kind.name())
                    .value(value.clone().map(SharedString::from))
                    .tooltip(tooltip.clone())
                    .on_show_popup(move |bounds, window, cx| {
                        popup_view.update(cx, |this, cx| this.show_filter_popup(kind, bounds, window, cx)).ok();
                    })
                    .on_reset(move |_, cx| {
                        reset_view.update(cx, |this, cx| this.reset_filter(kind, cx)).ok();
                    })
                    .into_any_element()
            });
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
            let works = matches!(id.as_ref(), "Vcs.Log.Refresh" | "Vcs.CherryPick");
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
                .disabled(item.id == "Vcs.CherryPick" && self.table.read(cx).selection().is_empty())
                .on_click(cx.listener(move |this, _, _, cx| match id.as_ref() {
                    // `RefreshLogAction`.
                    "Vcs.Log.Refresh" => this.refresh(cx),
                    "Vcs.CherryPick" => cx.emit(LogRequest::CherryPick),
                    _ => {}
                }));
            corner = corner.button(button);
        }

        div()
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
                    .min_w(px(jolt_ui::action_toolbar::EXPAND_ICON_SIZE + toolbar_insets.left + toolbar_insets.right))
                    .child(toolbar),
            )
            .child(div().flex_1())
            .child(
                div()
                    .mt(px(mig_center(search_field::height(cx), jolt_ui::action_toolbar::height(cx.theme()))))
                    .flex_none()
                    .w(px(corner.preferred_width(cx.theme())))
                    .child(corner),
            )
            .into_any_element()
    }

    /// The commits filtered by branches alone (`VisiblePackBuilder` matches no commits), so the
    /// graph is `CollapsedController`'s, whose clicks collapse; other filters make it
    /// `FilteredController`'s, which takes no actions.
    fn collapsible(&self) -> bool {
        self.applied_filter.trim().is_empty() && self.filters.user.is_none() && self.filters.date.is_none() && self.filters.paths.is_none()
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
            let all_rows = self.log.rows();
            let all_parents: Vec<Vec<(usize, bool)>> =
                self.log.parents(&all_rows).into_iter().map(|parents| parents.into_iter().map(|row| (row, false)).collect()).collect();
            let (Some(&up), Some(&down)) = (all_rows.get(up_hash.as_str()), all_rows.get(down_hash.as_str())) else { return };
            let middle = log_graph::LiteGraph::new(&all_parents).middle_nodes(up, down, true);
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
        if let Some((chain, index)) = self.diff_chain(cx) {
            cx.emit(crate::commit_view::ShowDiff(chain, index));
        }
    }

    /// Focuses the changes tree, as the diff preview gives it the focus back.
    pub(crate) fn focus_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&gpui::Focusable::focus_handle(&self.changes_tree, cx), cx);
    }

    /// Lets the diff preview follow the changes' selection and the shown commits' changes
    /// (`VcsLogEditorDiffPreview`'s tracker), if it is open.
    fn update_preview(&mut self, cx: &mut Context<Self>) {
        if let Some((chain, index)) = self.diff_chain(cx) {
            let has_one_selected = self.changes_tree.read(cx).selected_files(cx).len() == 1;
            cx.emit(crate::commit_view::PreviewChange { chain, index, has_one_selected, from_refresh: false });
        }
    }

    /// The diff preview shows `request` now, which the changes' selection follows (`VcsLogDiffPreviewHandler.selectChange`).
    pub(crate) fn select_shown(&mut self, request: &crate::change_diff::ChangeRequest, cx: &mut Context<Self>) {
        let Some(path) = self.repository(cx).and_then(|repository| request.path()?.strip_prefix(repository.root()).ok()) else {
            return;
        };
        self.changes_tree.update(cx, |tree, cx| tree.select_shown(|file| file.path == path, cx));
    }

    /// The chain Show Diff opens.
    fn diff_chain(&self, cx: &App) -> Option<(Vec<crate::change_diff::ChangeRequest>, usize)> {
        let repository = self.repository(cx)?;
        let (files, index) = self.changes_tree.read(cx).selection_or_all(cx);
        let changes: HashMap<PathBuf, &LogChange> =
            self.commit_changes.iter().map(|change| (change.as_change().path.clone(), change)).collect();
        let changes = files.into_iter().filter_map(|file| changes.get(&file.path));
        let chain: Vec<_> = changes.map(|change| crate::change_diff::ChangeRequest::revisions(repository.root(), change)).collect();
        (!chain.is_empty()).then_some((chain, index))
    }

    /// The selected changes.
    fn selected_changes(&self, cx: &App) -> Vec<crate::change_diff::ChangeRequest> {
        let Some(repository) = self.repository(cx) else { return Vec::new() };
        let selected = self.changes_tree.read(cx).selected_files(cx);
        let selected: std::collections::HashSet<_> = selected.into_iter().map(|file| &file.path).collect();
        let changes = self.commit_changes.iter().filter(|change| selected.contains(&change.as_change().path));
        changes.map(|change| crate::change_diff::ChangeRequest::revisions(repository.root(), change)).collect()
    }

    /// Those that leave a file (`OpenRepositoryVersionAction.hasValidChanges`).
    fn versions(&self, cx: &App) -> Vec<crate::change_diff::ChangeRequest> {
        self.selected_changes(cx).into_iter().filter(|request| request.after.is_some()).collect()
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

    /// The chain of `ShowDiffWithLocalAction`, or `ShowDiffBeforeWithLocalAction` (`before`).
    fn chain_with_local(&self, before: bool, cx: &App) -> Option<(Vec<crate::change_diff::ChangeRequest>, usize)> {
        let (chain, index) = self.diff_chain(cx)?;
        let compared: Vec<_> = chain.into_iter().map(|request| request.with_local(before)).collect();
        // `ListSelection.map`.
        let index = compared[..index].iter().flatten().count();
        let chain: Vec<_> = compared.into_iter().flatten().collect();
        (!chain.is_empty()).then(|| (chain, index))
    }

    /// Which of the changes' actions can run.
    pub(crate) fn can_perform_on_changes(&self, id: &str, cx: &App) -> bool {
        match id {
            "Diff.ShowDiff" => self.can_show_diff(),
            "Vcs.OpenRepositoryVersion" => !self.versions(cx).is_empty(),
            "Vcs.EditSource" => !self.files_to_edit(cx).is_empty(),
            "Vcs.ShowDiffWithLocal" => self.chain_with_local(false, cx).is_some(),
            "Vcs.ShowDiffWithLocal.Before" => self.chain_with_local(true, cx).is_some(),
            _ => false,
        }
    }

    /// Whether Show Diff has something to show (`ChangesBrowserBase.canShowDiff`).
    pub(crate) fn can_show_diff(&self) -> bool {
        !self.commit_changes.is_empty()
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
            "Vcs.EditSource" | "EditSource" => cx.emit(LogRequest::EditFiles(self.files_to_edit(cx))),
            "Vcs.OpenRepositoryVersion" => cx.emit(LogRequest::OpenVersions(self.versions(cx))),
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
        let (shown, options) = (changes_view.clone(), changes_view.clone());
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
                    .disabled(!self.can_show_diff())
                    .on_click(cx.listener(|this, _, _, cx| this.show_diff(cx))),
            )
            .button(
                ActionButton::new("log-revert", "expui/vcs/revert.svg")
                    .action("Vcs.RevertSelectedChanges", None)
                    .disabled(!change_selected)
                    .unported(),
            )
            // `TabbedShowHistoryForRevisionAction` shows only with a VCS for the browser: that of the
            // shown changes' roots (`VcsLogChangesTreeComponents.getSelectedVcs`), so once a commit's
            // changes are in.
            .when(self.changes_read, |toolbar| {
                toolbar.button(
                    ActionButton::new("log-history", "expui/general/history.svg")
                        .action("Vcs.ShowHistoryForRevision", None)
                        .disabled(selected_changes != 1)
                        .unported(),
                )
            })
            // `Vcs.Log.ChangesBrowser.PresentationSettings`.
            .button(with_more_view_options(
                ActionButton::new("log-view-options", "expui/general/show.svg").action("ChangesView.ViewOptions", None),
                &self.changes_tree,
                move |cx| shown.read_with(cx, |this, cx| this.layout_entries(cx)).unwrap_or_default(),
                move |id, cx| {
                    let toggle = |this: &mut Self, cx: &mut Context<Self>| {
                        // `ShowDetailsAction`.
                        if id == "Vcs.Log.ShowDetailsAction" {
                            this.show_details = !this.show_details;
                            ProjectProperties::set(&this.project_root, SHOW_DETAILS, this.show_details.into());
                            cx.notify();
                        }
                    };
                    options.update(cx, toggle).ok();
                },
            ))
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
        Splitter::new("log-details-splitter", true, DETAILS_PROPORTION, browser, self.details.clone()).into_any_element()
    }
}

/// A tree in a scroll pane with a `ScrollableContentBorder` along the top.
fn under_toolbar(tree: impl IntoElement, is_scrolled: bool, theme: &jolt_ui::Theme) -> gpui::Div {
    div().flex_1().min_h_0().border_t_1().border_color(jolt_ui::scrollbar::content_border(is_scrolled, theme)).child(tree)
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
        let branches = self.render_branches(cx);
        let filters = self.render_filters(window, cx);
        let details = self.render_details(cx);
        // The strip, then the branches (their panel's own line at the left, `SideBorder.LEFT`)
        // split from the log, whose table is split from the details.
        let branches = div()
            .size_full()
            .flex()
            .child(div().flex_none().w(px(1.)).h_full().bg(divider))
            .child(div().flex_1().min_w_0().child(branches));
        let log = div().size_full().flex().flex_col().child(filters).child(self.table.clone());
        let main = Splitter::new("log-changes-splitter", false, CHANGES_PROPORTION, log, details);
        div()
            .size_full()
            .flex()
            .child(strip)
            .child(div().flex_1().min_w_0().h_full().child(Splitter::new(
                "log-branches-splitter",
                false,
                BRANCHES_PROPORTION,
                branches,
                main,
            )))
            .into_any_element()
    }
}

/// A commit's file icon: by name, as its file may be gone; plain text when the type is unknown.
pub(crate) fn commit_file_icon(path: &Path) -> &'static str {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let icon_path = crate::project_view::file_icon(&name);
    if icon_path == jolt_ui::icons::file_types::UNKNOWN { jolt_ui::icons::file_types::TEXT } else { icon_path }
}

/// The filters' widths together (`FilterComponent`: insets, name, gap, arrow).
/// `StructureFilterPopupComponent.text2Path` then `path2Text`: a typed path relative to `root`
/// (an absolute one under it made relative), ending with a slash when it names a folder.
fn structure_path(text: &str, root: Option<&Path>) -> String {
    let folder = text.ends_with('/');
    let plain = text.trim_end_matches('/');
    let relative = match root {
        Some(root) if Path::new(plain).is_absolute() => {
            Path::new(plain).strip_prefix(root).map(|path| path.to_string_lossy().into_owned()).unwrap_or_else(|_| plain.to_owned())
        }
        _ => plain.to_owned(),
    };
    let is_folder = folder || root.is_some_and(|root| root.join(&relative).is_dir());
    if is_folder { format!("{relative}/") } else { relative }
}

/// What choosing an item of a filter's popup does.
#[derive(Clone)]
enum FilterChoice {
    /// Sets the filter to the values, remembering them when asked (`PredefinedValueAction`).
    Values(Vec<String>, bool),
    /// A branch (`BranchFilterAction`), with the ref its star toggles.
    Branch {
        values: Vec<String>,
        kind: Option<RefKind>,
        name: String,
    },
    Date(log_filters::DateFilter),
    /// A submenu's entries.
    Group(Vec<jolt_ui::list_popup::ListEntry>),
    /// Select…: the values typed in a popup (`SelectMultipleValuesAction`).
    Select,
    /// Select in Tree…: the paths checked in a dialog (`SelectPathsInTreeAction`).
    SelectInTree,
}

/// The Branch filter's actions as a popup's entries, each item's choice in `steps`: a branch with
/// its star, or an empty icon that shows the hollow star while selected (`BranchFilterAction`'s
/// layered icons), a group as a submenu.
fn branch_entries(
    actions: &[log_filters::BranchAction],
    prefix: &str,
    steps: &mut Vec<(SharedString, FilterChoice)>,
) -> Vec<jolt_ui::list_popup::ListEntry> {
    use jolt_ui::list_popup::{ListEntry, ListItem};
    actions
        .iter()
        .enumerate()
        .map(|(index, action)| {
            let id = SharedString::from(format!("{prefix}{index}"));
            match action {
                log_filters::BranchAction::Separator => ListEntry::Separator,
                log_filters::BranchAction::Group { text, actions } => {
                    let entries = branch_entries(actions, &format!("{id}."), steps);
                    steps.push((id.clone(), FilterChoice::Group(entries)));
                    // `BranchLogSpeedSearchPopup.shouldBeShowing`: no groups while searching.
                    ListEntry::Item(
                        ListItem::new(id, text.clone()).submenu(true).search(jolt_ui::list_popup::SearchShow::NotWhileSearching),
                    )
                }
                log_filters::BranchAction::Values { text, values, favorite, add_to_recent } => {
                    let mut item = ListItem::new(id.clone(), text.clone());
                    match favorite {
                        Some((kind, name, favorite)) => {
                            let (icon, selected) = branch_icons(*favorite);
                            item.icon = icon;
                            item.selected_icon = selected;
                            steps.push((id, FilterChoice::Branch { values: values.clone(), kind: *kind, name: name.clone() }));
                        }
                        None => steps.push((id, FilterChoice::Values(values.clone(), *add_to_recent))),
                    }
                    ListEntry::Item(item)
                }
            }
        })
        .collect()
}

/// `BranchFilterAction.updateIcons`: a favorite's star, or an empty icon whose selected variant
/// is the hollow star (`AllIcons.Nodes.Favorite`, `NotFavoriteOnHover`).
fn branch_icons(favorite: bool) -> jolt_ui::list_popup::ItemIcons {
    if favorite { (Some("expui/nodes/star.svg".into()), None) } else { (None, Some("expui/nodes/starEmpty.svg".into())) }
}

/// `MultipleValueFilterPopupComponent.createRecentItemsActionGroup`: the Recent separator, each
/// recent group's action, and a separator.
fn recent_entries(
    recent: &[Vec<String>],
    steps: &mut Vec<(SharedString, FilterChoice)>,
    text: impl Fn(&[String]) -> String,
) -> Vec<jolt_ui::list_popup::ListEntry> {
    use jolt_ui::list_popup::{ListEntry, ListItem, SearchShow};
    if recent.is_empty() {
        return Vec::new();
    }
    let mut entries = vec![ListEntry::Header("Recent".into())];
    for (index, values) in recent.iter().enumerate().filter(|(_, values)| !values.is_empty()) {
        let id = SharedString::from(format!("r{index}"));
        // While searching, only groups of several values (`UserLogSpeedSearchPopup`).
        let search = if values.len() > 1 { SearchShow::Always } else { SearchShow::NotWhileSearching };
        entries.push(ListEntry::Item(ListItem::new(id.clone(), text(values)).search(search)));
        steps.push((id, FilterChoice::Values(values.clone(), true)));
    }
    entries.push(ListEntry::Separator);
    entries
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
