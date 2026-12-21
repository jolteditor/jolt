// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/MainFrame.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/VcsLogGraphTable.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/GraphCommitCellRenderer.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/paint/SimpleGraphCellPainter.kt
// - platform/vcs-log/impl/shared/src/com/intellij/vcs/log/paint/PaintParameters.java
// - platform/util/src/com/intellij/util/text/DateFormatUtil.java (formatPrettyDateTime)
// - plugins/git4idea/backend/src/ui/branch/dashboard/BranchesTreeModel.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/LabelPainter.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/LabelIcon.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/TagPainter.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/SimpleRefGroup.kt
// - plugins/git4idea/backend/src/log/GitRefManager.kt (groupForTable)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/highlighters/MergeCommitsHighlighter.java

//! The Git tool window's Log tab (`MainFrame`): the branches at the left, the commits with their
//! graph in the middle, and the selected commit's changes and details at the right.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::{Local, TimeZone as _};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement, Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled, Window, canvas, div, point, px,
};
use jolt_git::{Commit, Ref, RefKind, Repository};
use jolt_ui::current_theme::{tree, window as window_theme};
use jolt_ui::icons::{general, nodes};
use jolt_ui::search_field::{self, SearchFieldWithExtension};
use jolt_ui::splitter::Splitter;
use jolt_ui::uniform_list::{UniformListScrollHandle, uniform_list};
use jolt_ui::{ActionButton, ActiveTheme, FontMetrics};

use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::list_selection::{self, ListSelection, RowShape};
use jolt_ui::tree::{CellState, Tree, TreeLayout, TreeNode, TreeRow};

use crate::commit_details;
use crate::log_changes::{self, LogChange};
use crate::log_filters;
use crate::log_graph::{self, GraphElement, Row as GraphRow};
use crate::stage_tree::{self, NodeId};

/// `VcsLogGraphTable`'s row height for the 13 pixel font, and the graph's unaligned lane width
/// and text gap from `PaintParameters`' 22 pixel rows (see [`GraphMetrics`] for the painted
/// sizes).
const ROW_HEIGHT: f32 = 26.;
const ELEMENT_WIDTH: f32 = 16. * ROW_HEIGHT / 22.;
const GRAPH_TEXT_GAP: f32 = 2. * ROW_HEIGHT / 22.;
/// The text inset of a cell: `SimpleColoredComponent`'s 1 pixel border and 2 pixel ipad.
const CELL_INSET: f32 = 3.;
/// `VcsLogUiUtil.getHorizontalTextPadding`: those on both sides.
const CELL_PADDING: f32 = 6.;
/// `VcsLogNewUiCellWrapper.INSETS`: the selection's inset from the row's outer sides.
const SELECTION_INSET: f32 = 4.;
/// `VcsLogNewUiCellWrapper.additionalGap`: the room the New UI adds to the outer columns.
const ADDITIONAL_GAP: f32 = 8.;
/// How many commits' details and changes stay loaded.
const DETAILS_CACHE_SIZE: usize = 1000;
/// `VcsLogGraphTable.BORDER_THICKNESS`: how near a column's edge a double click resets its width.
const BORDER_THICKNESS: f32 = 3.;

/// The log table's columns (`VcsLogColumn`): the commit with the graph, its author and its date.
/// The root column, shown only with several roots, and the hash column, shown on request, aren't
/// ported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum LogColumn {
    Commit,
    Author,
    Date,
}

/// Dynamic columns' widths measured from the data, and the UI font they were measured in.
type MeasuredColumns = ((SharedString, Pixels), HashMap<LogColumn, f32>);

impl LogColumn {
    /// `isDynamic`: sized from its data, and resizable to a stored width.
    fn is_dynamic(self) -> bool {
        self != LogColumn::Commit
    }
}
/// `VcsLogGraphTable.MAX_ROWS_TO_CALC_WIDTH` and `MAX_DEFAULT_DYNAMIC_COLUMN_WIDTH`.
const MAX_ROWS_TO_CALC_WIDTH: usize = 1000;
/// `GitRefManager.REMOTE_TABLE_SEPARATOR`.
const REMOTE_TABLE_SEPARATOR: &str = " & ";
const MAX_DYNAMIC_COLUMN_WIDTH: f32 = 300.;
/// `DateFormatUtil`'s times take the narrow no-break space that the locale data puts before the
/// day period ("10:51\u{202F}am").
pub(crate) const TIME_FORMAT: &str = "%-I:%M\u{202F}%P";
/// The branches panel's toolbar strip: a vertical toolbar's width.
const STRIP_WIDTH: f32 = jolt_ui::action_toolbar::VERTICAL_WIDTH;
/// The splitters' default proportions: the branches beside the log
/// (`BranchesInGitLogUiFactoryProvider`, "vcs.branch.view.splitter.proportion"), the table beside
/// the details and the changes over the commit details (`MainFrame`, `CHANGES_SPLITTER_PROPORTION`
/// and `DETAILS_SPLITTER_PROPORTION`).
const BRANCHES_PROPORTION: f32 = 0.3;
const CHANGES_PROPORTION: f32 = 0.7;
const DETAILS_PROPORTION: f32 = 0.7;
/// The log toolbar's row, under which the table's 1 pixel border runs.
const TOOLBAR_ROW_HEIGHT: f32 = search_field::HEIGHT;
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
/// The actions bound there.
pub const FILTER_POPUP_ACTIONS: [&str; 1] = ["$Delete"];
/// `UserLogSpeedSearchPopup` and `BranchLogSpeedSearchPopup`'s least widths.
const USER_POPUP_MIN_WIDTH: f32 = 200.;
const BRANCH_POPUP_MIN_WIDTH: f32 = 250.;
/// `AutoLayoutStrategy.calcMinimumSize`: the expand icon inside the toolbar's insets.
const MIN_TOOLBAR_WIDTH: f32 = 16. + 2. * jolt_ui::action_toolbar::INSET_X;

/// A commit's reference label (`GitRefManager.groupForTable` in the default compact view, tag
/// names hidden): the group's name, empty for tags, and the colors of its tags, one per type of
/// reference, twice for a type with several (`SimpleRefGroup.getColors`).
#[derive(Clone)]
struct RefLabel {
    name: String,
    colors: Vec<RefColor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RefColor {
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
}

impl RefColor {
    /// `GitRefManager`'s colors.
    pub(crate) fn color(self, theme: &jolt_ui::Theme) -> Hsla {
        match self {
            RefColor::Head => theme.color_or("VersionControl.GitLog.headIconColor", 0xF5D273),
            RefColor::LocalBranch => theme.color_or("VersionControl.GitLog.localBranchIconColor", 0x5FAD65),
            RefColor::RemoteBranch => theme.color_or("VersionControl.GitLog.remoteBranchIconColor", 0xB589EC),
            RefColor::Tag => theme.color_or("VersionControl.GitLog.tagIconColor", 0x868A91),
        }
    }
}

/// `GraphCommitCellUtil.getGraphWidth`: a row's graph up to its furthest element (an edge's
/// furthest point at the middle of its ends) and one more, at least the graph's recommended width
/// up to `MAX_GRAPH_WIDTH`, then the gap before the text, each truncated.
/// `CollapsedGraph`'s changes to the graph, by commit: the commits collapsing hid, and the dotted
/// edges (upper and lower commit) standing in for them.
#[derive(Default)]
struct Collapsed {
    hidden: HashSet<String>,
    edges: Vec<(String, String)>,
}

/// `TooltipReferencesPanel`: its layout's gaps (`ReferencesPanel.H_GAP`, `V_GAP`, which is none),
/// `IdeTooltip`'s component border (`Borders.empty(1, 3, 2, 3)`: top, left, bottom, right) and the
/// labels' icon gap (`setIconTextGap(2)`).
const TOOLTIP_H_GAP: f32 = 4.;
const TOOLTIP_BORDER: (f32, f32, f32, f32) = (1., 3., 2., 3.);
const TOOLTIP_ICON_TEXT_GAP: f32 = 2.;
/// A line of the labels' tooltip: its tags (their type and how many), and its text.
type TooltipLine = (Option<(RefColor, usize)>, String);

fn graph_width(row: &GraphRow, recommended: usize) -> f32 {
    const MAX_GRAPH_WIDTH: usize = 6;
    let furthest = row.edges.iter().map(|edge| (edge.from as f64).max((edge.from + edge.to) as f64 / 2.)).fold(row.node as f64, f64::max);
    let index = (furthest + 1.).max(recommended.min(MAX_GRAPH_WIDTH) as f64);
    (index * ELEMENT_WIDTH as f64) as i32 as f32 + GRAPH_TEXT_GAP as i32 as f32
}

/// The commits table's key context, where the keymap's actions that need the table focused
/// (`TABLE_ACTIONS`) are bound.
pub const TABLE_KEY_CONTEXT: &str = "GitLogTable";

/// The changes browser's key context, where its grouping actions' shortcuts are bound.
pub const CHANGES_KEY_CONTEXT: &str = "VcsLogChanges";

/// The keymap actions the changes tree performs while it has the focus: the grouping keys
/// (`ChangesTree.installGroupingSupport` registers their shortcuts on the tree).
pub const CHANGES_ACTIONS: [&str; 2] = ["ChangesView.GroupBy.Directory", "ChangesView.GroupBy.Module"];

/// The keymap actions the commits table performs while it has the focus
/// (`GoToParentOrChildAction`, enabled for a key only then); they come before `ScrollingUtil`'s.
pub const TABLE_ACTIONS: [&str; 2] = ["Vcs.Log.GoToParent", "Vcs.Log.GoToChild"];

/// `VcsLogCommitSelectionListenerForDetails.MAX_COMMITS_TO_LOAD`: the most selected commits the
/// details panel shows.
const MAX_COMMITS_TO_LOAD: usize = 50;

/// `VcsLogUtil.MAX_SELECTED_COMMITS`: the most selected commits the log's actions take.
const MAX_SELECTED_COMMITS: usize = 1000;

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
    /// The changes browser's presentation settings (`Vcs.Log.ChangesBrowser.PresentationSettings`),
    /// a list popup at a window position.
    ViewOptions(gpui::Point<Pixels>),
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
    /// The filters changed, and with them the log's tab name (`onDisplayNameChange`).
    DisplayNameChanged,
}

impl gpui::EventEmitter<LogRequest> for GitLogView {}

pub struct GitLogView {
    repository: Option<Repository>,
    commits: Vec<Commit>,
    refs: Vec<Ref>,
    /// The repository's remotes (`GitRepository.getRemotes`).
    remotes: Vec<String>,
    head: Option<String>,
    current_branch: Option<String>,
    /// The current user (`VcsLogUserResolver.resolveCurrentUser`): name and email.
    me: Option<(String, String)>,
    /// Only the current user authored and committed here (`VcsLogData.isSingleUser`), so the log
    /// doesn't bolden their commits.
    single_user: bool,
    /// The users the current user resolves to among the log's (`VcsLogUserResolver.resolveCurrentUser`).
    my_users: HashSet<log_filters::User>,
    graph: Vec<GraphRow>,
    /// The shown graph as its actions walk it (`LinearGraph`): each row's edges, dotted ones too.
    lite_graph: log_graph::LiteGraph,
    /// Each shown row's parents (row, dotted) as the graph has them.
    graph_parents: Vec<Vec<(usize, bool)>>,
    /// What clicks on the graph collapsed (`CollapsedController`'s `CollapsedGraph`), until the
    /// shown commits are filtered or read again, which builds a new graph.
    collapsed: Collapsed,
    /// The rows of the graph's nodes the pointer highlights, with the edges between them
    /// (`PrintElementPresentationManagerImpl`'s selection, `Selection.FromNodeIds`).
    graph_selection: HashSet<usize>,
    /// The pointer is on an element of the graph (`LinearGraphUtils.getCursor(true)`).
    graph_hand: bool,
    /// Where the left button went down on the commit column, for `mouseClicked`.
    graph_press: Option<gpui::Point<Pixels>>,
    /// The labels' tooltip (`GraphCommitCellController.showTooltip`), keyed by its row.
    label_tooltip: jolt_ui::ide_tooltip::IdeTooltips,
    /// The graph's recommended width in elements (`VisibleGraph.getRecommendedWidth`).
    recommended_width: usize,
    /// The rows of the commits `HEAD` reaches (`CurrentBranchHighlighter`).
    on_current_branch: HashSet<usize>,
    /// The selected rows (`VcsLogGraphTable`'s selection model, which selects intervals).
    selection: ListSelection,
    /// The selected commits the details and changes were last asked for, by hash.
    shown: Vec<String>,
    /// While the left button, pressed on the rows, is down: whether the menu shortcut key was
    /// held (`BasicTableUI.Handler.mouseDragged` extends the selection, toggling with it).
    selecting: Option<bool>,
    /// The row under the pointer (`TableHoverListener`, `getHoveredRow`).
    hovered_row: Option<usize>,
    /// The cell the expandable items handler shows the rest of when it is cut off
    /// (`TableExpandableItemsHandler`'s `myKey`, its row and view column): the cell under the
    /// mouse, or the selected cell when the selection changes. Then where it is in the window,
    /// and the cell the hint expands with that cell's preferred width.
    expandable_key: Option<(usize, usize)>,
    /// The key cell's bounds at its last paint, with the cell they belong to: until a new key
    /// cell paints, the bounds are the one before's.
    expandable_key_bounds: std::rc::Rc<std::cell::Cell<Option<((usize, usize), gpui::Bounds<Pixels>)>>>,
    expandable: jolt_ui::expandable_items::ExpandableItems,
    expanded_cell: Option<(usize, usize, f32)>,
    /// The expandable items handler turned off (`setEnabled(false)`) by the labels' tooltip, until
    /// the next mouse move turns it back on (`MyMouseAdapter.mouseMoved`, `mouseExited`).
    expandable_disabled: bool,
    /// The column selection's lead (`JTable.changeSelection` sets it to the clicked column), which
    /// with one selected row makes the selected cell.
    selected_column: Option<usize>,
    /// The row selection changed since the handler last saw it (`ListSelectionListener`), and
    /// whether the table was focused at the last render, for its focus listener.
    selection_unseen: bool,
    table_was_focused: bool,
    /// The commits table's focus, which colors its selection as focused.
    table_focus: FocusHandle,
    table_scroll: UniformListScrollHandle,
    /// The selected commits' details, once read (`CommitDetailsListPanel`), up to
    /// `MAX_COMMITS_TO_LOAD` of them, and how many were selected; each panel's references' state.
    details: Vec<commit_details::Details>,
    details_requested: usize,
    details_refs: Vec<commit_details::RefsState>,
    /// Whether a change of the selection has left it empty (`onEmptySelection`), which turns the
    /// details' status from its first text to "No commits selected".
    selection_emptied: bool,
    details_scroll: ScrollHandle,
    details_scrollbar: Entity<jolt_ui::scrollbar::Scrollbar>,
    table_scrollbar: Entity<jolt_ui::scrollbar::Scrollbar>,
    /// The selected commit's changes, once read, grouped as the changes tree shows them.
    selected_changes: Option<Vec<stage_tree::Node>>,
    /// The changes' texts for their tree's speed search.
    changes_search_texts: stage_tree::SearchTexts,
    /// The selected commits' changes (`VcsLogUtil.collectChanges`), for their comparisons.
    commit_changes: Vec<LogChange>,
    /// The changes tree's grouping keys (`ChangesGroupingSupport`).
    grouping: stage_tree::Grouping,
    /// Whether the commit details show below the changes (`CommonUiProperties.SHOW_DETAILS`).
    show_details: bool,
    /// The details and changes of commits loaded so far, by hash.
    details_cache: HashMap<String, jolt_git::CommitDetails>,
    changes_cache: HashMap<String, Vec<jolt_git::Change>>,
    /// Every loaded commit; `commits` holds those the filters keep.
    all_commits: Vec<Commit>,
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
    /// The text the filter applies (`TextFilterModel`), set on Enter, on leaving the field or by
    /// its clear icon: with `vcs.log.filter.text.on.the.fly` off, typing doesn't filter. The
    /// filter it makes, whose matches the subjects highlight, and whether the field had the
    /// focus at the last frame.
    applied_filter: String,
    highlight: Option<crate::log_filter::TextFilter>,
    filter_focused: std::cell::Cell<bool>,
    regex: bool,
    match_case: bool,
    error: Option<SharedString>,
    root_name: String,
    /// The project's folder in the repository, for the changes' module node.
    module: PathBuf,
    /// The branches tree (`BranchesTreeComponent`), each node's icon and text.
    branches_tree: Entity<Tree<String>>,
    branch_cells: HashMap<String, (Option<&'static str>, String)>,
    /// The selected commit's changes (`VcsLogChangesBrowser`'s tree).
    changes_tree: Entity<Tree<NodeId>>,
    /// The author and date columns' widths, measured once from the first rows to load
    /// (`VcsLogGraphTable.myInitializedColumns`), and the UI font they were measured in. The log
    /// reloading leaves them; only changed filters measure again, as would a new font here.
    measured_columns: std::cell::RefCell<Option<MeasuredColumns>>,
    /// The measured columns to measure again from the shown rows, as the filters changed
    /// (`updateDataPack` clearing `myInitializedColumns`), and the filters they were measured for.
    stale_columns: std::cell::RefCell<HashSet<LogColumn>>,
    measured_filters: Option<MeasuredFilters>,
    /// The Branch, User and Date filters (`VcsLogClassicFilterUi`'s models), the values filtered
    /// by lately, and the filter popup showing.
    filters: log_filters::Filters,
    recent_filters: log_filters::Recent,
    filter_popup: Option<jolt_ui::list_popup::PopupChain>,
    /// The commits touching the Paths filter's paths, as Git found them for those paths; read
    /// again for new paths and after the log is read again.
    path_commits: Option<(Vec<String>, HashSet<String>)>,
    /// The columns' order (`COLUMN_ID_ORDER`) and the widths the user gave the dynamic ones
    /// (`COLUMN_ID_WIDTH`), for the session: IntelliJ keeps them with the project.
    columns: Vec<LogColumn>,
    column_widths: HashMap<LogColumn, f32>,
    /// A column being moved or resized by dragging over the rows (`InvisibleResizableHeader`),
    /// and the columns' widths while one is resized.
    header_drag: jolt_ui::table_header::HeaderDrag,
    resize_widths: Option<Vec<f32>>,
    /// A fetch runs, which disables Fetch (`GitFetch.update`).
    fetching: bool,
    /// Whether the log is being read (`VcsLogProgress`'s keys showing).
    loading: bool,
}

impl gpui::EventEmitter<crate::commit_view::ShowDiff> for GitLogView {}
impl gpui::EventEmitter<crate::commit_view::PreviewChange> for GitLogView {}

impl GitLogView {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let root_name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let repository = Repository::discover(&root);
        let module =
            repository.as_ref().and_then(|repository| root.strip_prefix(repository.root()).ok()).map(Path::to_path_buf).unwrap_or_default();
        let view = cx.weak_entity();
        // The branches panel's tree, a pixel below its search field.
        let branches_layout = TreeLayout::with_insets(cx, 12., 5., 4.);
        let branches_tree = cx.new(|cx| {
            let view = view.clone();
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
            Tree::new(branches_layout, renderer, cx).hover_painting(true).smart_expander(true)
        });
        // The changes browser's tree (`ChangesTree`, the theme's tree insets) in its scroll pane,
        // which keeps a pixel at its top.
        let changes_layout = TreeLayout::from_theme(cx);
        let changes_search_texts = stage_tree::SearchTexts::default();
        let search_texts = changes_search_texts.clone();
        let changes_tree = cx.new(|cx| {
            let width_view = view.clone();
            let view = view.clone();
            let renderer = move |row: &TreeRow<NodeId>, state: CellState, _: &mut Window, cx: &mut App| {
                let Some(view) = view.upgrade() else { return jolt_ui::tree::paint_nothing() };
                let view = view.read(cx);
                let Some(node) = view.selected_changes.as_deref().and_then(|nodes| stage_tree::find(nodes, &row.id)) else {
                    return jolt_ui::tree::paint_nothing();
                };
                let cell = stage_tree::node_cell(node, commit_file_icon, state.row_height, cx.theme());
                // `ChangesBrowserNodeRenderer`: the speed search's matches in all the text.
                jolt_ui::tree::paint_element(jolt_ui::speed_search::highlight(cell, usize::MAX, state.speed_search.as_deref()))
            };
            let mut tree = Tree::new(changes_layout, renderer, cx);
            // `ChangesTree`'s speed search, by the nodes' texts (a change by its file name).
            let texts = search_texts.clone();
            tree.set_search_text(move |id: &NodeId| texts.borrow().get(id).cloned().unwrap_or_default());
            // `ChangesTree`: `DISCONTIGUOUS_TREE_SELECTION`.
            tree.set_multiple_selection(true);
            // The rows' widths, which the tree scrolls sideways to show (`ChangesTree`).
            tree.set_cell_width(move |row, window, cx| {
                let Some(view) = width_view.upgrade() else { return 0. };
                let view = view.read(cx);
                view.selected_changes
                    .as_deref()
                    .and_then(|nodes| stage_tree::find(nodes, &row.id))
                    .map_or(0., |node| stage_tree::node_cell(node, commit_file_icon, 0., cx.theme()).preferred_width(window, cx))
            });
            tree.set_empty_text(Some("Select commit to view changes".into()), cx);
            // `ChangesBrowserBase.onDoubleClick` on any row, through `ChangesTreeHandlers`.
            tree.set_double_click_any_row(true);
            tree
        });
        // The branches tree's popup (`BranchesTreeComponent`'s `Git.Branch` actions for the ref) and
        // the changes browser's (`Vcs.RepositoryChangesBrowserMenu`).
        cx.subscribe(&branches_tree, |this: &mut Self, _, event: &jolt_ui::tree::TreeEvent<String>, cx| {
            // The branches toolbar's actions follow the tree's selection.
            if let jolt_ui::tree::TreeEvent::SelectionChanged(_) = event {
                cx.notify();
            }
            if let jolt_ui::tree::TreeEvent::ContextMenu { id: Some(id), position } = event
                && let Some((group, name)) = id.split_once('/')
            {
                let kind = match group {
                    "Local" => RefKind::LocalBranch,
                    "Remote" => RefKind::RemoteBranch,
                    "Tags" => RefKind::Tag,
                    _ => return,
                };
                // A folder's node isn't a ref.
                if this.refs.iter().any(|r| r.kind == kind && r.name == name) {
                    cx.emit(LogRequest::BranchMenu { kind, name: name.to_owned(), position: *position });
                }
            }
        })
        .detach();
        cx.subscribe(&changes_tree, |this: &mut Self, _, event: &jolt_ui::tree::TreeEvent<NodeId>, cx| match event {
            jolt_ui::tree::TreeEvent::ContextMenu { id, position } => {
                cx.emit(LogRequest::ChangesMenu { selected: id.is_some(), position: *position });
            }
            // A double click or Enter (`setDoubleClickAndEnterKeyHandler`): the diff, when there
            // is one to show (`canShowDiff`).
            jolt_ui::tree::TreeEvent::Activated(_) => this.show_diff(cx),
            jolt_ui::tree::TreeEvent::SelectionChanged(_) => this.update_preview(cx),
            _ => {}
        })
        .detach();
        let details_scroll = ScrollHandle::new();
        let table_scroll = UniformListScrollHandle::new();
        let mut view = Self {
            root_name,
            module,
            branches_tree,
            branch_cells: HashMap::new(),
            branch_search: {
                let field = cx.new(jolt_ui::text_field::TextField::new);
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
            measured_columns: Default::default(),
            stale_columns: Default::default(),
            measured_filters: None,
            filters: Default::default(),
            recent_filters: Default::default(),
            filter_popup: None,
            path_commits: None,
            columns: vec![LogColumn::Commit, LogColumn::Author, LogColumn::Date],
            column_widths: HashMap::new(),
            header_drag: Default::default(),
            resize_widths: None,
            fetching: false,
            loading: false,
            selected_changes: None,
            changes_search_texts,
            commit_changes: Vec::new(),
            grouping: Default::default(),
            show_details: true,
            details_cache: HashMap::new(),
            changes_cache: HashMap::new(),
            all_commits: Vec::new(),
            text_filter: cx.new(jolt_ui::text_field::TextField::new),
            applied_filter: String::new(),
            highlight: None,
            filter_focused: Default::default(),
            regex: false,
            match_case: false,
            repository,
            commits: Vec::new(),
            refs: Vec::new(),
            remotes: Vec::new(),
            head: None,
            current_branch: None,
            me: None,
            single_user: false,
            my_users: HashSet::new(),
            graph: Vec::new(),
            lite_graph: log_graph::LiteGraph::new(&[]),
            graph_parents: Vec::new(),
            collapsed: Collapsed::default(),
            graph_selection: HashSet::new(),
            graph_hand: false,
            graph_press: None,
            label_tooltip: Default::default(),
            recommended_width: 0,
            on_current_branch: HashSet::new(),
            selection: ListSelection::new(),
            shown: Vec::new(),
            selecting: None,
            hovered_row: None,
            expandable_key: None,
            expandable_key_bounds: Default::default(),
            expandable: Default::default(),
            expanded_cell: None,
            expandable_disabled: false,
            selected_column: None,
            selection_unseen: false,
            table_was_focused: false,
            table_focus: cx.focus_handle(),
            table_scroll: table_scroll.clone(),
            table_scrollbar: jolt_ui::scrollbar::for_handle(&table_scroll.0.borrow().base_handle, cx),
            details: Vec::new(),
            details_requested: 0,
            details_refs: Vec::new(),
            selection_emptied: false,
            details_scrollbar: jolt_ui::scrollbar::for_handle(&details_scroll, cx),
            details_scroll,
            error: None,
        };
        view.refresh(cx);
        view
    }

    /// Whether the repository has remotes to fetch from.
    pub fn has_remotes(&self) -> bool {
        !self.remotes.is_empty()
    }

    pub fn set_fetching(&mut self, fetching: bool, cx: &mut Context<Self>) {
        self.fetching = fetching;
        cx.notify();
    }

    /// Reads the log again, off the main thread.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository.clone() else { return };
        self.loading = true;
        self.path_commits = None;
        let task = cx.background_spawn(async move {
            let commits = repository.log(1000)?;
            let refs = repository.refs()?;
            let remotes = repository.remotes()?;
            let me = repository.user_name().zip(repository.user_email());
            Ok::<_, jolt_git::Error>((commits, refs, remotes, repository.head(), repository.current_branch(), me))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((commits, refs, remotes, head, branch, me)) => {
                        // The selection follows its commits into the new list (`apply_filters`).
                        this.all_commits = commits;
                        this.refs = refs;
                        this.remotes = remotes;
                        this.head = head;
                        this.current_branch = branch;
                        this.single_user = this.me_is_everyone(&me);
                        this.me = me;
                        let current = this.me.as_ref().map(|(name, email)| log_filters::User::new(name, email));
                        this.my_users = log_filters::UserResolver::new(&log_filters::all_users(&this.all_commits), current).current_users();
                        let _ = this.rebuild_branches(cx);
                        this.refilter(true, cx);
                        this.error = None;
                    }
                    Err(error) => this.error = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The label of a commit's references (`GitRefManager.groupForTable` with
    /// `SimpleRefGroup.buildGroups`, compact): one group holding them all with `HEAD` first,
    /// named after the first of its groups. A local branch and the remote branch it tracks pair
    /// up as "origin & master" (`createTrackedGroup`); the current branch, unless paired, comes
    /// before the pairs; with neither, the first reference names it when it is a branch.
    fn ref_label(&self, hash: &str) -> Option<RefLabel> {
        let refs = self.refs_of(hash);
        let head = self.head.as_deref() == Some(hash);
        if refs.is_empty() && !head {
            return None;
        }
        let tracked: Vec<(&str, String)> = refs
            .iter()
            .filter(|r| r.kind == RefKind::LocalBranch)
            .filter_map(|local| self.tracked_group(local, &refs).map(|name| (local.name.as_str(), name)))
            .collect();
        let current = self
            .current_branch
            .as_deref()
            .filter(|current| refs.iter().any(|r| r.kind == RefKind::LocalBranch && r.name == *current))
            .filter(|current| !tracked.iter().any(|(local, _)| local == current));
        let name = match (current, tracked.first(), refs.first()) {
            (Some(current), _, _) => current.to_owned(),
            (None, Some((_, name)), _) => name.clone(),
            (None, None, Some(first)) if first.kind != RefKind::Tag => first.name.clone(),
            _ => String::new(),
        };
        let mut types: Vec<RefColor> = Vec::new();
        if head {
            types.push(RefColor::Head);
        }
        types.extend(refs.iter().map(|r| match r.kind {
            RefKind::LocalBranch => RefColor::LocalBranch,
            RefKind::RemoteBranch => RefColor::RemoteBranch,
            RefKind::Tag => RefColor::Tag,
        }));
        let mut colors = Vec::new();
        let mut seen: Vec<RefColor> = Vec::new();
        for color in &types {
            if seen.contains(color) {
                continue;
            }
            seen.push(*color);
            colors.push(*color);
            if types.iter().filter(|other| *other == color).count() > 1 {
                colors.push(*color);
            }
        }
        Some(RefLabel { name, colors })
    }

    /// `createTrackedGroup`: "remote & local" when the remote branch `local` tracks points here
    /// too, or else one of the remotes' branches named after it.
    fn tracked_group(&self, local: &Ref, refs: &[&Ref]) -> Option<String> {
        let remote_branch = |name: &str| refs.iter().any(|r| r.kind == RefKind::RemoteBranch && r.name == name);
        if let Some((remote, upstream)) = &local.upstream
            && remote_branch(upstream)
        {
            return Some(format!("{remote}{REMOTE_TABLE_SEPARATOR}{}", local.name));
        }
        self.remotes
            .iter()
            .find(|remote| remote_branch(&format!("{remote}/{}", local.name)))
            .map(|remote| format!("{remote}{REMOTE_TABLE_SEPARATOR}{}", local.name))
    }

    /// `VcsLogData.isSingleUser`: every author and committer is the current user.
    fn me_is_everyone(&self, me: &Option<(String, String)>) -> bool {
        let Some((name, email)) = me else { return false };
        let is_me = |n: &str, e: &str| n == name && e.eq_ignore_ascii_case(email);
        self.commits.iter().all(|c| is_me(&c.author, &c.author_email) && is_me(&c.committer, &c.committer_email))
    }

    /// The local branches at a commit, in the log's label order, but the current one
    /// (`GitCheckoutActionGroup.getRefNames`).
    pub(crate) fn checkout_branches(&self, hash: &str) -> Vec<String> {
        self.refs_of(hash)
            .into_iter()
            .filter(|r| r.kind == jolt_git::RefKind::LocalBranch && self.current_branch.as_deref() != Some(r.name.as_str()))
            .map(|r| r.name.clone())
            .collect()
    }

    /// `GitLogBranchOperationsActionGroup` for one selected commit without branches but the
    /// current one (local or remote): `GitRebaseOntoCommitAction`'s text (GitBundle
    /// `branches.rebase.onto.selected.commit` with the current branch quoted), shown while the
    /// commit isn't in the current branch, and in the detached state.
    pub(crate) fn rebase_onto_text(&self) -> Option<String> {
        let row = self.selection.single_row()?;
        let commit = self.commits.get(row)?;
        let branched = self.refs_of(&commit.hash).iter().any(|r| match r.kind {
            RefKind::LocalBranch => self.current_branch.as_deref() != Some(r.name.as_str()),
            RefKind::RemoteBranch => true,
            RefKind::Tag => false,
        });
        if branched {
            return None;
        }
        match &self.current_branch {
            Some(branch) if !self.on_current_branch.contains(&row) => Some(format!("Rebase '{branch}' onto Selected Commit")),
            Some(_) => None,
            // `getCurrentBranchTruncatedPresentation` in the detached state: the revision.
            None => self.head.as_ref().map(|head| format!("Rebase '{}' onto Selected Commit", crate::change_diff::short_hash(head))),
        }
    }

    fn refs_of(&self, hash: &str) -> Vec<&Ref> {
        let mut refs: Vec<&Ref> = self.refs.iter().filter(|r| r.target == hash).collect();
        let key = |r: &Ref| commit_details::LabelKey {
            name: r.name.clone(),
            kind: r.kind,
            head: false,
            current: self.current_branch.as_deref() == Some(r.name.as_str()),
        };
        refs.sort_by(|a, b| commit_details::labels_cmp(&key(a), &key(b)));
        refs
    }

    /// The graph's heads in order of importance (`HeadCommitsComparator`), and each head's best
    /// reference (`RefsModel.getRefForHeadCommit`: the first of its references, `HEAD` among them,
    /// by `getBranchLayoutComparator`), which colors its branch; `rows` gives each commit's row.
    fn graph_heads(&self, rows: &HashMap<&str, usize>) -> (Vec<usize>, HashMap<usize, String>) {
        let head_row = self.head.as_deref().and_then(|hash| rows.get(hash).copied());
        let mut best: HashMap<usize, commit_details::LabelKey> = HashMap::new();
        let keys = self
            .refs
            .iter()
            .filter_map(|r| {
                rows.get(r.target.as_str())
                    .map(|&row| (row, commit_details::LabelKey { name: r.name.clone(), kind: r.kind, head: false, current: false }))
            })
            .chain(head_row.map(|row| {
                (row, commit_details::LabelKey { name: "HEAD".into(), kind: RefKind::LocalBranch, head: true, current: false })
            }));
        for (row, key) in keys {
            match best.get(&row) {
                Some(current) if commit_details::layout_cmp(current, &key).is_le() => {}
                _ => {
                    best.insert(row, key);
                }
            }
        }
        let mut heads: Vec<usize> = best.keys().copied().collect();
        heads.sort_by(|a, b| commit_details::layout_cmp(&best[a], &best[b]));
        let head_refs = best.into_iter().map(|(row, key)| (row, key.name)).collect();
        (heads, head_refs)
    }

    fn build_graph(&mut self) {
        let rows: HashMap<&str, usize> = self.commits.iter().enumerate().map(|(row, commit)| (commit.hash.as_str(), row)).collect();
        // The whole graph's layout and colors (`PermanentGraphInfo`), which the shown rows keep
        // (`PermanentGraphImpl.createVisibleGraph`).
        let all_rows: HashMap<&str, usize> = self.all_commits.iter().enumerate().map(|(row, commit)| (commit.hash.as_str(), row)).collect();
        let all_parents: Vec<Vec<usize>> = self
            .all_commits
            .iter()
            .map(|commit| commit.parents.iter().filter_map(|parent| all_rows.get(parent.as_str()).copied()).collect())
            .collect();
        let (heads, head_refs) = self.graph_heads(&all_rows);
        let (layout, colors) = log_graph::layout_indexes(&all_parents, &heads, |row| head_refs.get(&row).cloned());
        let shown: Vec<usize> = self.commits.iter().map(|commit| all_rows.get(commit.hash.as_str()).copied().unwrap_or(0)).collect();
        // A filtered log keeps the edges between shown commits, and joins them through hidden ones
        // with dotted edges (`FilteredController`'s `CollapsedGraph` and `DottedFilterEdgesGenerator`).
        let mut visible = vec![false; self.all_commits.len()];
        for &row in &shown {
            visible[row] = true;
        }
        // What collapsing hid isn't filtered out: its dotted edges are the collapse's own.
        let collapsible = self.collapsible();
        if collapsible {
            for hash in &self.collapsed.hidden {
                if let Some(&row) = all_rows.get(hash.as_str()) {
                    visible[row] = true;
                }
            }
        }
        let shown_row: HashMap<usize, usize> = shown.iter().enumerate().map(|(row, &all)| (all, row)).collect();
        let mut parents: Vec<Vec<(usize, bool)>> = shown
            .iter()
            .map(|&all| all_parents[all].iter().filter_map(|parent| shown_row.get(parent).map(|&row| (row, false))).collect())
            .collect();
        // A dotted edge also where a shown one joins the same commits: the `CollapsedGraph`
        // keeps both, side by side.
        for (up, down) in log_graph::dotted_edges(&all_parents, &visible) {
            if let (Some(&up), Some(&down)) = (shown_row.get(&up), shown_row.get(&down)) {
                parents[up].push((down, true));
            }
        }
        // `CollapsedGraph`'s additional edges.
        if collapsible {
            for (up, down) in &self.collapsed.edges {
                let row = |hash: &String| all_rows.get(hash.as_str()).and_then(|all| shown_row.get(all)).copied();
                if let (Some(up), Some(down)) = (row(up), row(down)) {
                    parents[up].push((down, true));
                }
            }
        }
        self.lite_graph = log_graph::LiteGraph::new(&parents);
        self.graph_selection.clear();
        let layout: Vec<i32> = shown.iter().map(|&row| layout.get(row).copied().unwrap_or(0)).collect();
        let colors: Vec<i32> = shown.iter().map(|&row| colors.get(row).copied().unwrap_or(log_graph::DEFAULT_COLOR)).collect();
        self.graph = log_graph::rows(&parents, &layout, &colors);
        self.graph_parents = parents;
        self.recommended_width = log_graph::recommended_width(&self.graph);
        // The commits HEAD reaches, through hidden ones too.
        self.on_current_branch.clear();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut stack: Vec<&str> = self.head.as_deref().into_iter().collect();
        while let Some(hash) = stack.pop() {
            if !seen.insert(hash) {
                continue;
            }
            if let Some(&row) = rows.get(hash) {
                self.on_current_branch.insert(row);
            }
            if let Some(&row) = all_rows.get(hash) {
                stack.extend(self.all_commits[row].parents.iter().map(String::as_str));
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
        let (commits, highlight) = crate::log_filter::filter(&self.all_commits, &self.applied_filter, self.regex, self.match_case);
        let mut commits = self.filter_by_others(commits);
        if self.collapsible() {
            commits.retain(|commit| !self.collapsed.hidden.contains(&commit.hash));
        }
        // `updateDataPack`: other filters measure the dynamic columns again.
        let text = (!self.applied_filter.trim().is_empty()).then(|| (self.applied_filter.clone(), self.regex, self.match_case));
        let filters = (text.is_some() || !self.filters.is_empty()).then(|| (text, self.filters.clone()));
        if filters != self.measured_filters {
            self.measured_filters = filters;
            self.stale_columns.borrow_mut().extend([LogColumn::Author, LogColumn::Date]);
        }
        let snapshot = self.scroll_snapshot();
        let old = std::mem::replace(&mut self.commits, commits);
        self.highlight = highlight;
        self.build_graph();
        self.carry_selection(&old, cx);
        if scroll {
            self.restore_scroll(snapshot, permanent_changed);
        }
        cx.emit(LogRequest::DisplayNameChanged);
        cx.notify();
    }

    /// The commits the Branch, User and Date filters leave of `commits` (`VisiblePackBuilder`):
    /// those the matching branches reach (`getMatchingHeads`, with the revision and range
    /// filters), by the users and in the dates set.
    fn filter_by_others(&self, commits: Vec<Commit>) -> Vec<Commit> {
        if self.filters.is_empty() {
            return commits;
        }
        let reachable: Option<HashSet<String>> = self.filters.branch.as_ref().map(|values| {
            let rows: HashMap<&str, usize> = self.all_commits.iter().enumerate().map(|(row, commit)| (commit.hash.as_str(), row)).collect();
            let parents: Vec<Vec<usize>> = self
                .all_commits
                .iter()
                .map(|commit| commit.parents.iter().filter_map(|parent| rows.get(parent.as_str()).copied()).collect())
                .collect();
            let head = self.head.as_deref().and_then(|hash| rows.get(hash).copied());
            // A ref or a hash to its row (`VcsLogRefs`, `findCommitId`).
            let resolve = |name: &str| -> Option<usize> {
                if name == "HEAD" {
                    return head;
                }
                self.refs
                    .iter()
                    .find(|r| r.name == name && r.kind != RefKind::Tag)
                    .or_else(|| self.refs.iter().find(|r| r.name == name))
                    .and_then(|r| rows.get(r.target.as_str()).copied())
                    .or_else(|| rows.get(name).copied())
            };
            let filter = log_filters::BranchFilter::new(values, &log_filters::branch_names(&self.refs));
            let mut heads: Vec<usize> = Vec::new();
            if filter.has_branches() {
                heads.extend(head.filter(|_| filter.matches("HEAD")));
                heads.extend(
                    self.refs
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
            self.all_commits.iter().zip(visible).filter(|(_, visible)| *visible).map(|(commit, _)| commit.hash.clone()).collect()
        });
        let users = self.filters.user.as_ref().map(|values| {
            let current = self.me.as_ref().map(|(name, email)| log_filters::User::new(name, email));
            (values, log_filters::UserResolver::new(&log_filters::all_users(&self.all_commits), current))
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
        let Some(repository) = self.repository.clone() else { return };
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
        let Some(root) = self.repository.as_ref().map(|repository| repository.root().to_owned()) else { return };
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
        let root = self.repository.as_ref().map(|repository| repository.root().to_owned());
        let view = cx.entity().downgrade();
        crate::multiline_popup::MultilinePopup::open(
            values.unwrap_or_default().join("\n"),
            separators,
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
                let actions = log_filters::branch_actions(&self.refs, self.recent_filters.get(kind.name()), |kind, name| {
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
                if self.me.is_some() {
                    entries.push(ListEntry::Item(ListItem::new("me", log_filters::ME_TEXT).search(SearchShow::NotWhileSearching)));
                    steps.push(("me".into(), FilterChoice::Values(vec![log_filters::ME.to_owned()], true)));
                }
                entries.extend(recent_entries(self.recent_filters.get(kind.name()), &mut steps, |values| {
                    log_filters::action_name(&log_filters::localized_users(values))
                }));
                // `createSpeedSearchActionGroup`: me, then every user, shown only while searching.
                entries.push(ListEntry::Item(ListItem::new("me", log_filters::ME_TEXT).search(SearchShow::OnlyWhileSearching)));
                entries.push(ListEntry::Separator);
                for (index, user) in log_filters::user_names(&log_filters::all_users(&self.all_commits)).into_iter().enumerate() {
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
                    let popup = ListPopup::new(None, entries, gpui::Point::default(), cx).with_style(style);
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
        let theme = cx.theme();
        let popup_left = theme.px("Popup.Selection.leftRightInset", 8)
            + theme.insets("Popup.Selection.innerInsets", jolt_ui::Insets::new(0, 8, 0, 8)).left;
        let component_left = px(jolt_ui::filter_component::BORDER_SIZE + 2.);
        let origin = window.bounds().origin + gpui::point(bounds.left() + component_left - popup_left, bounds.bottom());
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

    /// `SelectionSnapshot`'s scrolling: whether the table is at its top, and the commit to keep in
    /// place (the first selected row in view, else the first row in view) with its distance from
    /// the view's top.
    fn scroll_snapshot(&self) -> (bool, Option<(String, f32)>) {
        let viewport = self.table_viewport();
        let Some((first, last)) = viewport.visible_rows().filter(|_| viewport.height > 0.) else { return (false, None) };
        let row = self.selection.rows().find(|row| (first..=last).contains(row)).unwrap_or(first);
        let target = self.commits.get(row).map(|commit| (commit.hash.clone(), row as f32 * ROW_HEIGHT - viewport.offset));
        (first == 0, target)
    }

    /// `SelectionSnapshot.restore` with scrolling: to the top when the log was read again while
    /// at its top, else the kept commit back at its distance from the view's top
    /// (`scrollRectToVisible` of a view's height from there), if it is still shown.
    fn restore_scroll(&self, (on_top, target): (bool, Option<(String, f32)>), permanent_changed: bool) {
        if on_top && permanent_changed {
            self.set_table_offset(0.);
            return;
        }
        let Some((hash, gap)) = target else { return };
        let Some(row) = self.commits.iter().position(|commit| commit.hash == hash) else { return };
        let viewport = self.table_viewport();
        let bottom = (self.commits.len() as f32 * ROW_HEIGHT - viewport.height).max(0.);
        self.set_table_offset((row as f32 * ROW_HEIGHT - gap).max(0.).min(bottom));
    }

    /// The selection carried from `old` into the shown commits: each selected row, the anchor and
    /// the lead to their commit's new row; the panels follow.
    fn carry_selection(&mut self, old: &[Commit], cx: &mut Context<Self>) {
        let rows: HashMap<&str, usize> = self.commits.iter().enumerate().map(|(row, commit)| (commit.hash.as_str(), row)).collect();
        self.selection.remap(|row| old.get(row).and_then(|commit| rows.get(commit.hash.as_str()).copied()));
        self.selection_changed(cx);
    }

    /// The selection as the debug port reports it.
    pub(crate) fn describe_selection(&self) -> String {
        let viewport = self.table_viewport();
        let first = (viewport.offset / ROW_HEIGHT).floor() as usize;
        let last = ((viewport.offset + viewport.height - 1.) / ROW_HEIGHT).floor() as usize;
        let rows: Vec<String> = self.selection.rows().map(|row| row.to_string()).collect();
        let index = |row: Option<usize>| row.map_or(-1, |row| row as isize);
        let bounds = self.table_scroll.0.borrow().base_handle.bounds();
        format!(
            "rows={} anchor={} lead={} visible={first}..{} y={} view={},{} {}x{}",
            rows.join(","),
            index(self.selection.anchor()),
            index(self.selection.lead()),
            last.min(self.commits.len().saturating_sub(1)),
            viewport.offset,
            f32::from(bounds.origin.x),
            f32::from(bounds.origin.y),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height)
        )
    }

    /// `VcsLogGraphTable.performCopy`: each selected row (up to `MAX_SELECTED_COMMITS`) as its
    /// columns' values in view order with a space between them (the subject without its labels),
    /// a line for each row.
    fn copy_text(&self) -> String {
        let now = Local::now();
        self.selected_commits()
            .into_iter()
            .take(MAX_SELECTED_COMMITS)
            .map(|commit| {
                self.columns
                    .iter()
                    .map(|column| match column {
                        LogColumn::Commit => commit.subject.clone(),
                        LogColumn::Author => author_presentation(commit),
                        LogColumn::Date => pretty_date(commit.author_time, &now),
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The selected commits in the table's order (`getSelectedRows`).
    pub fn selected_commits(&self) -> Vec<&Commit> {
        self.selection.rows().filter_map(|row| self.commits.get(row)).collect()
    }

    /// The selected commits the log's actions take (`VcsLogUtil.MAX_SELECTED_COMMITS` of them),
    /// cloned.
    pub fn action_commits(&self) -> Vec<Commit> {
        self.selected_commits().into_iter().take(MAX_SELECTED_COMMITS).cloned().collect()
    }

    /// `GitCommitEditingActionBase.checkCommitsEditingAvailability` for the selected commits: a
    /// `HEAD` (`checkIsHeadBranch`), no merge commit among them (`checkNotMergeCommit`), and the
    /// first and the last of them in `HEAD` (`checkCommitsCanBeEdited`).
    pub fn commits_editable(&self) -> bool {
        let rows: Vec<usize> = self.selection.rows().collect();
        let (Some(&first), Some(&last)) = (rows.first(), rows.last()) else { return false };
        self.head.is_some()
            && rows.iter().all(|&row| self.commits.get(row).is_some_and(|commit| commit.parents.len() <= 1))
            && [first, last].iter().all(|row| self.on_current_branch.contains(row))
    }

    /// The selected commit while only one is.
    pub fn selected_commit(&self) -> Option<&Commit> {
        self.selection.single_row().and_then(|row| self.commits.get(row))
    }

    /// `Vcs.Log.GoToParent` and `GoToChild` (`GoToParentOrChildAction.getRowsToJump`): with one
    /// commit selected, its first parent or its first child among the shown commits, selected and
    /// centered (`jumpToGraphRow`).
    pub fn go_to_relative(&mut self, parent: bool, cx: &mut Context<Self>) {
        let Some(commit) = self.selected_commit().cloned() else { return };
        let target = if parent {
            commit.parents.first().and_then(|hash| self.commits.iter().position(|c| &c.hash == hash))
        } else {
            self.commits.iter().rposition(|c| c.parents.iter().any(|p| *p == commit.hash))
        };
        if let Some(row) = target {
            self.scroll_to_row(row);
            self.set_selection(ListSelection::single(row), cx);
        }
    }

    /// `VcsLogGraphTable.scrollToRowIndex` with `vcs.log.table.show.centered`: a view's worth of
    /// rows around the row brought into view, so that it shows in the middle, or the view at the
    /// table's end.
    fn scroll_to_row(&self, row: usize) {
        let mut viewport = self.table_viewport();
        let visible = viewport.visible_row_count();
        if visible <= 0 {
            viewport.scroll_rows_to_visible(row as isize, row as isize);
        } else {
            let last = self.commits.len() as isize - 1;
            let mut top = (row as isize - (visible - 1) / 2).max(0);
            let bottom = (top + visible - 1).min(last);
            if bottom == last {
                top = (bottom - visible + 1).max(0);
            }
            viewport.scroll_rows_to_visible(top, bottom);
        }
        self.set_table_offset(viewport.offset);
    }

    /// The commits table's rows in its viewport.
    fn table_viewport(&self) -> list_selection::Viewport {
        let handle = &self.table_scroll.0.borrow().base_handle;
        list_selection::Viewport {
            offset: -f32::from(handle.offset().y),
            height: f32::from(handle.bounds().size.height),
            row_height: ROW_HEIGHT,
            rows: self.commits.len(),
        }
    }

    fn set_table_offset(&self, offset: f32) {
        let handle = &self.table_scroll.0.borrow().base_handle;
        let x = handle.offset().x;
        handle.set_offset(point(x, px(-offset)));
    }

    /// A table action (`list_selection::perform`): a move, a page or an extension of the
    /// selection, with the view following.
    fn perform_table_action(&mut self, action: &str, cx: &mut Context<Self>) -> bool {
        let mut viewport = self.table_viewport();
        let mut selection = self.selection.clone();
        if !list_selection::perform(action, &mut selection, &mut viewport) {
            return false;
        }
        self.set_table_offset(viewport.offset);
        self.set_selection(selection, cx);
        true
    }

    /// The selection as a click on `row` changes it (`JTable.changeSelection`), the row brought
    /// into view.
    fn change_selection(&mut self, row: usize, toggle: bool, extend: bool, cx: &mut Context<Self>) {
        let mut viewport = self.table_viewport();
        let mut selection = self.selection.clone();
        list_selection::change_selection(&mut selection, &mut viewport, row, toggle, extend);
        self.set_table_offset(viewport.offset);
        self.set_selection(selection, cx);
    }

    fn set_selection(&mut self, selection: ListSelection, cx: &mut Context<Self>) {
        if self.selection != selection {
            self.selection = selection;
            self.selection_unseen = true;
            cx.notify();
        }
        self.selection_changed(cx);
    }

    /// The panels for the selected commits (`CommitDetailsLoader`, for the details and for the
    /// changes): a selection of the same commits changes nothing, as the listeners load nothing
    /// new for it. Commits loaded before show at once (`CommitDetailsGetter`'s cache, which
    /// answers within the same event); otherwise the panels empty (`setEmptySelection`) until
    /// all of them load.
    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        let hashes: Vec<String> = self.selected_commits().iter().map(|commit| commit.hash.clone()).collect();
        if hashes.is_empty() {
            // `onEmptySelection`, for a selection change that left nothing selected.
            if !self.shown.is_empty() {
                self.selection_emptied = true;
            }
            self.shown.clear();
            self.details.clear();
            self.details_requested = 0;
            self.show_changes(None, cx);
            self.changes_tree.update(cx, |tree, cx| tree.set_empty_text(Some("Select commit to view changes".into()), cx));
            return;
        }
        if hashes == self.shown {
            return;
        }
        self.shown = hashes.clone();
        cx.notify();
        let Some(repository) = self.repository.clone() else { return };
        let details: Vec<String> = hashes.iter().take(MAX_COMMITS_TO_LOAD).cloned().collect();
        let missing: Vec<String> = details.iter().filter(|hash| !self.details_cache.contains_key(*hash)).cloned().collect();
        if missing.is_empty() {
            self.show_details(&HashMap::new());
        } else {
            self.details.clear();
            let details_repository = repository.clone();
            let task = cx.background_spawn(async move {
                missing
                    .into_iter()
                    .filter_map(|hash| details_repository.commit_details(&hash).ok().map(|git| (hash, git)))
                    .collect::<Vec<_>>()
            });
            let requested = hashes.clone();
            cx.spawn(async move |this, cx| {
                let loaded = task.await;
                this.update(cx, |this, cx| {
                    for (hash, git) in &loaded {
                        this.cache_details(hash.clone(), git.clone());
                    }
                    if this.shown == requested {
                        this.show_details(&loaded.into_iter().collect());
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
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

    /// The details panels for the shown commits, up to `MAX_COMMITS_TO_LOAD`, from `loaded` or the
    /// cache (`VcsLogCommitSelectionListenerForDetails.onDetailsLoaded`); the panels kept from
    /// before keep their references' state (`rebuildPanel`), and the pane its scrolling.
    fn show_details(&mut self, loaded: &HashMap<String, jolt_git::CommitDetails>) {
        let rows: Vec<usize> = self.selection.rows().filter(|&row| row < self.commits.len()).take(MAX_COMMITS_TO_LOAD).collect();
        let details: Vec<commit_details::Details> = rows
            .iter()
            .filter_map(|&row| {
                let hash = &self.commits[row].hash;
                let git = loaded.get(hash).or_else(|| self.details_cache.get(hash))?.clone();
                Some(self.details_for(row, git))
            })
            .collect();
        self.details_refs.resize_with(details.len(), Default::default);
        for (refs, details) in self.details_refs.iter_mut().zip(&details) {
            refs.set_refs(&details.branches, &details.tags);
        }
        self.details = details;
        self.details_requested = self.shown.len();
        // The scroll pane keeps its view's position, within the new panels' height.
    }

    /// The changes browser for the shown commits, from `loaded` or the cache: one commit's own,
    /// several commits' merged (`VcsLogAsyncChangesTreeModel.createChangesState`).
    fn show_selected_changes(&mut self, loaded: &HashMap<String, Vec<jolt_git::Change>>, cx: &mut Context<Self>) {
        let mut per_commit: Vec<Vec<LogChange>> = self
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
    /// The changes' speed search texts, a change by its file name (`ChangesBrowserChangeNode`).
    fn fill_changes_search_texts(&self, nodes: &[stage_tree::Node]) {
        let root = self.repository.as_ref().map(|repository| repository.root().to_path_buf()).unwrap_or_default();
        stage_tree::fill_search_texts(&self.changes_search_texts, nodes, &root, &self.module, true);
    }

    fn show_changes(&mut self, changes: Option<Vec<LogChange>>, cx: &mut Context<Self>) {
        match changes {
            Some(changes) => {
                let git: Vec<jolt_git::Change> = changes.iter().map(LogChange::as_change).collect();
                let nodes = stage_tree::commit_changes(&git, &self.module, &self.root_name, self.grouping);
                let roots = stage_tree::tree_nodes(&nodes);
                self.fill_changes_search_texts(&nodes);
                self.selected_changes = Some(nodes);
                self.commit_changes = changes;
                self.changes_tree.update(cx, |tree, cx| {
                    tree.set_roots(roots, cx);
                    tree.expand_all(cx);
                });
                self.update_preview(cx);
            }
            None => {
                self.selected_changes = None;
                self.commit_changes = Vec::new();
                self.changes_tree.update(cx, |tree, cx| {
                    tree.set_roots(Vec::new(), cx);
                    tree.set_empty_text(None, cx);
                });
            }
        }
        cx.notify();
    }

    /// `ChangesTree.onGroupingChanged`: the tree built again with the new keys, keeping the
    /// selected objects (`KEEP_SELECTED_OBJECTS`): collapsed, then the changes under the nodes
    /// selected before selected again, which expands their folders.
    fn set_grouping(&mut self, grouping: stage_tree::Grouping, cx: &mut Context<Self>) {
        if self.grouping == grouping {
            return;
        }
        self.grouping = grouping;
        let Some(nodes) = self.selected_changes.as_deref() else { return };
        let selected: Vec<NodeId> = {
            let tree = self.changes_tree.read(cx);
            let mut ids = Vec::new();
            for node in tree.selection().into_iter().filter_map(|id| stage_tree::find(nodes, id)) {
                for file in node.all_files() {
                    let id = NodeId::File(stage_tree::Kind::Staged, file.kind, file.path.clone());
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
            ids
        };
        let git: Vec<jolt_git::Change> = self.commit_changes.iter().map(LogChange::as_change).collect();
        let nodes = stage_tree::commit_changes(&git, &self.module, &self.root_name, grouping);
        let roots = stage_tree::tree_nodes(&nodes);
        self.fill_changes_search_texts(&nodes);
        self.selected_changes = Some(nodes);
        self.changes_tree.update(cx, |tree, cx| {
            tree.set_roots(roots, cx);
            tree.collapse_all(cx);
            tree.select_many(selected, cx);
        });
        cx.notify();
    }

    /// The presentation settings' popup (`Vcs.Log.ChangesBrowser.PresentationSettings`): the
    /// grouping keys under `ChangesView.GroupBy`'s caption, then the layout's toggles under
    /// `Vcs.Log.LayoutConfiguration`'s.
    pub(crate) fn view_options_entries(&self, cx: &App) -> Vec<jolt_ui::list_popup::ListEntry> {
        use jolt_ui::list_popup::{ListEntry, ListItem};
        let toggle = |id: &str, text: &str, on: bool| {
            let mut item = ListItem::new(id.to_owned(), text.to_owned());
            item.shortcut = jolt_ui::popup_menu::ActionShortcuts::text(id, cx);
            if on { item.checked() } else { item }
        };
        vec![
            // ActionsBundle `group.ChangesView.GroupBy.text`.
            ListEntry::Header("Group By".into()),
            ListEntry::Item(toggle("ChangesView.GroupBy.Directory", "Directory", self.grouping.directory)),
            ListEntry::Item(toggle("ChangesView.GroupBy.Module", "Module", self.grouping.module)),
            // VcsLogBundle `group.Vcs.Log.LayoutConfiguration.separator.text`.
            ListEntry::Header("Layout".into()),
            ListEntry::Item(toggle("Vcs.Log.ShowDetailsAction", "Show Details", self.show_details)),
            ListEntry::Item(toggle("Vcs.Log.ShowDiffPreview", "Show Diff Preview", false).unported()),
        ]
    }

    /// A presentation setting chosen or its shortcut pressed: the grouping keys
    /// (`SetDirectoryChangesGroupingAction`, `SetModuleChangesGroupingAction`) and the details'
    /// visibility (`ShowDetailsAction`) toggle.
    pub(crate) fn toggle_view_option(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let mut grouping = self.grouping;
        match id {
            "ChangesView.GroupBy.Directory" => grouping.directory = !grouping.directory,
            "ChangesView.GroupBy.Module" => grouping.module = !grouping.module,
            "Vcs.Log.ShowDetailsAction" => {
                self.show_details = !self.show_details;
                cx.notify();
                return true;
            }
            _ => return false,
        }
        self.set_grouping(grouping, cx);
        true
    }

    /// Keeps a commit's loaded details and changes, up to `DETAILS_CACHE_SIZE` commits each.
    fn cache_details(&mut self, hash: String, git: jolt_git::CommitDetails) {
        if self.details_cache.len() >= DETAILS_CACHE_SIZE {
            self.details_cache.clear();
        }
        self.details_cache.insert(hash, git);
    }

    fn cache_changes(&mut self, hash: String, changes: Vec<jolt_git::Change>) {
        if self.changes_cache.len() >= DETAILS_CACHE_SIZE {
            self.changes_cache.clear();
        }
        self.changes_cache.insert(hash, changes);
    }

    /// What the details show of the commit in `row`: its references, branch types and tags apart,
    /// in the labels' order, and the branches that contain it.
    fn details_for(&self, row: usize, git: jolt_git::CommitDetails) -> commit_details::Details {
        let commit = &self.commits[row];
        let key = |r: &Ref| commit_details::LabelKey {
            name: r.name.clone(),
            kind: r.kind,
            head: false,
            current: self.current_branch.as_deref() == Some(r.name.as_str()),
        };
        let mut branches: Vec<commit_details::LabelKey> =
            self.refs.iter().filter(|r| r.target == commit.hash && r.kind != RefKind::Tag).map(key).collect();
        if self.head.as_deref() == Some(commit.hash.as_str()) {
            branches.push(commit_details::LabelKey { name: "HEAD".into(), kind: RefKind::LocalBranch, head: true, current: false });
        }
        branches.sort_by(commit_details::labels_cmp);
        let mut tags: Vec<commit_details::LabelKey> =
            self.refs.iter().filter(|r| r.target == commit.hash && r.kind == RefKind::Tag).map(key).collect();
        tags.sort_by(commit_details::labels_cmp);
        let details_ref = |label: &commit_details::LabelKey| commit_details::DetailsRef {
            name: label.name.clone(),
            color: if label.head {
                RefColor::Head
            } else {
                match label.kind {
                    RefKind::LocalBranch => RefColor::LocalBranch,
                    RefKind::RemoteBranch => RefColor::RemoteBranch,
                    RefKind::Tag => RefColor::Tag,
                }
            },
        };
        commit_details::Details {
            hash: commit.hash.clone(),
            author: commit.author.clone(),
            author_email: commit.author_email.clone(),
            author_time: commit.author_time,
            git,
            branches: branches.iter().map(details_ref).collect(),
            tags: tags.iter().map(details_ref).collect(),
            containing: Some(self.containing_branches(row)),
            containing_shown: true,
        }
    }

    /// `ContainingBranchesGetter.GraphTask`: the branch references (the head, local and remote
    /// branches) whose commits reach the commit in `row`, in the labels' order.
    fn containing_branches(&self, row: usize) -> Vec<String> {
        let rows: HashMap<&str, usize> = self.commits.iter().enumerate().map(|(row, commit)| (commit.hash.as_str(), row)).collect();
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); self.commits.len()];
        for (child, commit) in self.commits.iter().enumerate() {
            for parent in &commit.parents {
                if let Some(&parent) = rows.get(parent.as_str()) {
                    children[parent].push(child);
                }
            }
        }
        let mut reached = vec![false; self.commits.len()];
        let mut stack = vec![row];
        while let Some(next) = stack.pop() {
            if std::mem::replace(&mut reached[next], true) {
                continue;
            }
            stack.extend(children[next].iter().copied());
        }
        let reaches = |hash: &str| rows.get(hash).is_some_and(|&row| reached[row]);
        let mut branches: Vec<commit_details::LabelKey> = self
            .refs
            .iter()
            .filter(|r| r.kind != RefKind::Tag && reaches(&r.target))
            .map(|r| commit_details::LabelKey {
                name: r.name.clone(),
                kind: r.kind,
                head: false,
                current: self.current_branch.as_deref() == Some(r.name.as_str()),
            })
            .collect();
        if self.head.as_deref().is_some_and(reaches) {
            branches.push(commit_details::LabelKey { name: "HEAD".into(), kind: RefKind::LocalBranch, head: true, current: false });
        }
        branches.sort_by(commit_details::labels_cmp);
        branches.into_iter().map(|branch| branch.name).collect()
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
            if self.refs.iter().any(|r| r.kind == kind && r.name == name) {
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
            [(kind, name)] => self.refs.iter().find(|r| r.kind == *kind && r.name == *name).map(|r| r.target.clone()),
            [] if head => self.head.clone(),
            _ => None,
        };
        let Some(row) = target.and_then(|hash| self.commits.iter().position(|commit| commit.hash == hash)) else { return };
        self.scroll_to_row(row);
        self.set_selection(ListSelection::single(row), cx);
    }

    fn render_strip(&self, cx: &mut Context<Self>) -> AnyElement {
        // The actions' states for the tree's selection (`BranchesActionBase` and `RefActionBase`:
        // something selected; New Branch for HEAD or one branch, Delete for refs none of which
        // is current, Compare with Current for a branch that isn't, Navigate for one ref or HEAD).
        let (refs, head) = self.branch_selection(cx);
        let current =
            |(kind, name): &(RefKind, String)| *kind == RefKind::LocalBranch && self.current_branch.as_deref() == Some(name.as_str());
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
            .when(!self.remotes.is_empty(), |toolbar| {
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
                    .disabled(self.remotes.is_empty() || self.fetching)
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
        div().flex_none().w(px(STRIP_WIDTH)).h_full().flex().flex_col().child(toolbar).into_any_element()
    }

    /// The branches tree's structure (`BranchesTreeModel`): the current branch's node, then the
    /// local branches, the remote ones and the tags, branch names split into folders at `/`. The
    /// tree starts expanded.
    /// Builds the branches tree, filtered by the search field; returns the filter's best match.
    fn rebuild_branches(&mut self, cx: &mut Context<Self>) -> Option<(i32, String)> {
        let current = self.current_branch.iter().map(|name| (RefKind::LocalBranch, name.clone()));
        let favorites: HashSet<(RefKind, String)> = self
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
            let mut all: Vec<&str> = self.refs.iter().filter(|r| r.kind == kind).map(|r| r.name.as_str()).collect();
            // `BranchesDashboardUtil.getLocalBranches`: the current branch too, even before its
            // first commit makes it a ref.
            if kind == RefKind::LocalBranch
                && let Some(current) = self.current_branch.as_deref()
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
                let current = kind == RefKind::LocalBranch && self.current_branch.as_deref() == Some(name);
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
            let is_current = |name: &str| kind == RefKind::LocalBranch && self.current_branch.as_deref() == Some(name);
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
                .filter(|(_, name)| self.refs.iter().any(|r| r.name == *name))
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
                    .h(px(search_field::HEIGHT))
                    .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| this.branch_search_key(event, window, cx)))
                    .child(
                        SearchFieldWithExtension::new("Branch or tag")
                            .editor(self.branch_search.clone())
                            .when(self.branch_no_hits, |field| field.background(no_hits)),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.branches_tree.clone()))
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
            .h(px(TOOLBAR_ROW_HEIGHT))
            // `textEditor.addActionListener`: Enter applies the text.
            .on_action(cx.listener(|this, action: &jolt_ui::PerformAction, window, cx| {
                if action.id.as_ref() == "EditorEnter" && this.text_filter.read(cx).is_focused(window) {
                    this.apply_text_filter(cx);
                } else {
                    cx.propagate();
                }
            }))
            .child(
                SearchFieldWithExtension::new("Text or hash")
                    .editor(self.text_filter.clone())
                    .history(true)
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
        let main_height = filter_height.max(jolt_ui::action_toolbar::BUTTON_HEIGHT) + 2. * jolt_ui::action_toolbar::INSET_Y;
        let mut toolbar = ActionToolbar::new("log-filters").height(main_height);
        let mut items_width = 0.;
        for kind in FilterKind::ALL {
            let value = self.filter_value(kind);
            let width = jolt_ui::filter_component::FilterComponent::preferred_width(kind.name(), value.as_deref(), window, cx);
            items_width += width;
            let view = cx.entity().downgrade();
            toolbar = toolbar.custom(width, move |_, _| {
                let (popup_view, reset_view) = (view.clone(), view.clone());
                jolt_ui::filter_component::FilterComponent::new(SharedString::from(format!("log-filter-{}", kind.name())), kind.name())
                    .value(value.clone().map(SharedString::from))
                    .on_show_popup(move |bounds, window, cx| {
                        popup_view.update(cx, |this, cx| this.show_filter_popup(kind, bounds, window, cx)).ok();
                    })
                    .on_reset(move |_, cx| {
                        reset_view.update(cx, |this, cx| this.reset_filter(kind, cx)).ok();
                    })
                    .into_any_element()
            });
        }
        let main_width = 2. * jolt_ui::action_toolbar::INSET_X + items_width + jolt_ui::action_toolbar::BUTTON_WIDTH;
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
                .disabled(item.id == "Vcs.CherryPick" && self.selection.is_empty())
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
            .h(px(TOOLBAR_ROW_HEIGHT))
            .flex()
            .overflow_hidden()
            // `MigLayout`'s "center": each part centered in the row's height, a half pixel rounded
            // down the row.
            .child(text_filter)
            .child(
                div()
                    .mt(px(mig_center(TOOLBAR_ROW_HEIGHT, main_height)))
                    .flex_shrink(1. / main_width)
                    .flex_basis(px(main_width))
                    .min_w(px(MIN_TOOLBAR_WIDTH))
                    .child(toolbar),
            )
            .child(div().flex_1())
            .child(
                div()
                    .mt(px(mig_center(TOOLBAR_ROW_HEIGHT, jolt_ui::action_toolbar::HEIGHT)))
                    .flex_none()
                    .w(px(corner.preferred_width()))
                    .child(corner),
            )
            .into_any_element()
    }

    /// `VcsLogCommitsHighlighter.getStyle`: the current user's commits (`resolveCurrentUser`) in
    /// bold, unless they are the only user or the log is filtered by them alone
    /// (`isFilteredByCurrentUser`); in the New UI, with the author column shown, only in that
    /// column.
    fn highlights_author(&self, commit: &jolt_git::Commit) -> bool {
        let filtered_by_me = self.filters.user.as_ref().is_some_and(|values| values.iter().all(|value| value == log_filters::ME));
        !self.single_user && !filtered_by_me && self.my_users.contains(&log_filters::User::new(&commit.author, &commit.author_email))
    }

    /// A dynamic column's width from its data (`VcsLogGraphTable.getColumnWidthFromData`): the
    /// widest of its first rows' texts with a "*" after it, in the row's style
    /// (`VcsLogStringCellRenderer`), plus the cell's padding, and the New UI's gap for each outer
    /// side it is on as it's measured (`VcsLogNewUiTableCellRenderer.getAdjustedWidth`).
    fn column_width_from_data(&self, column: LogColumn, now: &chrono::DateTime<Local>, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        // `Font.BOLD` of the table font, as the cells draw it.
        let bold = gpui::Font { weight: FontWeight::SEMIBOLD, ..font.clone() };
        let size = theme.ui_font_size;
        let width =
            |text: &str, font: &gpui::Font| f32::from(jolt_ui::text_metrics::java_string_width(&format!("{text}*"), font, size, window));
        let rows = || self.commits.iter().take(MAX_ROWS_TO_CALC_WIDTH);
        let data = match column {
            LogColumn::Author => rows()
                .map(|commit| (author_presentation(commit), if self.highlights_author(commit) { &bold } else { &font }))
                .filter(|(author, _)| !author.is_empty())
                .map(|(author, font)| width(&author, font))
                .fold(0., f32::max),
            LogColumn::Date => rows().map(|commit| width(&pretty_date(commit.author_time, now), &font)).fold(0., f32::max),
            LogColumn::Commit => 0.,
        };
        let (left, right) = self.outer_sides(column);
        let gaps = if left { ADDITIONAL_GAP } else { 0. } + if right { ADDITIONAL_GAP } else { 0. };
        (data + CELL_PADDING).min(MAX_DYNAMIC_COLUMN_WIDTH) + gaps
    }

    /// Whether a column is the table's first and its last (`isLeftColumn`, `isRightColumn`), the
    /// sides that take the New UI's gap.
    fn outer_sides(&self, column: LogColumn) -> (bool, bool) {
        (self.columns.first() == Some(&column), self.columns.last() == Some(&column))
    }

    /// The columns' widths in view order for a table `table_width` wide
    /// (`updateDynamicColumnsWidth`): each dynamic column at its stored width, or as measured
    /// once from the data, and the commit column taking the rest; while a column is resized,
    /// the widths the resize gives.
    fn view_widths(&self, table_width: f32, window: &Window, cx: &App) -> Vec<f32> {
        if let Some(widths) = &self.resize_widths {
            return widths.clone();
        }
        let theme = cx.theme();
        let font_key = (theme.ui_font_family.clone(), theme.ui_font_size);
        let now = Local::now();
        let mut measured = self.measured_columns.borrow_mut();
        if measured.as_ref().is_none_or(|(key, _)| *key != font_key) {
            *measured = Some((font_key, HashMap::new()));
        }
        let (_, widths) = measured.as_mut().expect("just set");
        let mut dynamic = |column: LogColumn| {
            match self.column_widths.get(&column).copied().filter(|&width| width > 0. && width <= table_width) {
                Some(width) => width,
                // With no rows, a column keeps its width (`getColumnWidthFromData`'s
                // `getRowCount() <= 0`).
                None => match widths.get(&column).filter(|_| !self.stale_columns.borrow().contains(&column) || self.commits.is_empty()) {
                    Some(&width) => width,
                    None => {
                        let width = self.column_width_from_data(column, &now, window, cx);
                        // Measured once rows have loaded (`myInitializedColumns`).
                        if !self.commits.is_empty() {
                            widths.insert(column, width);
                            self.stale_columns.borrow_mut().remove(&column);
                        }
                        width
                    }
                },
            }
        };
        let mut view: Vec<f32> = self.columns.iter().map(|&column| if column.is_dynamic() { dynamic(column) } else { 0. }).collect();
        let others: f32 = view.iter().sum();
        if let Some(commit) = self.columns.iter().position(|&column| column == LogColumn::Commit) {
            view[commit] = (table_width - others).max(jolt_ui::table_header::MIN_COLUMN_WIDTH);
        }
        view
    }

    /// The rows' width: the table's, less an opaque scroll bar's.
    fn table_width(&self, cx: &App) -> f32 {
        let scroll = self.table_scroll.0.borrow().base_handle.clone();
        let overflows = scroll.max_offset().y > px(0.);
        let room = if overflows && self.table_scrollbar.read(cx).takes_space(cx) { jolt_ui::scrollbar::THICKNESS } else { px(0.) };
        f32::from(scroll.bounds().size.width - room).max(0.)
    }

    /// The columns as the drag over the rows sees them.
    fn column_specs(&self, window: &Window, cx: &App) -> (Vec<jolt_ui::table_header::ColumnSpec>, f32) {
        let width = self.table_width(cx);
        let specs = self
            .view_widths(width, window, cx)
            .into_iter()
            .map(|width| jolt_ui::table_header::ColumnSpec { width, movable: !self.commits.is_empty() })
            .collect();
        (specs, width)
    }

    /// A press over the rows (`InvisibleResizableHeader`'s `mousePressed`), and a double click
    /// on a dynamic column's edge (`MyMouseAdapter.mouseClicked`), which resets its width: the
    /// edge toward the commit column, which takes or gives the room.
    fn table_mouse_down(&mut self, event: &gpui::MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.graph_press = (event.click_count == 1).then_some(event.position);
        let origin = self.table_scroll.0.borrow().base_handle.bounds().origin;
        let (x, y) = (f32::from(event.position.x - origin.x), f32::from(event.position.y - origin.y));
        let (specs, width) = self.column_specs(window, cx);
        self.header_drag.press(&specs, width, x, y);
        if event.click_count == 2 {
            self.reset_column_width_at(x, &specs);
        }
        cx.notify();
    }

    fn reset_column_width_at(&mut self, x: f32, specs: &[jolt_ui::table_header::ColumnSpec]) {
        let Some(at) = jolt_ui::table_header::column_at(specs, x) else { return };
        let Some(commit) = self.columns.iter().position(|&column| column == LogColumn::Commit) else { return };
        let use_left = at > commit;
        let left = |index: usize| specs[..index].iter().map(|spec| spec.width).sum::<f32>();
        let on_border = |index: usize| {
            let edge = if use_left { left(index) } else { left(index) + specs[index].width };
            (edge - x).abs() <= BORDER_THICKNESS
        };
        // The point may be just past the edge, in the next column.
        let beside = jolt_ui::table_header::column_at(specs, x + if use_left { BORDER_THICKNESS } else { -BORDER_THICKNESS });
        let target = [Some(at), beside].into_iter().flatten().find(|&index| on_border(index) && self.columns[index].is_dynamic());
        if let Some(index) = target {
            // `resetColumnWidth`: no stored width, measured again where it now is (`forceReLayout`).
            let column = self.columns[index];
            self.column_widths.remove(&column);
            if let Some((_, measured)) = self.measured_columns.borrow_mut().as_mut() {
                measured.remove(&column);
            }
        }
    }

    /// A drag over the rows: the resized widths, stored for the dynamic columns as they change
    /// (`MyTableColumnModel.propertyChange`), or the moved column (`moveColumn`).
    fn table_mouse_drag(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.header_drag.gesture().is_none() {
            return;
        }
        let origin = self.table_scroll.0.borrow().base_handle.bounds().origin;
        let (x, y) = (f32::from(position.x - origin.x), f32::from(position.y - origin.y));
        let (specs, width) = self.column_specs(window, cx);
        match self.header_drag.drag(&specs, width, x, y) {
            Some(jolt_ui::table_header::Change::Widths(widths)) => {
                for (column, width) in self.columns.iter().zip(&widths) {
                    if column.is_dynamic() {
                        self.column_widths.insert(*column, *width);
                    }
                }
                self.resize_widths = Some(widths);
            }
            Some(jolt_ui::table_header::Change::Moved { from, to }) => {
                let column = self.columns.remove(from);
                self.columns.insert(to, column);
                // `DefaultTableColumnModel.moveColumn`: the column selection moves with its column.
                self.selected_column = self.selected_column.map(|lead| match lead {
                    lead if lead == from => to,
                    lead if from < lead && lead <= to => lead - 1,
                    lead if to <= lead && lead < from => lead + 1,
                    lead => lead,
                });
            }
            None => {}
        }
        cx.notify();
    }

    fn table_mouse_up(&mut self, cx: &mut Context<Self>) {
        if self.header_drag.gesture().is_some() {
            self.header_drag.release();
            self.resize_widths = None;
            cx.notify();
        }
    }

    /// A cell's renderer's preferred width (`getCellRendererAndBounds`): the commit column's
    /// graph, subject and labels (`RealCommitRendererComponent.getPreferredSize`), the others'
    /// text and padding, each with the New UI's gap on an outer side.
    fn cell_preferred_width(&self, index: usize, view: usize, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let width = |text: &str, font: &gpui::Font| f32::from(jolt_ui::text_metrics::java_string_width(text, font, size, window));
        let commit = &self.commits[index];
        let column = self.columns[view];
        let left = if view == 0 { ADDITIONAL_GAP } else { 0. };
        let right = if view + 1 == self.columns.len() { ADDITIONAL_GAP } else { 0. };
        let content = match column {
            LogColumn::Commit => {
                let graph = self.graph.get(index).map_or(0., |graph| graph_width(graph, self.recommended_width));
                let labels = self.ref_label(&commit.hash).map_or(0., |label| label_width(&label, window, cx));
                // `SimpleColoredComponent.getPreferredSize` counts its ipad and its border at both
                // sides, though the graph's padding places the text.
                let colored = 2. * (jolt_ui::colored_text::IPAD_LEFT + jolt_ui::colored_text::TEXT_BORDER);
                graph + width(&commit.subject, &font) + colored + labels
            }
            LogColumn::Author => {
                let bold = gpui::Font { weight: FontWeight::SEMIBOLD, ..font.clone() };
                width(&author_presentation(commit), if self.highlights_author(commit) { &bold } else { &font }) + CELL_PADDING
            }
            LogColumn::Date => width(&pretty_date(commit.author_time, &Local::now()), &font) + CELL_PADDING,
        };
        left + content + right
    }

    /// The mouse entered or left a cell (`AbstractExpandableItemsHandler.handleMouseEvent`): a
    /// new cell hides the hint, then after `SHOW_DELAY` shows its own if it is cut off.
    fn cell_hovered(&mut self, index: usize, view: usize, hovered: bool, window: &mut Window, cx: &mut Context<Self>) {
        let cell = (index, view);
        let next = if hovered {
            Some(cell)
        } else if self.expandable_key == Some(cell) {
            None
        } else {
            return;
        };
        if next == self.expandable_key {
            return;
        }
        self.expandable_selection_change(next, true, window, cx);
    }

    /// `handleSelectionChange`: no key, or one the handler can't take (turned off, or the table
    /// unfocused when only a focused table takes it), hides the hint; a new key hides the old
    /// one's; then after `SHOW_DELAY` the key's hint shows, drawn afresh.
    fn expandable_selection_change(
        &mut self,
        key: Option<(usize, usize)>,
        process_if_unfocused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // `isHandleSelectionEnabled`.
        let enabled = !self.expandable_disabled && (process_if_unfocused || self.table_focus.is_focused(window));
        if key.is_none() || !enabled {
            self.expandable_key = None;
            self.hide_expanded(cx);
            return;
        }
        if key != self.expandable_key {
            self.hide_expanded(cx);
        }
        self.expandable_key = key;
        self.schedule_expanded(window, cx);
    }

    /// `TableExpandableItemsHandler`'s selection listener (`updateSelection`): the selected cell,
    /// when one row and one column are selected, as the key, for a focused table only; and its
    /// focus listener: losing focus hides the hint (`onFocusLost`), gaining it shows the key's
    /// again (`updateCurrentSelection`).
    fn expandable_track_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.table_focus.is_focused(window);
        if focused != std::mem::replace(&mut self.table_was_focused, focused) {
            if focused {
                self.expandable_selection_change(self.expandable_key, true, window, cx);
            } else {
                self.expandable_key = None;
                self.hide_expanded(cx);
            }
        }
        if std::mem::take(&mut self.selection_unseen) {
            let key = self.selection.single_row().zip(self.selected_column);
            self.expandable_selection_change(key, false, window, cx);
        }
    }

    /// `handleSelectionChange`'s `updateAlarm`: the hovered cell's hint after `SHOW_DELAY`, if the
    /// mouse is still over it then.
    fn schedule_expanded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.expandable_key;
        if next.is_none() {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(jolt_ui::expandable_items::SHOW_DELAY).await;
            this.update_in(cx, |this, window, cx| {
                if this.expandable_key == next {
                    this.show_expanded(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// `GraphCommitCellRenderer.getTooltip`'s test for right-aligned labels: the point (in the
    /// cell's data) at or past the column's width less the labels' width. The data starts after
    /// the New UI's gap, so the area begins that much before the labels.
    fn on_labels(&self, row: usize, x: f32, window: &Window, cx: &App) -> bool {
        let Some(label) = self.ref_label(&self.commits[row].hash) else { return false };
        let Some(view) = self.columns.iter().position(|&column| column == LogColumn::Commit) else { return false };
        let width = self.view_widths(self.table_width(cx), window, cx)[view];
        width - label_width(&label, window, cx) <= x
    }

    /// A commit's references as its labels' tooltip lists them (`TooltipReferencesPanel`):
    /// sorted by `getLabelsOrderComparator`, the first `REFS_LIMIT`, grouped by type in their
    /// order; and how many more there are.
    fn tooltip_refs(&self, row: usize) -> (Vec<(RefColor, Vec<String>)>, usize) {
        const REFS_LIMIT: usize = 10;
        let hash = &self.commits[row].hash;
        let mut refs: Vec<commit_details::LabelKey> = self
            .refs
            .iter()
            .filter(|r| r.target == *hash)
            .map(|r| commit_details::LabelKey {
                name: r.name.clone(),
                kind: r.kind,
                head: false,
                current: self.current_branch.as_deref() == Some(r.name.as_str()),
            })
            .collect();
        if self.head.as_deref() == Some(hash.as_str()) {
            refs.push(commit_details::LabelKey { name: "HEAD".into(), kind: RefKind::LocalBranch, head: true, current: false });
        }
        refs.sort_by(commit_details::labels_cmp);
        let more = refs.len().saturating_sub(REFS_LIMIT);
        let mut groups: Vec<(RefColor, Vec<String>)> = Vec::new();
        for key in refs.into_iter().take(REFS_LIMIT) {
            let color = if key.head {
                RefColor::Head
            } else {
                match key.kind {
                    RefKind::LocalBranch => RefColor::LocalBranch,
                    RefKind::RemoteBranch => RefColor::RemoteBranch,
                    RefKind::Tag => RefColor::Tag,
                }
            };
            match groups.iter_mut().find(|(group, _)| *group == color) {
                Some((_, names)) => names.push(key.name),
                None => groups.push((color, vec![key.name])),
            }
        }
        (groups, more)
    }

    /// The tooltip's lines (`ReferencesPanel.update`): each reference with a comma unless it ends
    /// its group, the group's first with its type's tag (two when the group has several), the
    /// rest with room for two; then the rest label.
    fn refs_tooltip_lines(&self, row: usize) -> (Vec<TooltipLine>, bool) {
        let (groups, more) = self.tooltip_refs(row);
        let multiple = groups.iter().any(|(_, names)| names.len() > 1);
        let mut lines = Vec::new();
        for (color, names) in &groups {
            for (index, name) in names.iter().enumerate() {
                let ending = if index + 1 != names.len() { "," } else { "" };
                let icon = (index == 0).then_some((*color, if names.len() > 1 { 2 } else { 1 }));
                lines.push((icon, format!("{name}{ending}")));
            }
        }
        if more > 0 {
            lines.push((None, format!("... {more} more in details pane")));
        }
        (lines, multiple)
    }

    /// The tooltip's size (`VerticalFlowLayout.preferredLayoutSize` with gaps of `H_GAP` and
    /// `V_GAP`, inside `IdeTooltip`'s component border).
    fn refs_tooltip_size(&self, row: usize, window: &Window, cx: &App) -> (f32, f32) {
        let (lines, multiple) = self.refs_tooltip_lines(row);
        let theme = cx.theme();
        let size = theme.ui_font_size - px(1.);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let height = metrics.height as f32;
        let icon_width = label_icon_width(height, if multiple { 2 } else { 1 });
        let widest = lines
            .iter()
            // Copyable labels (`setCopyable`) lay their text out in an editor pane, whose preferred
            // width holds the caret.
            .map(|(_, text)| {
                icon_width
                    + TOOLTIP_ICON_TEXT_GAP
                    + f32::from(jolt_ui::text_metrics::java_string_width(text, &font, size, window))
                    + commit_details::CARET_WIDTH
            })
            .fold(0., f32::max);
        let (top, left, bottom, right) = TOOLTIP_BORDER;
        (widest + left + right + 2. * TOOLTIP_H_GAP, height * lines.len() as f32 + top + bottom)
    }

    /// The tooltip's content (`TooltipReferencesPanel`): a label a line, its tags on the
    /// tooltip's background, in the reference font and the tooltip's foreground.
    fn refs_tooltip(&self, row: usize, window: &Window, cx: &App) -> AnyElement {
        let (lines, multiple) = self.refs_tooltip_lines(row);
        let (width, total) = self.refs_tooltip_size(row, window, cx);
        let theme = cx.theme();
        let size = theme.ui_font_size - px(1.);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        let height = metrics.height as f32;
        let icon_width = label_icon_width(height, if multiple { 2 } else { 1 });
        let background = theme.color_or("ToolTip.background", 0x3C3F41);
        let foreground = theme.color_or("ToolTip.foreground", 0xBFBFBF);
        let gray = theme.color_or("Button.disabledText", 0x6F737A);
        let (top, left, _, _) = TOOLTIP_BORDER;
        let mut panel = div().relative().w(px(width)).h(px(total)).text_size(size);
        let count = lines.len();
        for (index, (icon, text)) in lines.into_iter().enumerate() {
            let y = top + height * index as f32;
            let rest = icon.is_none() && index + 1 == count && text.starts_with("... ");
            if let Some((color, tags)) = icon {
                let colors = vec![color.color(theme); tags];
                panel = panel.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| paint_label_icon(bounds.origin, height, &colors, background, window, cx),
                    )
                    .absolute()
                    .left(px(left + TOOLTIP_H_GAP))
                    .top(px(y))
                    .w(px(icon_width))
                    .h(px(height)),
                );
            }
            panel = panel.child(
                div()
                    .absolute()
                    .left(px(left + TOOLTIP_H_GAP + icon_width + TOOLTIP_ICON_TEXT_GAP))
                    .top(px(y))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(if rest { gray } else { foreground })
                    .child(text),
            );
        }
        panel.into_any_element()
    }

    /// The commit column's row under `position`, and the point in its data
    /// (`VcsLogGraphTable.getPointInCell`: from the cell's left after `getColumnDataRectLeft`'s
    /// New UI gap, and from the row's top), in whole points as AWT has them.
    fn point_in_commit_cell(&self, position: gpui::Point<Pixels>, window: &Window, cx: &App) -> Option<(usize, f32, f32)> {
        let view = self.columns.iter().position(|&column| column == LogColumn::Commit)?;
        let origin = self.table_scroll.0.borrow().base_handle.bounds().origin;
        let widths = self.view_widths(self.table_width(cx), window, cx);
        let left: f32 = widths[..view].iter().sum();
        let x = f32::from(position.x - origin.x).floor() - left;
        let y = f32::from(position.y - origin.y).floor() + self.table_viewport().offset;
        if x < 0. || x >= widths[view] || y < 0. {
            return None;
        }
        let row = (y / ROW_HEIGHT) as usize;
        if row >= self.commits.len() {
            return None;
        }
        let gap = if view == 0 { ADDITIONAL_GAP } else { 0. };
        Some((row, x - gap, y - row as f32 * ROW_HEIGHT))
    }

    /// `GraphCommitCellController.findPrintElement`: the graph's element under the point.
    fn graph_element_at(&self, row: usize, x: f32, y: f32, window: &Window) -> Option<GraphElement> {
        graph_element_at(self.graph.get(row)?, row, x, y, &GraphMetrics::new(window.scale_factor()))
    }

    /// The commits filtered by branches alone (`VisiblePackBuilder` matches no commits), so the
    /// graph is `CollapsedController`'s, whose clicks collapse; other filters make it
    /// `FilteredController`'s, which takes no actions.
    fn collapsible(&self) -> bool {
        self.applied_filter.trim().is_empty() && self.filters.user.is_none() && self.filters.date.is_none() && self.filters.paths.is_none()
    }

    /// The shown rows a fragment can't pass through (`PermanentGraphInfo.getBranchNodeIds`, the
    /// commits of `RefsModel.branches`: `HEAD`, local and remote branches).
    fn pinned_rows(&self) -> HashSet<usize> {
        let mut targets: HashSet<&str> = self.refs.iter().filter(|r| r.kind != RefKind::Tag).map(|r| r.target.as_str()).collect();
        targets.extend(self.head.as_deref());
        self.commits.iter().enumerate().filter(|(_, commit)| targets.contains(commit.hash.as_str())).map(|(row, _)| row).collect()
    }

    /// `CollapsedActionManager.getDottedEdge`, for a collapse's own edges (`isForDelegateGraph`):
    /// the element if it is one, else the first at the node.
    fn collapse_edge(&self, element: GraphElement) -> Option<(usize, usize)> {
        let mine = |up: usize, down: usize| {
            let (up, down) = (&self.commits[up].hash, &self.commits[down].hash);
            self.collapsed.edges.iter().any(|(a, b)| a == up && b == down)
        };
        let edge = match element {
            GraphElement::Edge(up, down, true) => Some((up, down)),
            GraphElement::Edge(..) => None,
            GraphElement::Node(node) => {
                let above = (0..node).find(|&up| self.graph_parents[up].contains(&(node, true))).map(|up| (up, node));
                above.or_else(|| self.graph_parents[node].iter().find(|(_, dotted)| *dotted).map(|&(down, _)| (node, down)))
            }
        }?;
        mine(edge.0, edge.1).then_some(edge)
    }

    /// `GraphCommitCellController.performMouseMove`: the pointer over the graph highlights what a
    /// click there would collapse or expand (`LINEAR_EXPAND_CASE`, `LINEAR_COLLAPSE_CASE` with
    /// `getPartLongFragment`), with the hand cursor; elsewhere nothing.
    fn graph_mouse_move(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // Other columns have no controller: the cursor goes back (`restoreCursor`), the graph
        // keeps what it highlights.
        let Some((row, x, y)) = self.point_in_commit_cell(position, window, cx) else {
            if std::mem::take(&mut self.graph_hand) {
                cx.notify();
            }
            // `IdeTooltipManager`'s mouse listener: a move where no tooltip is defined drops one
            // waiting to show and may hide the one showing (`hideCurrent`).
            self.label_tooltip.mouse_moved_away(position, |this: &mut Self| &mut this.label_tooltip, window, cx);
            return;
        };
        // `performMouseMove` with no graph element there: the labels' tooltip when the point is
        // on them and no cell shows expanded, else the tooltip may hide.
        if self.graph_element_at(row, x, y, window).is_none() {
            if self.expanded_cell.is_none() && self.on_labels(row, x, window, cx) {
                let size = self.refs_tooltip_size(row, window, cx);
                // `showTooltip`: the expandable items handler goes off, its hint with it, so the
                // cell doesn't expand under the labels while their tooltip shows.
                self.expandable_disabled = true;
                self.hide_expanded(cx);
                self.label_tooltip.show(row as u64, position, size, |this: &mut Self| &mut this.label_tooltip, window, cx);
            } else {
                self.label_tooltip.mouse_moved_away(position, |this: &mut Self| &mut this.label_tooltip, window, cx);
            }
        }
        let element = self.graph_element_at(row, x, y, window).filter(|_| self.collapsible());
        let (selection, hand) = match element {
            Some(element) => {
                if let Some((up, down)) = self.collapse_edge(element) {
                    (HashSet::from([up, down]), true)
                } else if let Some((up, down)) = self.lite_graph.part_long_fragment(element, &self.pinned_rows()) {
                    (self.lite_graph.middle_nodes(up, down, false), true)
                } else {
                    (HashSet::new(), false)
                }
            }
            None => (HashSet::new(), false),
        };
        if selection != self.graph_selection || hand != self.graph_hand {
            self.graph_selection = selection;
            self.graph_hand = hand;
            cx.notify();
        }
    }

    /// `GraphCommitCellController.performMouseClick`: a click on the graph expands the collapse
    /// there (`LINEAR_EXPAND_CASE`: the commits between its ends shown again) or collapses its
    /// linear fragment (`LINEAR_COLLAPSE_CASE` with `getLongFragment`: the commits inside hidden
    /// behind a dotted edge). The selection stays and the table doesn't scroll
    /// (`handleGraphAnswer`).
    fn graph_click(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.collapsible() {
            return;
        }
        let Some((row, x, y)) = self.point_in_commit_cell(position, window, cx) else { return };
        let Some(element) = self.graph_element_at(row, x, y, window) else { return };
        if let Some((up, down)) = self.collapse_edge(element) {
            let (up_hash, down_hash) = (self.commits[up].hash.clone(), self.commits[down].hash.clone());
            let all_rows: HashMap<&str, usize> =
                self.all_commits.iter().enumerate().map(|(row, commit)| (commit.hash.as_str(), row)).collect();
            let all_parents: Vec<Vec<(usize, bool)>> = self
                .all_commits
                .iter()
                .map(|commit| commit.parents.iter().filter_map(|parent| all_rows.get(parent.as_str()).map(|&row| (row, false))).collect())
                .collect();
            let (Some(&up), Some(&down)) = (all_rows.get(up_hash.as_str()), all_rows.get(down_hash.as_str())) else { return };
            let middle = log_graph::LiteGraph::new(&all_parents).middle_nodes(up, down, true);
            for row in middle {
                self.collapsed.hidden.remove(&self.all_commits[row].hash);
            }
            self.collapsed.edges.retain(|(a, b)| *a != up_hash || *b != down_hash);
        } else if let Some((up, down)) = self.lite_graph.long_fragment_of(element, &self.pinned_rows()) {
            let hidden: HashSet<String> =
                self.lite_graph.middle_nodes(up, down, true).into_iter().map(|row| self.commits[row].hash.clone()).collect();
            self.collapsed.edges.retain(|(a, b)| !hidden.contains(a) && !hidden.contains(b));
            self.collapsed.hidden.extend(hidden);
            self.collapsed.edges.push((self.commits[up].hash.clone(), self.commits[down].hash.clone()));
        } else {
            return;
        }
        self.show_commits(false, false, cx);
    }

    /// `doHandleSelectionChange`: the hint for the hovered cell when it is cut off, while the
    /// window is active (`noIntersections`) and no column is dragged or resized.
    fn show_expanded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((index, view)) = self.expandable_key else { return };
        // `isHandleSelectionEnabled`: not while the labels' tooltip has turned the handler off.
        if self.expandable_disabled {
            return;
        }
        // `getCellRect`: the hovered cell's own bounds. Until it has painted, those recorded are
        // another cell's, so the hint waits for the next frame.
        let bounds = match self.expandable_key_bounds.get() {
            Some((cell, bounds)) if cell == (index, view) => bounds,
            _ => {
                let next = self.expandable_key;
                cx.on_next_frame(window, move |this, window, cx| {
                    if this.expandable_key == next {
                        this.show_expanded(window, cx);
                    }
                });
                cx.notify();
                return;
            }
        };
        if index >= self.commits.len() || !window.is_window_active() || self.header_drag.gesture().is_some() || self.resize_widths.is_some()
        {
            return;
        }
        let width = self.cell_preferred_width(index, view, window, cx);
        // `VcsLogNewUiCellWrapper`: the outer columns' selection rounds (`Popup.Selection.arc`),
        // and the right one's is inset while hovered or selected.
        let outer = view == 0 || view + 1 == self.columns.len();
        let item = jolt_ui::expandable_items::ExpandedItem {
            cell: gpui::Bounds::new(bounds.origin, gpui::size(px(width), bounds.size.height)),
            visible_right: bounds.right(),
            arc: if outer { cx.theme().int("Popup.Selection.arc", 8) as f32 } else { 0. },
            inset_right: if view + 1 == self.columns.len() { SELECTION_INSET } else { 0. },
        };
        if !item.is_cut_off() {
            return;
        }
        self.expanded_cell = Some((index, view, width));
        let background = self.row_background(index, window, cx);
        // The cell as it is now, drawn by the hint without reading the log.
        let data = self.cell_data(index, view, window, cx);
        let painter: jolt_ui::expandable_items::ItemPainter =
            std::rc::Rc::new(move |window, cx| render_cell_data(&data, Some(width), window, cx));
        self.expandable.show(item, background, painter, window, cx);
        cx.notify();
    }

    /// `hideHint`.
    fn hide_expanded(&mut self, cx: &mut Context<Self>) {
        self.expandable.hide(cx);
        if self.expanded_cell.take().is_some() {
            cx.notify();
        }
    }

    /// The background a row's cells paint under their content (`VcsLogGraphTable.getStyle`): the
    /// selection's, focused or not, the hovered row's, the current branch's, or the table's.
    fn row_background(&self, index: usize, window: &Window, cx: &App) -> Hsla {
        let theme = cx.theme();
        if self.selection.contains(index) {
            return if self.table_focus.is_focused(window) {
                theme.color_chain(&["VersionControl.Log.Commit.selectionBackground", "List.selectionBackground"], 0x2E436E)
            } else {
                theme.color_chain(&["VersionControl.Log.Commit.selectionInactiveBackground", "List.selectionInactiveBackground"], 0x393B40)
            };
        }
        let current_branch = theme.color_or("VersionControl.Log.Commit.currentBranchBackground", 0x1D2336);
        let unselected =
            if self.on_current_branch.contains(&index) { current_branch } else { jolt_ui::current_theme::tool_window::background(theme) };
        if self.hovered_row == Some(index) {
            hovered_background(theme.color_opt("VersionControl.Log.Commit.hoveredBackground"), unselected)
        } else {
            unselected
        }
    }

    /// A cell's content (`VcsLogNewUiCellWrapper`: the outer columns hold the New UI's gap on their
    /// outer side, before or after the cell's renderer). Expanded to `expanded` (its renderer's
    /// preferred width, `ExpandedItemRendererComponentWrapper`), the content keeps that width
    /// rather than the cell's, its labels after its text.
    fn render_cell(&self, index: usize, view: usize, expanded: Option<f32>, window: &Window, cx: &App) -> AnyElement {
        render_cell_data(&self.cell_data(index, view, window, cx), expanded, window, cx)
    }

    /// What a cell's renderer draws, taken from the log: the hint draws a copy of it, so that its
    /// window never reads the log (GPUI runs an entity's window updates in the window that last
    /// drew it).
    fn cell_data(&self, index: usize, view: usize, window: &Window, cx: &App) -> CellData {
        let commit = self.commits[index].clone();
        let graph = self.graph.get(index).cloned();
        // `FromNodeIds.isSelected`: a node in the selection, an edge with both ends in it.
        let graph_selected = graph.as_ref().map_or((false, Vec::new()), |graph| {
            let selected = &self.graph_selection;
            let edges = graph.edges.iter().map(|edge| selected.contains(&edge.nodes.0) && selected.contains(&edge.nodes.1)).collect();
            (selected.contains(&index), edges)
        });
        let graph_width = graph.as_ref().map_or(0., |graph| graph_width(graph, self.recommended_width));
        CellData {
            view,
            count: self.columns.len(),
            column: self.columns[view],
            is_head: self.head.as_deref() == Some(commit.hash.as_str()),
            row_background: self.row_background(index, window, cx),
            is_me: self.highlights_author(&commit),
            subject_matches: self
                .highlight
                .as_ref()
                .map(|filter| filter.matching_ranges(&commit.subject))
                .filter(|ranges| !ranges.is_empty()),
            label: self.ref_label(&commit.hash),
            graph,
            graph_selected,
            graph_width,
            commit,
        }
    }
}

/// A cell's content, as `GitLogView::cell_data` takes it.
#[derive(Clone)]
struct CellData {
    view: usize,
    count: usize,
    column: LogColumn,
    commit: Commit,
    graph: Option<GraphRow>,
    graph_selected: (bool, Vec<bool>),
    graph_width: f32,
    is_head: bool,
    row_background: Hsla,
    is_me: bool,
    subject_matches: Option<Vec<std::ops::Range<usize>>>,
    label: Option<RefLabel>,
}

/// `GitLogView::render_cell` for a cell's data.
fn render_cell_data(data: &CellData, expanded: Option<f32>, window: &Window, cx: &App) -> AnyElement {
    {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let baseline = metrics.colored_component_baseline(ROW_HEIGHT as i32);
        let foreground = tree::foreground(theme);
        let merge_foreground = theme.color_or("VersionControl.Log.Commit.unmatchedForeground", 0x606060);
        let saturation = theme.float("VersionControl.Log.Graph.saturation", 0.4).clamp(0., 1.);
        let brightness = theme.float("VersionControl.Log.Graph.brightness", 0.65).clamp(0., 1.);
        let now = Local::now();
        let (view, count, commit) = (data.view, data.count, &data.commit);
        let graph = data.graph.clone();
        let graph_selected = data.graph_selected.clone();
        // `SimpleGraphCellPainter.MARK_COLOR`: `JBColor.BLACK`, the label's foreground in dark themes.
        let mark = if theme.is_dark() { theme.color_or("Label.foreground", 0xBBBBBB) } else { gpui::black() };
        let (graph_width, is_head, row_background, is_me) = (data.graph_width, data.is_head, data.row_background, data.is_me);
        let row_foreground = if commit.parents.len() > 1 { merge_foreground } else { foreground };
        let subject_matches = data.subject_matches.clone();

        let left_pad = if view == 0 { ADDITIONAL_GAP } else { 0. };
        let right_pad = if view + 1 == count { ADDITIONAL_GAP } else { 0. };
        let text = |value: SharedString, bold: bool| {
            div()
                .absolute()
                .left(px(CELL_INSET))
                .top(metrics.top_for_baseline(baseline))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(row_foreground)
                .when(bold, |text| text.font_weight(FontWeight::SEMIBOLD))
                .child(value)
                .into_any_element()
        };
        // The renderer between the gaps (`createWrappablePanel`'s `BorderLayout`).
        let inner = div().absolute().top_0().bottom_0().left(px(left_pad)).overflow_hidden();
        let inner = match expanded {
            Some(width) => inner.w(px(width - left_pad - right_pad)),
            None => inner.right(px(right_pad)),
        };
        match data.column {
            // `GraphCommitCellRenderer`: the graph, the subject after it, the labels at
            // the end.
            LogColumn::Commit => inner
                .children(graph.clone().map(|graph| {
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            paint_graph_row(&graph, is_head, &graph_selected, mark, bounds, row_background, saturation, brightness, window)
                        },
                    )
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(px(ELEMENT_WIDTH * 8.))
                    .h_full()
                }))
                .child(match subject_matches.clone() {
                    // `SpeedSearchUtil.applySpeedSearchHighlighting` with the text
                    // filter's matches (`vcs.log.filter.text.highlight.matches`).
                    Some(ranges) => {
                        let subject = &commit.subject;
                        let mut fragments = Vec::new();
                        let mut at = 0;
                        for range in ranges {
                            if range.start > at {
                                fragments.push(Fragment::new(subject[at..range.start].to_owned(), row_foreground));
                            }
                            fragments.push(Fragment::new(subject[range.clone()].to_owned(), row_foreground).search_match(true));
                            at = range.end;
                        }
                        if at < subject.len() {
                            fragments.push(Fragment::new(subject[at..].to_owned(), row_foreground));
                        }
                        div()
                            .absolute()
                            .left(px(graph_width - jolt_ui::colored_text::TEXT_BORDER))
                            .right_0()
                            .top_0()
                            .bottom_0()
                            .overflow_hidden()
                            .child(ColoredCell::new(ROW_HEIGHT).ipad(0., 0.).append_all(fragments))
                            .into_any_element()
                    }
                    None => div()
                        .absolute()
                        .left(px(graph_width))
                        .right_0()
                        .top(metrics.top_for_baseline(baseline))
                        .line_height(metrics.line_height())
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(row_foreground)
                        .child(commit.subject.clone())
                        .into_any_element(),
                })
                .children(data.label.clone().map(|label| render_label(label, row_background, window, cx)))
                .into_any_element(),
            LogColumn::Author => inner.child(text(author_presentation(commit).into(), is_me)).into_any_element(),
            LogColumn::Date => inner.child(text(pretty_date(commit.author_time, &now).into(), false)).into_any_element(),
        }
    }
}

impl GitLogView {
    fn render_rows(&self, range: std::ops::Range<usize>, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme();
        let current_branch = theme.color_or("VersionControl.Log.Commit.currentBranchBackground", 0x1D2336);
        let table_background = jolt_ui::current_theme::tool_window::background(theme);
        // `VcsLogGraphTable.getSelectionBackground`: focused or not.
        let selection = if self.table_focus.is_focused(window) {
            theme.color_chain(&["VersionControl.Log.Commit.selectionBackground", "List.selectionBackground"], 0x2E436E)
        } else {
            theme.color_chain(&["VersionControl.Log.Commit.selectionInactiveBackground", "List.selectionInactiveBackground"], 0x393B40)
        };
        let hovered = theme.color_opt("VersionControl.Log.Commit.hoveredBackground");
        // `VcsLogNewUiCellWrapper`: the selection, and the hover, as one rounded rectangle across
        // the row, `INSETS` in from its outer columns' outer sides, its arc the popup selection's.
        let selection_radius = px(theme.int("Popup.Selection.arc", 8) as f32 / 2.);
        let table_width = self.table_width(cx);
        let widths = self.view_widths(table_width, window, cx);
        let lefts: Vec<f32> = widths.iter().scan(0., |x, width| Some(std::mem::replace(x, *x + width))).collect();
        let resizing = self.resize_widths.is_some();
        let moving = self.header_drag.moving();
        let columns = self.columns.clone();
        let count = columns.len();
        range
            .map(|index| {
                let selected = self.selection.contains(index);
                // `VcsLogNewUiCellWrapper`: a selected row's corners round where its run of
                // selected rows starts and ends; a hovered one is a run of its own.
                let (round_top, round_bottom) = match if selected { self.selection.shape(index) } else { RowShape::Single } {
                    RowShape::Single => (true, true),
                    RowShape::Top => (true, false),
                    RowShape::Middle => (false, false),
                    RowShape::Bottom => (false, true),
                };
                let background = self.on_current_branch.contains(&index).then_some(current_branch);
                let unselected_background = background.unwrap_or(table_background);
                // `VcsLogGraphTable.getStyle`: a hovered row that isn't selected takes the hovered
                // background in every cell, the labels' too.
                let hover = hovered_background(hovered, unselected_background);
                let is_hovered = !selected && self.hovered_row == Some(index);
                let group = SharedString::from(format!("log-row-{index}"));
                let expanded = self.expanded_cell.filter(|(row, _, _)| *row == index);
                let cell = |view: usize| {
                    let width = expanded.filter(|(_, expanded_view, _)| *expanded_view == view).map(|(_, _, width)| width);
                    self.render_cell(index, view, width, window, cx)
                };
                let mut row = div()
                    .id(("log-row", index))
                    .group(group.clone())
                    // The table's hover is the mouse's (`TableHoverListener`): a key press leaves it.
                    .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        // Leaving a row clears the hover only if no other row has taken it.
                        let row = hovered.then_some(index);
                        if (*hovered || this.hovered_row == Some(index)) && this.hovered_row != row {
                            this.hovered_row = row;
                            cx.notify();
                        }
                    }))
                    .relative()
                    .h(px(ROW_HEIGHT))
                    .w_full()
                    .flex()
                    .when_some(background, |row, color| row.bg(color))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(SELECTION_INSET))
                            .right(px(SELECTION_INSET))
                            .when(round_top, |d| d.rounded_tl(selection_radius).rounded_tr(selection_radius))
                            .when(round_bottom, |d| d.rounded_bl(selection_radius).rounded_br(selection_radius))
                            .when(selected, |d| d.bg(selection))
                            .when(is_hovered, |d| d.bg(hover)),
                    );
                // The cells in the columns' order: the commit column takes the rest, unless a
                // resize gives every column its width.
                for view in 0..count {
                    let cell_div = div()
                        .id(("log-cell", index * 16 + view))
                        .relative()
                        .h_full()
                        .overflow_hidden()
                        // The expandable items handler follows the mouse alone: a key press leaves
                        // the cell under it its key.
                        .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
                        .on_hover(cx.listener(move |this, hovered: &bool, window, cx| this.cell_hovered(index, view, *hovered, window, cx)))
                        // Where the hovered cell is, for its hint.
                        .when(self.expandable_key == Some((index, view)), |cell| {
                            let bounds = self.expandable_key_bounds.clone();
                            cell.child(
                                canvas(move |area, _, _| bounds.set(Some(((index, view), area))), |_, _, _, _| {})
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full(),
                            )
                        });
                    let cell_div = if columns[view] == LogColumn::Commit && !resizing {
                        cell_div.flex_1().min_w_0()
                    } else {
                        cell_div.flex_none().w(px(widths[view]))
                    };
                    row = row.child(cell_div.child(cell(view)));
                }
                // `BasicTableUI.paintDraggedArea`: the moved column's place filled with the
                // viewport's background, and the column painted where the pointer has it, each
                // cell with its own background and its part of the selection (`SelectablePanel`:
                // the outer columns' parts inset and rounded on their outer side).
                if let Some((view, distance)) = moving.filter(|(view, _)| *view < count) {
                    let (left, width) = (lefts[view], widths[view]);
                    let (outer_left, outer_right) = (view == 0, view + 1 == count);
                    let piece = (selected || is_hovered).then(|| {
                        let color = if selected { selection } else { hover };
                        let mut piece = div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(if outer_left { SELECTION_INSET } else { 0. }))
                            .right(px(if outer_right { SELECTION_INSET } else { 0. }))
                            .bg(color);
                        if outer_left {
                            piece = piece
                                .when(round_top, |d| d.rounded_tl(selection_radius))
                                .when(round_bottom, |d| d.rounded_bl(selection_radius));
                        }
                        if outer_right {
                            piece = piece
                                .when(round_top, |d| d.rounded_tr(selection_radius))
                                .when(round_bottom, |d| d.rounded_br(selection_radius));
                        }
                        piece
                    });
                    row = row.child(div().absolute().top_0().h_full().left(px(left)).w(px(width)).bg(table_background)).child(
                        div()
                            .absolute()
                            .top_0()
                            .h_full()
                            .left(px(left + distance))
                            .w(px(width))
                            .overflow_hidden()
                            .bg(unselected_background)
                            .children(piece)
                            .child(cell(view)),
                    );
                }
                row.on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        window.focus(&this.table_focus, cx);
                        // On macOS a Ctrl press is the popup trigger: the menu shows for the
                        // selection as it is, which the table's handler leaves alone.
                        if cfg!(target_os = "macos") && event.modifiers.control {
                            this.selecting = None;
                            cx.emit(LogRequest::ContextMenu(event.position));
                            return;
                        }
                        // A press on the graph's elements leaves the selection for the click
                        // (`shouldChangeSelect`, `GraphCommitCellController.shouldSelectCell`).
                        if let Some((row, x, y)) = this.point_in_commit_cell(event.position, window, cx)
                            && this.graph_element_at(row, x, y, window).is_some()
                        {
                            this.selecting = None;
                            return;
                        }
                        // A press selects (`BasicTableUI.Handler.mousePressed`): the menu
                        // shortcut key toggles its row, Shift extends from the anchor.
                        let toggle = event.modifiers.secondary(cx);
                        this.selecting = Some(toggle);
                        // `changeSelection` also selects the pressed column.
                        let (specs, _) = this.column_specs(window, cx);
                        let origin = this.table_scroll.0.borrow().base_handle.bounds().origin;
                        let column = jolt_ui::table_header::column_at(&specs, f32::from(event.position.x - origin.x));
                        if std::mem::replace(&mut this.selected_column, column) != column {
                            this.selection_unseen = true;
                        }
                        this.change_selection(index, toggle, event.modifiers.shift, cx);
                    }),
                )
                // Moving with the button down extends the selection to the row under the pointer
                // (`mouseDragged`).
                .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    if event.pressed_button == Some(gpui::MouseButton::Left)
                        && let Some(toggle) = this.selecting
                        && this.selection.lead() != Some(index)
                    {
                        this.change_selection(index, toggle, true, cx);
                    }
                }))
                // `VcsLogGraphTable`'s popup (`Vcs.Log.ContextMenu`): a right press selects its row
                // unless several are selected (`JBTable.MyMouseListener`).
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        window.focus(&this.table_focus, cx);
                        this.selecting = None;
                        if this.selection.len() < 2 {
                            this.set_selection(ListSelection::single(index), cx);
                        }
                        cx.emit(LogRequest::ContextMenu(event.position));
                    }),
                )
                .into_any_element()
            })
            .collect()
    }

    fn render_table(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let scroll = self.table_scroll.0.borrow().base_handle.clone();
        // `VcsLogUiUtil.installScrollingAndProgress`: the table in a scroll pane with a
        // `ScrollableContentBorder` along the top, its line showing only while the table is
        // scrolled; an opaque scroll bar takes its width from the rows.
        let scrolled = scroll.offset().y < px(0.);
        let overflows = scroll.max_offset().y > px(0.);
        let room = if overflows && self.table_scrollbar.read(cx).takes_space(cx) { jolt_ui::scrollbar::THICKNESS } else { px(0.) };
        // VcsLogGraphTable is a JTable. Like BasicTableUI.paint, only build the
        // rows intersecting the clip, keeping the commit indices for selection.
        let table =
            uniform_list("log-table", self.commits.len(), cx.processor(|this, range, window, cx| this.render_rows(range, window, cx)))
                .track_scroll(&self.table_scroll)
                .size_full()
                .pr(room);
        // The hidden header's cursor over the rows (`BasicTableHeaderUI.mouseMoved`): resizing
        // within `RESIZE_AREA` of an edge between columns, as long as there are rows and the
        // edge isn't the table's right one; moving while a column is dragged.
        let table_width = self.table_width(cx);
        let widths = self.view_widths(table_width, window, cx);
        let zones: Vec<f32> = if self.commits.is_empty() || self.header_drag.gesture().is_some() {
            Vec::new()
        } else {
            widths
                .iter()
                .scan(0., |x, width| Some(std::mem::replace(x, *x + width) + width))
                .filter(|&edge| (table_width - edge).abs() > jolt_ui::table_header::RESIZE_AREA)
                .collect()
        };
        let cursor = if self.header_drag.resizing() {
            Some(gpui::CursorStyle::ResizeLeftRight)
        } else if self.header_drag.moving().is_some() {
            Some(gpui::CursorStyle::ClosedHand)
        } else if self.graph_hand {
            Some(gpui::CursorStyle::PointingHand)
        } else {
            None
        };
        // `VcsLogMainGraphTable.updateEmptyText`, in the table's `StatusText` above the center:
        // "Loading commits…" while the log loads (`MyProgressListener`); with no commits and no
        // filters, Commit Local Changes and its shortcut; with no commit matching the filters,
        // `VcsLogFilterUiEx.setCustomEmptyText`'s text with Reset Filters below it
        // (`appendResetFiltersActionToEmptyText`).
        let empty = self.commits.is_empty().then(|| {
            let owner = gpui::size(table_width, self.table_viewport().height);
            let lines = if self.loading {
                vec![jolt_ui::status_text::StatusLine::text("Loading commits\u{2026}", cx)]
            } else if !self.has_filters() {
                let mut link = jolt_ui::status_text::StatusLine::link(
                    "Commit local changes",
                    |window, cx| window.dispatch_action(Box::new(jolt_ui::PerformAction { id: "CheckinProject".into() }), cx),
                    cx,
                );
                if let Some(shortcut) = jolt_ui::popup_menu::ActionShortcuts::text("CheckinProject", cx) {
                    link = link.append_text(format!(" ({shortcut})"), cx);
                }
                vec![jolt_ui::status_text::StatusLine::text("No changes committed.", cx), link]
            } else {
                let weak = cx.entity().downgrade();
                vec![
                    jolt_ui::status_text::StatusLine::text("No commits matching filters", cx),
                    jolt_ui::status_text::StatusLine::link(
                        "Reset filters",
                        move |_, cx| {
                            weak.update(cx, |this, cx| this.clear_filters(cx)).ok();
                        },
                        cx,
                    ),
                ]
            };
            jolt_ui::status_text::status_lines(lines, owner, true, window, cx)
        });
        let view = cx.entity();
        // The table's keys (`TABLE_KEY_CONTEXT`'s keymap actions, then `ScrollingUtil`'s, then
        // the table's own), each context around the one before.
        let table = div()
            .id("log-table-focus")
            // `IdeTooltipManager`'s `MOUSE_EXITED`: leaving the table takes its tooltip away at once,
            // and drops one still waiting to show (`hideCurrent`'s `showRequests.tryEmit(null)`).
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                if !*hovered {
                    this.label_tooltip.hide_now(false, |this: &mut Self| &mut this.label_tooltip, window, cx);
                    // `mouseExited`: the expandable items handler goes back on.
                    this.expandable_disabled = false;
                }
            }))
            // `IdeTooltipManager`'s `MOUSE_PRESSED` (and `MOUSE_DRAGGED`): a press hides the tooltip.
            .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                this.label_tooltip.hide_now(true, |this: &mut Self| &mut this.label_tooltip, window, cx);
            }))
            .key_context(TABLE_KEY_CONTEXT)
            .track_focus(&self.table_focus)
            .on_action(cx.listener(|this, action: &jolt_ui::PerformAction, _, cx| {
                let handled = match action.id.as_ref() {
                    "Vcs.Log.GoToParent" => {
                        this.go_to_relative(true, cx);
                        true
                    }
                    "Vcs.Log.GoToChild" => {
                        this.go_to_relative(false, cx);
                        true
                    }
                    // The table is the copy provider (`VcsLogGraphTable.performCopy`).
                    "$Copy" if !this.selection.is_empty() => {
                        let text = this.copy_text();
                        jolt_ui::clipboard::write(text, cx);
                        true
                    }
                    id => list_selection::scrolling_action(id).is_some_and(|action| this.perform_table_action(action, cx)),
                };
                if !handled {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, key: &list_selection::TableKey, _, cx| {
                if !this.perform_table_action(&key.action, cx) {
                    cx.propagate();
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| {
                    this.selecting = None;
                    // `mouseClicked`: released where it was pressed, once.
                    if this.graph_press.take() == Some(event.position) && event.click_count == 1 {
                        this.graph_click(event.position, window, cx);
                    }
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.selecting = None;
                    this.graph_press = None;
                }),
            )
            // `MyMouseAdapter.mouseMoved`, with no button down, after `IdeTooltipManager` has seen
            // the move.
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                // `MyMouseAdapter.mouseMoved`: each move turns the expandable items handler back on;
                // the cell's hint comes back once the mouse moves off the labels, the handler having
                // forgotten the cell when it went off (`hideHint`).
                let was_disabled = std::mem::take(&mut this.expandable_disabled);
                if event.pressed_button.is_none() && this.label_tooltip.painted().is_some() {
                    this.label_tooltip.owner_mouse_moved(event.position, |this: &mut Self| &mut this.label_tooltip, window, cx);
                }
                if event.pressed_button.is_none()
                    && !this.commits.is_empty()
                    && !this.header_drag.resizing()
                    && this.header_drag.moving().is_none()
                {
                    this.graph_mouse_move(event.position, window, cx);
                }
                if was_disabled && !this.expandable_disabled {
                    this.schedule_expanded(window, cx);
                }
            }))
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| this.table_mouse_down(event, window, cx)),
            )
            .relative()
            .size_full()
            .when_some(cursor, |table, cursor| table.cursor(cursor))
            .child(table)
            .children(empty)
            .children(zones.into_iter().enumerate().map(|(i, edge)| {
                div()
                    .id(("log-column-edge", i))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(edge - jolt_ui::table_header::RESIZE_AREA))
                    .w(px(2. * jolt_ui::table_header::RESIZE_AREA))
                    .cursor(gpui::CursorStyle::ResizeLeftRight)
            }))
            // A column's drag follows the pointer past the table too. Listened for whenever the
            // table draws, not only once a frame has drawn with a drag under way: a quick click
            // (a trackpad tap) releases before the next frame, and the drag would never end.
            .map(|table| {
                table.child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            let moved = view.clone();
                            window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, window, cx| {
                                if phase == gpui::DispatchPhase::Bubble && event.pressed_button == Some(gpui::MouseButton::Left) {
                                    moved.update(cx, |this, cx| this.table_mouse_drag(event.position, window, cx));
                                }
                            });
                            let released = view.clone();
                            window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, cx| {
                                if phase == gpui::DispatchPhase::Bubble {
                                    released.update(cx, |this, cx| this.table_mouse_up(cx));
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            });
        let table = div()
            .key_context(list_selection::TABLE_KEY_CONTEXT)
            .size_full()
            .child(div().key_context(list_selection::SCROLLING_KEY_CONTEXT).size_full().child(table));
        jolt_ui::scrollbar::vertical_pane(table, &scroll, &self.table_scrollbar, cx)
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(if scrolled { theme.color_or("Borders.color", 0x323232) } else { gpui::transparent_black() })
            .into_any_element()
    }

    /// The commit details (`CommitDetailsListPanel`): a panel for each shown commit, one above the
    /// other with a line between them (`rebuildPanel`) and the overflow label after them, in a
    /// scroll pane, wrapped to the pane's width less a shown scroll bar's; or the empty text with
    /// no commit selected.
    fn render_commit_details(&self, size: gpui::Size<Pixels>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // `CommitDetailsListPanel`'s `StatusText`, shown above the center while no commit is shown:
        // `vcs.log.commit.details.status` at first, and
        // `vcs.log.changes.details.no.commits.selected.status` once a selection change leaves
        // nothing selected (`VcsLogCommitSelectionListenerForDetails.onEmptySelection`).
        if self.details.is_empty() {
            let owner = size.map(f32::from);
            let text = if self.selection_emptied { "No commits selected" } else { "Commit details" };
            let empty = self.selection.is_empty().then(|| jolt_ui::status_text::status_text(text.into(), owner, true, window, cx));
            return div().relative().size_full().children(empty).into_any_element();
        }
        // `CommitDetailsPanel`'s toolbar holds only internal actions and the signature statuses,
        // which Jolt doesn't show: with nothing in it, it takes no room.
        let width = f32::from(size.width);
        let (panel, height) = self.render_details_list(width, window, cx);
        // The vertical bar shows while the panels overflow: an opaque one narrows the viewport,
        // and the view leaves an overlay one its width too (`OverlayScrollBarGapBorder`).
        let overflows = height > f32::from(size.height);
        let room = if overflows { f32::from(jolt_ui::scrollbar::THICKNESS) } else { 0. };
        let (panel, _) = if room > 0. { self.render_details_list(width - room, window, cx) } else { (panel, height) };
        let content = div().id("log-commit-details").size_full().overflow_y_scroll().track_scroll(&self.details_scroll).child(panel);
        jolt_ui::scrollbar::vertical_pane(content, &self.details_scroll, &self.details_scrollbar, cx).size_full().into_any_element()
    }

    /// The details panels in `width` (`VerticalFlowLayout` filling the width), each after the
    /// first below a `SeparatorComponent` (a line of `OnePixelDivider.background`), and, when more
    /// commits are selected than show, the overflow label (`showOverflowLabelIfNeeded`: the
    /// commit metadata's font, `SIDE_BORDER` from the left, below a line); and their height.
    fn render_details_list(&self, width: f32, window: &Window, cx: &App) -> (AnyElement, f32) {
        let divider = cx.theme().color_or("OnePixelDivider.background", 0x26282C);
        let line = || div().flex_none().w_full().h(px(1.)).bg(divider);
        let mut list = div().flex().flex_col().w(px(width));
        let mut height = 0.;
        for (index, (details, refs)) in self.details.iter().zip(&self.details_refs).enumerate() {
            if index > 0 {
                list = list.child(line());
                height += 1.;
            }
            let (panel, panel_height) = commit_details::render(details, refs, width, window, cx);
            list = list.child(panel);
            height += panel_height;
        }
        if self.details_requested > MAX_COMMITS_TO_LOAD {
            let theme = cx.theme();
            let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
            // VcsLogBundle `vcs.log.details.showing.selected.commits`.
            let text = format!("(showing {MAX_COMMITS_TO_LOAD} of {} selected commits)", self.details_requested);
            let label_height = metrics.height;
            list = list.child(line()).child(
                div().relative().flex_none().h(px(label_height as f32)).child(
                    div()
                        .absolute()
                        .left(px(commit_details::SIDE_BORDER))
                        .top(metrics.top_for_baseline(metrics.label_baseline(0, label_height)))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .text_color(theme.color_or("Label.foreground", 0xDFE1E5))
                        .child(text),
                ),
            );
            height += 1. + label_height as f32;
        }
        (list.into_any_element(), height)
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
            cx.emit(crate::commit_view::PreviewChange(chain, index));
        }
    }

    /// The chain Show Diff opens.
    fn diff_chain(&self, cx: &App) -> Option<(Vec<crate::change_diff::ChangeRequest>, usize)> {
        let repository = self.repository.as_ref()?;
        let nodes = self.selected_changes.as_deref()?;
        let paths = |node: &stage_tree::Node| node.all_files().into_iter().map(|file| file.path.clone()).collect::<Vec<_>>();
        let all: Vec<PathBuf> = nodes.iter().flat_map(paths).collect();
        let tree = self.changes_tree.read(cx);
        let selected: Vec<&stage_tree::Node> = tree.selection().into_iter().filter_map(|id| stage_tree::find(nodes, id)).collect();
        // `selected(tree).userObjects()`: each change once, in the tree's order.
        let mut entries: Vec<PathBuf> = Vec::new();
        for path in selected.iter().flat_map(|node| paths(node)) {
            if !entries.contains(&path) {
                entries.push(path);
            }
        }
        let (list, index) = if entries.len() > 1 || (!entries.is_empty() && all.len() <= entries.len()) {
            (entries, 0)
        } else {
            let index = entries.first().and_then(|path| all.iter().position(|p| p == path)).unwrap_or(0);
            (all, index)
        };
        let chain: Vec<_> = list
            .iter()
            .filter_map(|path| self.commit_changes.iter().find(|change| change.as_change().path == *path))
            .map(|change| crate::change_diff::ChangeRequest::revisions(repository.root(), change))
            .collect();
        (!chain.is_empty()).then(|| (chain, index.min(list.len().saturating_sub(1))))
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
            let mut files: Vec<&Path> = Vec::new();
            if let Some(nodes) = self.selected_changes.as_deref() {
                for node in tree.selection().into_iter().filter_map(|id| stage_tree::find(nodes, id)) {
                    for file in node.all_files() {
                        if !files.contains(&file.path.as_path()) {
                            files.push(&file.path);
                        }
                    }
                }
            }
            (!tree.rows().is_empty(), files.len())
        };
        let change_selected = selected_changes > 0;
        let has_changes = self.selected_changes.as_ref().is_some_and(|nodes| !nodes.is_empty());
        let toolbar = ActionToolbar::new("log-changes-toolbar")
            .height(36.)
            .button(
                ActionButton::new("log-diff", "expui/vcs/diff.svg")
                    .action("Diff.ShowDiff", None)
                    .disabled(!(change_selected || has_changes))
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
            .when(self.selected_changes.is_some(), |toolbar| {
                toolbar.button(
                    ActionButton::new("log-history", "expui/general/history.svg")
                        .action("Vcs.ShowHistoryForRevision", None)
                        .disabled(selected_changes != 1)
                        .unported(),
                )
            })
            // `Vcs.Log.ChangesBrowser.PresentationSettings`, a popup group: its button has the
            // dropdown mark, and its popup shows under it (`showUnderneathOf`: 2 in from its left).
            .button(
                ActionButton::new("log-view-options", "expui/general/show.svg")
                    .action("ChangesView.ViewOptions", None)
                    .dropdown(true)
                    .on_click_bounds(move |bounds, _, cx| {
                        let position = point(bounds.left() + px(2.), bounds.bottom());
                        options.update(cx, |_, cx| cx.emit(LogRequest::ViewOptions(position))).ok();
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
        // The grouping keys' shortcuts, bound where the changes tree has the focus.
        let changes = div().key_context(CHANGES_KEY_CONTEXT).size_full().child(changes).on_action(cx.listener(
            |this, action: &jolt_ui::PerformAction, _, cx| {
                if !this.toggle_view_option(&action.id, cx) {
                    cx.propagate();
                }
            },
        ));
        let browser = div().size_full().flex().flex_col().child(toolbar).child(div().flex_1().min_h_0().pt(px(1.)).child(changes));
        // `ShowDetailsAction` off: the changes take the details' place too.
        if !self.show_details {
            return browser.into_any_element();
        }
        Splitter::new(
            "log-details-splitter",
            true,
            DETAILS_PROPORTION,
            browser,
            jolt_ui::size_aware(cx.processor(|this, size, window, cx| this.render_commit_details(size, window, cx))),
        )
        .into_any_element()
    }
}

impl Render for GitLogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let divider = theme.color_or("OnePixelDivider.background", 0x26282C);
        let info = window_theme::info_foreground(theme);
        if self.repository.is_none() || self.error.is_some() {
            let text = self.error.clone().unwrap_or_else(|| "No commits".into());
            return div().size_full().flex().items_center().justify_center().text_color(info).child(text).into_any_element();
        }
        self.expandable_track_selection(window, cx);
        let strip = self.render_strip(cx);
        let branches = self.render_branches(cx);
        let filters = self.render_filters(window, cx);
        let table = self.render_table(window, cx);
        let details = self.render_details(cx);
        // The strip, then the branches (their panel's own line at the left, `SideBorder.LEFT`)
        // split from the log, whose table is split from the details.
        let branches = div()
            .size_full()
            .flex()
            .child(div().flex_none().w(px(1.)).h_full().bg(divider))
            .child(div().flex_1().min_w_0().child(branches));
        let log = div().size_full().flex().flex_col().child(filters).child(table);
        let tooltip = self
            .label_tooltip
            .painted()
            .filter(|&row| (row as usize) < self.commits.len())
            .map(|row| self.refs_tooltip(row as usize, window, cx))
            .and_then(|content| self.label_tooltip.render(content, window, cx));
        let log = log.children(tooltip);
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

/// The label at the subject cell's right end (`LabelPainter.paint`, right-aligned): 4 pixels in,
/// the tags icon, a pixel, the name in the reference font (the label font a point smaller), and
/// 4 pixels, over the row's background so it covers the subject's end.
/// A reference label's width (`VcsLogLabelPainter.getSize`), as [`render_label`] lays it out.
fn label_width(label: &RefLabel, window: &Window, cx: &App) -> f32 {
    const LEFT_PADDING: f32 = 4.;
    const RIGHT_PADDING: f32 = 4.;
    const ICON_TEXT_PADDING: f32 = 1.;
    let theme = cx.theme();
    let size = theme.ui_font_size - px(1.);
    let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
    let icon_width = label_icon_width(metrics.height as f32, label.colors.len());
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let text_width = if label.name.is_empty() {
        0.
    } else {
        ICON_TEXT_PADDING + f32::from(jolt_ui::text_metrics::java_string_width(&label.name, &font, size, window))
    };
    LEFT_PADDING + icon_width + text_width + RIGHT_PADDING
}

fn render_label(label: RefLabel, background: Hsla, window: &Window, cx: &App) -> AnyElement {
    const LEFT_PADDING: f32 = 4.;
    const RIGHT_PADDING: f32 = 4.;
    const ICON_TEXT_PADDING: f32 = 1.;
    let theme = cx.theme();
    let size = theme.ui_font_size - px(1.);
    let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
    // `calculatePresentation`: the icon is as tall as the font.
    let icon_size = metrics.height as f32;
    let icon_width = label_icon_width(icon_size, label.colors.len());
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let text_width = if label.name.is_empty() {
        0.
    } else {
        ICON_TEXT_PADDING + f32::from(jolt_ui::text_metrics::java_string_width(&label.name, &font, size, window))
    };
    let width = LEFT_PADDING + icon_width + text_width + RIGHT_PADDING;
    let colors: Vec<Hsla> = label.colors.iter().map(|color| color.color(theme)).collect();
    let foreground = theme.color_or("VersionControl.Log.Commit.Reference.foreground", 0x909090);
    let baseline = metrics.colored_component_baseline(ROW_HEIGHT as i32);
    let icon_y = ((ROW_HEIGHT - icon_size) / 2.).floor();
    div()
        .absolute()
        .top_0()
        .right_0()
        .w(px(width))
        .h_full()
        .bg(background)
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let origin = point(bounds.origin.x + px(LEFT_PADDING), bounds.origin.y + px(icon_y));
                    paint_label_icon(origin, icon_size, &colors, background, window, cx);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .when(!label.name.is_empty(), |label_div| {
            label_div.child(
                div()
                    .absolute()
                    .left(px(LEFT_PADDING + icon_width + ICON_TEXT_PADDING))
                    .top(metrics.top_for_baseline(baseline))
                    .line_height(metrics.line_height())
                    .text_size(size)
                    .whitespace_nowrap()
                    .text_color(foreground)
                    .child(label.name),
            )
        })
        .into_any_element()
}

/// `LabelIcon.getWidth`: a tag for the first color and 2 units (of 6.25 to the height) for each
/// more.
pub(crate) fn label_icon_width(size: f32, count: usize) -> f32 {
    let scale = size / 6.25;
    ((6.25 + 2. * (count.max(1) - 1) as f32) * scale).round()
}

/// `LabelIcon.paintTagsForNewUi`: the tags from the last color to the first, each one further
/// right, a background colored tag cutting the outline between two, the front one with a dot.
pub(crate) fn paint_label_icon(
    origin: gpui::Point<Pixels>,
    size: f32,
    colors: &[Hsla],
    background: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let scale = size / 6.25;
    let count = colors.len();
    let width = label_icon_width(size, count);
    // Room for the strokes' caps past the icon's edges.
    let clip = Bounds::new(point(origin.x - px(2.), origin.y - px(2.)), gpui::size(px(width + 4.), px(size + 4.)));
    for i in 0..count {
        let color = colors[count - 1 - i];
        paint_tag(origin, scale * 2. * i as f32, i == count - 1, background, color, size, clip, window, cx);
        if i != count - 1 {
            let x0 = scale * 2. * i as f32 + 2. * scale - 2f32.sqrt();
            paint_tag(origin, x0, false, background, background, size, clip, window, cx);
        }
    }
}

/// `TagPainter.paintTag`: the tag outline of `expui/vcs/currentBranch.svg` scaled to `size`,
/// filled with the background and drawn in the tag's color with round caps and joins, and an
/// optional dot. `LabelIcon` paints with `STROKE_NORMALIZE` (`GraphicsUtil.setupAAPainting`).
#[allow(clippy::too_many_arguments)]
fn paint_tag(
    origin: gpui::Point<Pixels>,
    offset: f32,
    dot: bool,
    background: Hsla,
    color: Hsla,
    size: f32,
    clip: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    use jolt_ui::java2d::{Paint, Segment, Stroke, ellipse, paint_path};
    let s = size / 16.;
    let (ox, oy) = (f32::from(origin.x), f32::from(origin.y));
    let at = |x: f32, y: f32| (ox + x * s + offset, oy + y * s);
    let line = |x: f32, y: f32| {
        let (x, y) = at(x, y);
        Segment::Line(x, y)
    };
    let curve = |[x1, y1, x2, y2, x3, y3]: [f32; 6]| {
        let ((a, b), (c, d), (e, f)) = (at(x1, y1), at(x2, y2), at(x3, y3));
        Segment::Cubic([a, b, c, d, e, f])
    };
    let start = at(13.4495, 7.5001);
    let outline = [
        Segment::Move(start.0, start.1),
        line(7.01028, 13.9394),
        curve([6.81502, 14.1347, 6.49843, 14.1347, 6.30317, 13.9394]),
        line(2.06053, 9.69679),
        curve([1.86527, 9.50152, 1.86527, 9.18494, 2.06053, 8.98968]),
        line(8.49978, 2.55035),
        curve([8.61106, 2.43907, 8.76824, 2.38667, 8.92404, 2.40893]),
        line(12.6363, 2.93926),
        curve([12.8563, 2.97069, 13.0292, 3.14354, 13.0606, 3.36352]),
        line(13.5909, 7.07584),
        curve([13.6132, 7.23163, 13.5608, 7.38882, 13.4495, 7.5001]),
        Segment::Close,
    ];
    let paint =
        Paint { fill: Some(background), stroke: Some(Stroke::new(color, s).round()), normalize: jolt_ui::java2d::StrokeControl::Normalize };
    paint_path(&outline, paint, clip, window, cx);
    if dot {
        // `oval(offset, scale, 1, 10.5, 5.5)`.
        let (x, y) = at(10.5 - 1., 5.5 - 1.);
        let paint = Paint { fill: Some(color), stroke: None, normalize: jolt_ui::java2d::StrokeControl::Normalize };
        paint_path(&ellipse(x, y, 2. * s, 2. * s), paint, clip, window, cx);
    }
}

/// `SimpleGraphCellPainter.MyPainter`'s sizes for a row: `PaintParameters`' values for the row
/// height, aligned to whole device pixels (`PaintUtil.alignToInt`, rounding down, odd where the
/// painter asks for it).
struct GraphMetrics {
    element_width: f32,
    element_center: f32,
    row_center: f32,
    line: f32,
    circle_diameter: f32,
    circle_radius: f32,
    /// A highlighted element's line and circle (`selectedLineThickness`, `selectedCircleDiameter`).
    selected_line: f32,
    selected_circle_diameter: f32,
    selected_circle_radius: f32,
    /// `HeadNodePainter`: the outer circle and the rings' width, and the highlighted outer circle.
    head_diameter: f32,
    head_radius: f32,
    head_delta: f32,
    selected_head_diameter: f32,
    selected_head_radius: f32,
}

impl GraphMetrics {
    fn new(scale: f32) -> Self {
        let align = |value: f32, odd: bool| {
            let mut device = (value * scale).floor();
            if odd && device % 2. == 0. {
                device -= 1.;
            }
            device / scale
        };
        let scaled = |value: f32| value * ROW_HEIGHT / 22.;
        let circle_diameter = align(2. * scaled(4.), true);
        let head_diameter = align(2. * scaled(4. + 2.), true);
        let line = align(scaled(1.5), true).max(1. / scale);
        // `SELECT_THICK_LINE`, at least a device pixel wider on each side than the line.
        let selected_line = align(scaled(2.5), true).max(line + 2. / scale);
        let selected_circle_diameter = circle_diameter + selected_line - line;
        let selected_head_diameter = head_diameter + selected_line - line;
        Self {
            element_width: align(scaled(16.), true),
            element_center: align(scaled(16.) / 2., false),
            row_center: align(ROW_HEIGHT / 2., true),
            line,
            circle_diameter,
            circle_radius: align(circle_diameter / 2., false),
            selected_line,
            selected_circle_diameter,
            selected_circle_radius: align(selected_circle_diameter / 2., false),
            head_diameter,
            head_radius: align(head_diameter / 2., false),
            head_delta: align(scaled(2.), false),
            selected_head_diameter,
            selected_head_radius: align(selected_head_diameter / 2., false),
        }
    }
}

/// The stretches of a dotted line `length` long that Java2D strokes (`getDashedStroke` with
/// `getDashLength` for an edge `edge_length` long): the dash array of the dash and a space of half
/// the row's height less 2, from half a dash in (the dash phase).
fn dashes(length: f32, edge_length: f32) -> Vec<(f32, f32)> {
    let space = ROW_HEIGHT / 2. - 2.;
    let count = (edge_length / ROW_HEIGHT).floor().max(1.);
    let dash = edge_length / count - space;
    let mut stretches = Vec::new();
    let mut start = -dash / 2.;
    while start < length && dash > 0. {
        let (a, b) = (start.max(0.), (start + dash).min(length));
        if b > a {
            stretches.push((a, b));
        }
        start += dash + space;
    }
    stretches
}

/// `SimpleGraphCellPainter.getElementUnderCursor`: the row's node when the point is within its
/// circle (`isOverNode`), else the first edge half it is on (`isOverEdge`: the way to the half's
/// ends through the point at most a line's width longer than the half).
fn graph_element_at(row: &GraphRow, index: usize, x: f32, y: f32, m: &GraphMetrics) -> Option<GraphElement> {
    let center = |position: usize| f64::from(m.element_width * position as f32 + m.element_center);
    let (x, y, row_center) = (f64::from(x), f64::from(y), f64::from(m.row_center));
    if (center(row.node) - x).hypot(row_center - y) <= f64::from(m.circle_radius) {
        return Some(GraphElement::Node(index));
    }
    row.edges.iter().find_map(|edge| {
        let (x1, y1) = (center(edge.from), row_center);
        let x2 = center(edge.to);
        let y2 = if edge.down { f64::from(ROW_HEIGHT) + row_center } else { row_center - f64::from(ROW_HEIGHT) };
        let over = (x1 - x).hypot(y1 - y) + (x2 - x).hypot(y2 - y) < (x1 - x2).hypot(y1 - y2) + f64::from(m.line);
        over.then_some(GraphElement::Edge(edge.nodes.0, edge.nodes.1, edge.dotted))
    })
}

/// `SimpleGraphCellPainter.paint`: the row's edge halves, then its node; highlighted ones
/// (`selected`, the node's and each half's) after the rest, first wider in `mark` and then as
/// they are. The HEAD commit's node is `HeadNodePainter`'s circle, ring of the row's background
/// and dot, or one circle highlighted.
#[allow(clippy::too_many_arguments)]
fn paint_graph_row(
    row: &GraphRow,
    is_head: bool,
    selected: &(bool, Vec<bool>),
    mark: Hsla,
    bounds: Bounds<Pixels>,
    background: Hsla,
    saturation: f32,
    brightness: f32,
    window: &mut Window,
) {
    let scale = window.scale_factor();
    let m = GraphMetrics::new(scale);
    // Java2D's stroke normalization (Marlin's `NormMode.ON_WITH_AA`, `NearestPixelCenter`): each
    // point of the path, across and down, moves to the center of its device pixel before the
    // path is dashed and stroked.
    let normalizes = jolt_ui::java2d::normalizes(scale);
    let normalize = |c: f32| if normalizes { jolt_ui::java2d::normalize(c * scale) / scale } else { c };
    let color = |id: i32| -> Hsla {
        let (r, g, b) = log_graph::color(id, saturation, brightness);
        gpui::rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32).into()
    };
    let left = f32::from(bounds.origin.x);
    let top = f32::from(bounds.origin.y);
    let x = |position: usize| left + m.element_width * position as f32 + m.element_center;
    let center = top + m.row_center;
    let paint_edge = |edge: &log_graph::EdgeHalf, color: Hsla, highlighted: bool, window: &mut Window| {
        let (x1, y1) = (x(edge.from), center);
        let (x2, y2) = if edge.from == edge.to {
            (x1, if edge.down { top + ROW_HEIGHT } else { top })
        } else {
            // Slanted halves reach the other row's center, clipped by the row.
            (x(edge.to), if edge.down { center + ROW_HEIGHT } else { center - ROW_HEIGHT })
        };
        let (x1, y1, x2, y2) = (normalize(x1), normalize(y1), normalize(x2), normalize(y2));
        // `getOrdinaryStroke` and `getDashedStroke` (`selectedStroke`, `getSelectedDashedStroke`
        // highlighted): round caps, bevel joins.
        let width = if highlighted { m.selected_line } else { m.line };
        let mut path = gpui::PathBuilder::stroke(px(width)).with_style(gpui::PathStyle::Stroke(gpui::StrokeOptions {
            line_width: width,
            line_cap: gpui::LineCap::Round,
            line_join: gpui::LineJoin::Bevel,
            ..Default::default()
        }));
        if edge.dotted {
            // Dashes starting half a dash in, sized by `getDashLength` so that a whole number of
            // them spans the edge (a vertical half counts the row's height).
            let length = (x2 - x1).hypot(y2 - y1);
            for (a, b) in dashes(length, if edge.from == edge.to { ROW_HEIGHT } else { length }) {
                let at = |t: f32| point(px(x1 + (x2 - x1) * t / length), px(y1 + (y2 - y1) * t / length));
                path.move_to(at(a));
                path.line_to(at(b));
            }
        } else {
            // Each half within its row's clip.
            path.move_to(point(px(x1), px(y1)));
            path.line_to(point(px(x2), px(y2)));
        }
        if let Ok(path) = path.build() {
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| window.paint_path(path, color));
        }
    };
    let (cx, cy) = (x(row.node), center);
    let circle = |x: f32, y: f32, diameter: f32, color: Hsla, window: &mut Window| {
        window.paint_quad(
            gpui::fill(Bounds::new(point(px(x), px(y)), gpui::size(px(diameter), px(diameter))), color).corner_radii(px(diameter / 2.)),
        );
    };
    let paint_node = |color: Hsla, highlighted: bool, window: &mut Window| {
        if is_head && highlighted {
            circle(cx - m.selected_head_radius, cy - m.selected_head_radius, m.selected_head_diameter, color, window);
        } else if is_head {
            let (mut x0, mut y0, mut diameter) = (cx - m.head_radius, cy - m.head_radius, m.head_diameter);
            circle(x0, y0, diameter, color, window);
            for fill in [background, color] {
                diameter -= 2. * m.head_delta;
                x0 += m.head_delta;
                y0 += m.head_delta;
                circle(x0, y0, diameter, fill, window);
            }
        } else if highlighted {
            circle(cx - m.selected_circle_radius, cy - m.selected_circle_radius, m.selected_circle_diameter, color, window);
        } else {
            circle(cx - m.circle_radius, cy - m.circle_radius, m.circle_diameter, color, window);
        }
    };
    let (node_selected, edges_selected) = selected;
    let edge_selected = |index: usize| edges_selected.get(index).copied().unwrap_or(false);
    for (index, edge) in row.edges.iter().enumerate() {
        if !edge_selected(index) {
            paint_edge(edge, color(edge.color), false, window);
        }
    }
    if !node_selected {
        paint_node(color(row.node_color), false, window);
    }
    for highlighted in [true, false] {
        for (index, edge) in row.edges.iter().enumerate() {
            if edge_selected(index) {
                paint_edge(edge, if highlighted { mark } else { color(edge.color) }, highlighted, window);
            }
        }
        if *node_selected {
            paint_node(if highlighted { mark } else { color(row.node_color) }, highlighted, window);
        }
    }
}

/// `VcsLogGraphTable.getHoveredBackgroundColor`: the theme's hovered background, an opaque one as
/// it is, else its color mixed with the row's by its alpha (`ColorUtil.mix`).
fn hovered_background(hovered: Option<Hsla>, background: Hsla) -> Hsla {
    let Some(hovered) = hovered else { return background };
    if hovered.a >= 1. {
        return hovered;
    }
    let (from, to) = (hovered.to_rgb(), background.to_rgb());
    let balance = hovered.a;
    let mix = |a: f32, b: f32| a + (b - a) * balance;
    gpui::Rgba { r: mix(from.r, to.r), g: mix(from.g, to.g), b: mix(from.b, to.b), a: 1. }.into()
}

/// `DateFormatUtil.formatPrettyDateTime`: moments or minutes ago, today or yesterday with the
/// time, else the date and time.
/// A commit's file icon: by name, as its file may be gone; plain text when the type is unknown.
pub(crate) fn commit_file_icon(path: &Path) -> &'static str {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let icon_path = crate::project_view::file_icon(&name);
    if icon_path == jolt_ui::icons::file_types::ANY_TYPE { jolt_ui::icons::file_types::TEXT } else { icon_path }
}

/// `CommitPresentationUtil.getAuthorPresentation`: the author's name, with an asterisk when
/// someone else committed it (`vcs.log.git.committers.robots`, empty by default, would exempt
/// robots).
fn author_presentation(commit: &jolt_git::Commit) -> String {
    let author = user_name(&commit.author, &commit.author_email);
    let same = name_in_standard_form(&author) == name_in_standard_form(&user_name(&commit.committer, &commit.committer_email));
    if same { author } else { format!("{author}*") }
}

/// `VcsUserUtil.getUserName`: the name, or else the email's part before the `@`.
fn user_name(name: &str, email: &str) -> String {
    if !name.is_empty() {
        return name.to_owned();
    }
    match email.find('@') {
        Some(at) if at > 0 => email[..at].to_owned(),
        _ => email.to_owned(),
    }
}

/// `VcsUserUtil.getNameInStandardForm`: "first last" in lower case when the name is two words
/// joined by punctuation or a space (`(\w+)[\p{Punct}\s](\w+)`), else lower case when it is
/// printable ASCII.
fn name_in_standard_form(name: &str) -> String {
    let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_');
    let split = name.char_indices().find_map(|(i, c)| {
        (c.is_ascii_punctuation() || c.is_whitespace()).then(|| (&name[..i], &name[i + c.len_utf8()..])).filter(|(a, b)| word(a) && word(b))
    });
    match split {
        Some((first, last)) => format!("{} {}", first.to_lowercase(), last.to_lowercase()),
        None if name.chars().all(|c| (' '..='~').contains(&c)) => name.to_lowercase(),
        None => name.to_owned(),
    }
}

fn pretty_date(time: i64, now: &chrono::DateTime<Local>) -> String {
    let Some(date) = Local.timestamp_opt(time, 0).single() else { return String::new() };
    let elapsed = now.timestamp() - time;
    let clock = date.format(TIME_FORMAT).to_string();
    // `DateFormatUtil.doFormatPretty`: up to an hour and a minute ago, the minutes rounded
    // (`Math.rint`) through `date.format.minutes.ago`'s choice: Moments, A minute, N minutes,
    // and from 60, 1 hour.
    if (0..=3600 + 60).contains(&elapsed) {
        let minutes = (elapsed as f64 / 60.).round_ties_even() as i64;
        match minutes {
            0 => "Moments ago".into(),
            1 => "A minute ago".into(),
            2..=59 => format!("{minutes} minutes ago"),
            _ => "1 hour ago".into(),
        }
    } else if date.date_naive() == now.date_naive() {
        format!("Today {clock}")
    } else if Some(date.date_naive()) == now.date_naive().pred_opt() {
        format!("Yesterday {clock}")
    } else {
        format!("{}, {clock}", date.format("%d/%m/%Y"))
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_dates_follow_date_format_util() {
        let now = Local.timestamp_opt(1_800_000_000, 0).unwrap();
        let ago = |seconds: i64| pretty_date(now.timestamp() - seconds, &now);
        assert_eq!(ago(20), "Moments ago");
        assert_eq!(ago(80), "A minute ago");
        assert_eq!(ago(150), "2 minutes ago");
        assert_eq!(ago(3590), "1 hour ago");
        assert_eq!(ago(3650), "1 hour ago");
        assert!(ago(3700).starts_with("Today") || ago(3700).starts_with("Yesterday"));
    }

    #[test]
    fn asterisk_marks_another_committer() {
        let commit = |committer: &str| jolt_git::Commit {
            hash: String::new(),
            parents: Vec::new(),
            author: "Chandler Newman".into(),
            author_email: "a@example.com".into(),
            author_time: 0,
            committer: committer.into(),
            committer_email: "c@example.com".into(),
            commit_time: 0,
            subject: String::new(),
            message: String::new(),
        };
        assert_eq!(author_presentation(&commit("GitHub")), "Chandler Newman*");
        assert_eq!(author_presentation(&commit("chandler.newman")), "Chandler Newman");
    }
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
