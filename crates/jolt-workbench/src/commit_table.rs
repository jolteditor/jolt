// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/VcsLogGraphTable.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/GraphCommitCellController.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/RootCellRenderer.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/NewUiRootCellRenderer.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/SelectionSnapshot.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/TableWithProgress.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/highlighters/CurrentBranchHighlighter.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/highlighters/VcsLogCommitsHighlighter.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/GoToParentOrChildAction.kt

//! The table of commits with their graph (`VcsLogGraphTable`), which the log and a file's history
//! show: its columns, selection, scrolling, the graph under the mouse, and the hints and tooltips
//! of its cells. Its owner gives it the rows and hears of the selection.

pub(crate) mod cells;
pub(crate) mod graph_painter;
pub(crate) mod labels;
mod signature_column;
mod speed_search;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use chrono::Local;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, point, px,
};
use jolt_git::{Commit, CommitHash};
use jolt_settings::{LogColumn, LogOption, LogOptions};
use jolt_ui::ActiveTheme as _;
use jolt_ui::date_format;
use jolt_ui::ide_tooltip::{TipText, TooltipLook};
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle, Numbering, PopupWindow};
use jolt_ui::list_selection::{self, ListSelection, RowShape};
use jolt_ui::notification_balloon::escape_html;
use jolt_ui::speed_search::{Comparator, SpeedSearch, SpeedSearchHost as _, SpeedSearchInput};
use jolt_ui::spinning_icon::PicturesIcon;
use jolt_ui::status_text::StatusLine;
use jolt_ui::strings::shorten_text_with_symbol;
use jolt_ui::uniform_list::{UniformListScrollHandle, uniform_list};
use jolt_vcs_log::{
    KnownCommits, LogRefs, PermanentGraph, VisibleGraph,
    graph::{self, EdgeHalf, EdgeKind, GraphElement, ShownGraph},
};

use crate::commit_files::COPY_REVISION;
use crate::commit_links::{self, PrefixLinks};
use crate::known_commits;
use crate::log_refs;
use crate::main_menu::log_message;
use crate::repository_colors;
use cells::{
    ADDITIONAL_GAP, CELL_PADDING, COLORED_BORDERS, CellData, SELECTION_INSET, author_presentation, hovered_background, render_cell_data,
    row_height, shown_date,
};
use graph_painter::{GraphMetrics, PrintElement, graph_width};
use labels::Labels;
use signature_column::SignatureColumn;

/// `TableWithProgress.LastRowLoadingIcon`'s pictures (`VcsLogIcons.Process`), as wide and high as this.
const DOTS: [&str; 4] = ["process/dots_2.svg", "process/dots_3.svg", "process/dots_4.svg", "process/dots_5.svg"];
const DOTS_SIZE: f32 = 16.;
/// `VcsLogGraphTable.BORDER_THICKNESS`: how near a column's edge a double click resets its width.
const BORDER_THICKNESS: f32 = 3.;

/// Dynamic columns' widths measured from the data, and the UI font they were measured in.
type MeasuredColumns = ((SharedString, Pixels), HashMap<LogColumn, f32>);

/// `VcsLogGraphTable.MAX_ROWS_TO_CALC_WIDTH` and `MAX_DEFAULT_DYNAMIC_COLUMN_WIDTH`.
const MAX_ROWS_TO_CALC_WIDTH: usize = 1000;

const MAX_DYNAMIC_COLUMN_WIDTH: f32 = 300.;

/// `RootCellRenderer`'s `NEW_UI_ROOT_INDICATOR_WIDTH`, `ROOT_NAME_MAX_WIDTH`, and the insets around a name
/// (`NewUiRootCellRenderer.getRootNameInsets`), which come before `SimpleColoredComponent`'s own.
const ROOT_INDICATOR_WIDTH: f32 = 10.;
const ROOT_NAME_MAX_WIDTH: f32 = 300.;
const ROOT_NAME_INSET: f32 = 4.;

/// The commits table's key context, where the keymap's actions that need the table focused
/// (`TABLE_ACTIONS`) are bound.
pub const TABLE_KEY_CONTEXT: &str = "GitLogTable";

/// The keymap actions the commits table performs while it has the focus
/// (`GoToParentOrChildAction`, enabled for a key only then); they come before `ScrollingUtil`'s. Show Diff's owner performs it
/// (`MainFrame` registers it on the table, `CompareRevisionsFromFileHistoryActionProvider`), and those of [`REWORD`] and [`COPY_REVISION`].
pub const TABLE_ACTIONS: [&str; 6] = [GO_TO_PARENT, GO_TO_CHILD, "Diff.ShowDiff", "Diff.ShowStandaloneDiff", REWORD, COPY_REVISION];
pub(crate) const REWORD: &str = "Git.Reword.Commit";
pub(crate) const GO_TO_PARENT: &str = "Vcs.Log.GoToParent";
pub(crate) const GO_TO_CHILD: &str = "Vcs.Log.GoToChild";

/// `VcsLogUtil.MAX_SELECTED_COMMITS`: the most selected commits the log's actions take.
const MAX_SELECTED_COMMITS: usize = 1000;

/// The paths a file had, which the root column tells apart by color (`VcsLogColorManager` and the
/// paths of `VisiblePack`), relative to the repository.
#[derive(Default, Clone)]
pub(crate) struct RowPaths {
    pub(crate) paths: Vec<PathBuf>,
    /// Each row's, by its index there.
    pub(crate) of_rows: Vec<Option<usize>>,
}

impl RowPaths {
    /// `hasMultiplePaths`.
    fn are_several(&self) -> bool {
        self.paths.len() > 1
    }

    fn at(&self, row: usize) -> Option<usize> {
        self.of_rows.get(row).copied().flatten()
    }

    fn name(&self, index: usize) -> String {
        self.paths[index].file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

/// What the table shows (`VisiblePack`): the commits, their graph, and what highlights them.
#[derive(Default)]
pub(crate) struct CommitRows {
    /// All commits, of which it shows some.
    pub(crate) whole: Arc<PermanentGraph>,
    /// The rows there of those shown, in the same order, unless all are.
    pub(crate) shown: Option<Vec<u32>>,
    /// What is known of them.
    pub(crate) known: KnownCommits,
    pub(crate) graph: ShownGraph,
    /// Whether clicks on the graph collapse it (`CollapsedController`), and the edges that stand
    /// for what they collapsed (upper and lower commit).
    pub(crate) collapsible: bool,
    /// Whether there may be more than these (`VisiblePack.getCanRequestMore`).
    pub(crate) can_request_more: bool,
    pub(crate) collapsed_edges: Vec<(CommitHash, CommitHash)>,
    pub(crate) highlighted: HighlightedRows,
    /// Whether merge commits are grey (`MergeCommitsHighlighter`).
    pub(crate) grays_merges: bool,
    /// The commits that aren't grey, while a branch is compared with another (`CherryPickedCommitsHighlighter`).
    pub(crate) not_picked: Option<Arc<HashSet<String>>>,
    pub(crate) paths: RowPaths,
    pub(crate) refs: Arc<LogRefs>,
    /// Where the commits are from.
    pub(crate) repository: Option<jolt_git::Repository>,
    /// The users whose commits show in bold (`MyCommitsHighlighter`): the current one's names.
    pub(crate) bold_users: HashSet<jolt_vcs_log::User>,
    /// The text filter, whose matches the subjects highlight.
    pub(crate) highlight: Option<jolt_vcs_log::TextFilter>,
}

/// The rows that have a background of their own while they aren't selected.
#[derive(Default)]
pub(crate) enum HighlightedRows {
    #[default]
    None,
    /// Those of the commits `HEAD` reaches (`CurrentBranchHighlighter`).
    CurrentBranch,
    /// Those that a file history's revision reaches (`FileHistoryUi.RevisionHistoryHighlighter`), of all commits.
    Revision(Vec<bool>),
}

/// Where an arrow of the graph leads (`GraphAnswer.getCommitToJump`).
enum ArrowTarget {
    Row(usize),
    /// A commit that wasn't read.
    NotRead(CommitHash),
}

impl CommitRows {
    pub(crate) fn new(visible: VisibleGraph, known: KnownCommits, refs: Arc<LogRefs>) -> Self {
        let VisibleGraph { whole, shown, graph, is_collapsible, collapsed_edges } = visible;
        Self { whole, shown, known, graph, collapsible: is_collapsible, collapsed_edges, refs, ..Self::default() }
    }

    pub(crate) fn len(&self) -> usize {
        self.shown.as_ref().map_or(self.whole.len(), Vec::len)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A row's one among all commits.
    pub(crate) fn whole_row(&self, row: usize) -> usize {
        self.shown.as_ref().map_or(row, |shown| shown[row] as usize)
    }

    pub(crate) fn hash(&self, row: usize) -> CommitHash {
        self.whole.hash(self.whole_row(row))
    }

    /// The row of a commit, if it is shown.
    pub(crate) fn find(&self, hash: &CommitHash) -> Option<usize> {
        let of_all = self.whole.find(hash)?;
        self.shown.as_ref().map_or(Some(of_all), |shown| shown.binary_search(&(of_all as u32)).ok())
    }

    /// The same by its whole hash as text.
    pub(crate) fn row_of(&self, hash: &str) -> Option<usize> {
        self.find(&CommitHash::parse(hash)?)
    }

    /// The whole hash of a commit whose own starts so: of the first that is shown, else of the first of all
    /// (`VcsLogNavigationUtil.getCommitRow`).
    pub(crate) fn hash_starting_with(&self, start: &str) -> Option<CommitHash> {
        let hashes = || self.whole.rows_starting_with(start).map(|row| self.whole.hash(row));
        hashes().find(|hash| self.find(hash).is_some()).or_else(|| hashes().next())
    }

    /// A row's commit, once it is read.
    pub(crate) fn known_commit(&self, row: usize) -> Option<Arc<Commit>> {
        self.known.get(&self.hash(row))
    }

    /// A row's commit, or what stands for it until it is read.
    pub(crate) fn commit(&self, row: usize) -> Arc<Commit> {
        let hash = self.hash(row);
        self.known.get(&hash).unwrap_or_else(|| Arc::new(known_commits::placeholder(&hash)))
    }

    /// Whether `HEAD` leads to a row's commit.
    pub(crate) fn is_on_current_branch(&self, row: usize) -> bool {
        self.whole.is_on_current_branch(self.whole_row(row))
    }

    /// The rows that the edges down from `row` lead to (`RowInfo.getAdjacentRows`).
    pub(crate) fn parent_rows(&self, row: usize) -> impl Iterator<Item = usize> {
        self.graph.edges().nodes(row, false)
    }

    fn half(&self, row: usize, half: usize) -> Option<EdgeHalf> {
        self.graph.row(row)?.edges.get(half).copied()
    }

    /// Whether there is an arrow at the end of this half of an edge.
    fn has_arrow(&self, row: usize, half: usize) -> bool {
        self.half(row, half).is_some_and(|half| half.arrow)
    }

    fn arrow_target(&self, row: usize, half: usize) -> Option<ArrowTarget> {
        let half = self.half(row, half)?;
        Some(match half.edge.kind {
            EdgeKind::NotRead => ArrowTarget::NotRead(*self.whole.parents(self.whole_row(half.edge.up)).get(half.edge.down)?),
            _ if half.down => ArrowTarget::Row(half.edge.down),
            _ => ArrowTarget::Row(half.edge.up),
        })
    }

    /// What the tooltip of an arrow says, as HTML (`GraphCommitCellController.getArrowTooltipText`).
    fn arrow_text(&self, row: usize, half: usize, cx: &App) -> String {
        let row = match self.arrow_target(row, half) {
            Some(ArrowTarget::Row(row)) => row,
            Some(ArrowTarget::NotRead(hash)) => {
                let hash = hash.to_string();
                let hash = crate::change_diff::short_hash(&hash);
                return log_message("vcs.log.graph.arrow.tooltip.jump.to.hash", &[hash], cx).into();
            }
            None => return String::new(),
        };
        const LONGEST_SUBJECT: usize = 50;
        let commit = &self.commit(row);
        let subject = shorten_text_with_symbol(&commit.subject, LONGEST_SUBJECT, 0, "...");
        let subject = format!("<b>{}</b>", escape_html(&format!("\"{subject}\"")));
        let (date, time) = (date_format::date(commit.author_time), date_format::time(commit.author_time));
        let args = [subject.as_str(), &author_presentation(commit), &date, &time];
        log_message("vcs.log.graph.arrow.tooltip.jump.to.subject.author.date.time", &args, cx).into()
    }

    /// `GoToParentOrChildAction.getActionText`: a commit among several to go to.
    fn action_text(&self, row: usize, cx: &App) -> SharedString {
        const LONGEST_SUBJECT: usize = 40;
        let commit = &self.commit(row);
        let subject = format!("\"{}\"", shorten_text_with_symbol(&commit.subject, LONGEST_SUBJECT, 0, "..."));
        let (date, time) = (date_format::date(commit.author_time), date_format::time(commit.author_time));
        let hash = crate::change_diff::short_hash(&commit.hash);
        log_message("action.go.to.select.hash.subject.author.date.time", &[hash, &subject, &author_presentation(commit), &date, &time], cx)
    }

    /// The background that the row has unless it is selected.
    fn highlight_background(&self, row: usize, theme: &jolt_ui::Theme) -> Option<Hsla> {
        match &self.highlighted {
            HighlightedRows::None => None,
            // `CurrentBranchHighlighter.CURRENT_BRANCH_BG`.
            HighlightedRows::CurrentBranch => {
                self.is_on_current_branch(row).then(|| theme.color_or("VersionControl.Log.Commit.currentBranchBackground", 0x1D2336))
            }
            HighlightedRows::Revision(reached) => {
                reached[self.whole_row(row)].then(|| theme.color_or("VersionControl.FileHistory.Commit.selectedBranchBackground", 0x1D2336))
            }
        }
    }
}

pub(crate) enum CommitTableEvent {
    /// The selection was set, maybe to the rows it had, or its commits changed under it.
    SelectionChanged,
    ContextMenu(gpui::Point<Pixels>),
    /// A click on an element of the graph (`GraphCommitCellController.performMouseClick`).
    GraphClicked(GraphElement),
    /// A double click on a row, away from the columns' edges.
    DoubleClicked,
    /// The columns' order or widths, or whether the paths' names show, were changed by the mouse.
    LayoutChanged,
    /// An action of the keyboard that the table's owner performs.
    Perform(SharedString),
    /// A click on a link to a commit (`commitByHashNavigator`), by its hash.
    OpenCommit(String),
    /// It shows commits that aren't read yet.
    CommitsAwaited(Vec<CommitHash>),
    /// The last of its rows shows, and there may be more (`GraphTableModel.requestMore`).
    MoreAwaited,
}

/// The lines of the table's empty text, asked for while it has no rows.
type EmptyText = Rc<dyn Fn(&App) -> Vec<StatusLine>>;

/// What of the graph the pointer highlights (`PrintElementPresentationManagerImpl.Selection`).
#[derive(Clone, Debug, PartialEq)]
enum GraphSelection {
    /// The nodes of these rows with the edges between them (`FromNodeIds`).
    Nodes(HashSet<usize>),
    /// One half of an edge, the one with an arrow under the pointer: its row, and its place there (`FromPrintElement`).
    Half(usize, usize),
}

impl Default for GraphSelection {
    fn default() -> Self {
        Self::Nodes(HashSet::new())
    }
}

/// A tooltip of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tip {
    /// The labels of a row's commit.
    Labels(usize),
    /// "Detached HEAD" among them.
    DetachedHead(usize),
    /// An arrow, by its row and its half of an edge there.
    Arrow(usize, usize),
}

impl Tip {
    /// How many halves of edges a row's keys are for.
    const HALVES: u64 = 1 << 16;

    fn key(self) -> u64 {
        match self {
            Self::Labels(row) => row as u64 * Self::HALVES,
            Self::DetachedHead(row) => (row as u64 + 1) * Self::HALVES - 1,
            Self::Arrow(row, half) => row as u64 * Self::HALVES + half as u64 + 1,
        }
    }

    fn of_key(key: u64) -> Self {
        const LAST: u64 = Tip::HALVES - 1;
        let row = (key / Self::HALVES) as usize;
        match key % Self::HALVES {
            0 => Self::Labels(row),
            LAST => Self::DetachedHead(row),
            half => Self::Arrow(row, half as usize - 1),
        }
    }
}

pub(crate) struct CommitTable {
    rows: CommitRows,
    empty_text: EmptyText,
    graph_selection: GraphSelection,
    /// The pointer is on an element of the graph (`LinearGraphUtils.getCursor(true)`) or on a link.
    graph_hand: bool,
    /// Where the left button went down on the commit column, for `mouseClicked`.
    graph_press: Option<gpui::Point<Pixels>>,
    /// The tooltip of a commit's labels, or of an arrow of the graph (`GraphCommitCellController.showTooltip`), by its
    /// [`Tip::key`].
    label_tooltip: jolt_ui::ide_tooltip::IdeTooltips,
    /// The selected rows (`VcsLogGraphTable`'s selection model, which selects intervals).
    selection: ListSelection,
    /// While the left button, pressed on the rows, is down: whether the menu shortcut key was
    /// held (`BasicTableUI.Handler.mouseDragged` extends the selection, toggling with it).
    selecting: Option<bool>,
    /// The row under the pointer (`TableHoverListener`, `getHoveredRow`).
    hovered_row: Option<usize>,
    /// The cell under the mouse (its row and view column).
    hovered_cell: Option<(usize, usize)>,
    /// The cell a mouse move is in, for the table's handler of it, which runs after the cell's.
    moved_over: Option<(usize, usize)>,
    /// The hint showing the rest of a cell cut off at its column's edge
    /// (`TableExpandableItemsHandler`), keyed by the cell: the cell under the mouse, or the
    /// selected cell when the selection changes; and the expanded cell's preferred width.
    expandable: jolt_ui::expandable_items::ExpandableItemsHandler<(usize, usize)>,
    expanded_width: f32,
    /// The columns selected with the rows (`JTable.changeSelection`), of which one alone makes the selected cell with one row.
    columns_selected: ListSelection,
    /// The row selection changed since the handler last saw it (`ListSelectionListener`).
    selection_unseen: bool,
    /// The table's focus, which colors its selection as focused.
    table_focus: FocusHandle,
    table_scroll: UniformListScrollHandle,
    table_scrollbar: Entity<jolt_ui::scrollbar::Scrollbar>,
    /// The table was told to go to a row before it had a height to scroll in: it goes to the selected row once it is laid out.
    jumps_when_laid_out: Rc<Cell<bool>>,
    /// The author and date columns' widths, measured once from the first rows to load
    /// (`VcsLogGraphTable.myInitializedColumns`), and the UI font they were measured in. New rows
    /// leave them; only changed filters measure again, as would a new font here.
    measured_columns: std::cell::RefCell<Option<MeasuredColumns>>,
    /// The measured columns to measure again from the shown rows, as the filters changed
    /// (`updateDataPack` clearing `myInitializedColumns`).
    /// Whether a column can't be measured before more commits are read.
    awaits_widths: Cell<bool>,
    stale_columns: std::cell::RefCell<HashSet<LogColumn>>,
    /// The columns' order (`COLUMN_ID_ORDER`) and the widths the user gave the dynamic ones
    /// (`COLUMN_ID_WIDTH`), which the table's owner keeps (`TableProperties`).
    columns: Vec<LogColumn>,
    column_widths: HashMap<LogColumn, f32>,
    /// A column being moved or resized by dragging over the rows (`InvisibleResizableHeader`),
    /// and the columns' widths while one is resized.
    header_drag: jolt_ui::table_header::HeaderDrag,
    resize_widths: Option<Vec<f32>>,
    /// `CommonUiProperties.PREFER_COMMIT_DATE` and `SHOW_ROOT_NAMES`.
    prefer_commit_date: bool,
    path_names: bool,
    /// The root column's width as last drawn, before the other columns.
    root_width: f32,
    signatures: SignatureColumn,
    /// The dots under the last row while there are to be more (`TableWithProgress`).
    more: Option<Entity<PicturesIcon>>,
    /// The popup that asks to which parent or child to go.
    relatives_popup: Option<PopupWindow>,
    speed_search: SpeedSearch,
    /// Whether typing over the table finds its commits.
    is_searchable: bool,
}

impl gpui::EventEmitter<CommitTableEvent> for CommitTable {}

impl Focusable for CommitTable {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.table_focus.clone()
    }
}

impl CommitTable {
    pub(crate) fn new(columns: Vec<LogColumn>, empty_text: impl Fn(&App) -> Vec<StatusLine> + 'static, cx: &mut Context<Self>) -> Self {
        let table_scroll = UniformListScrollHandle::new();
        let table_scrollbar = jolt_ui::scrollbar::for_handle(&table_scroll.0.borrow().base_handle, cx);
        cx.observe_global::<LogOptions>(|this, cx| {
            this.prefer_commit_date = LogOption::CommitDate.is_on(cx);
            cx.notify();
        })
        .detach();
        cx.observe_global::<PrefixLinks>(|_, cx| cx.notify()).detach();
        Self {
            rows: CommitRows::default(),
            empty_text: Rc::new(empty_text),
            graph_selection: Default::default(),
            graph_hand: false,
            graph_press: None,
            label_tooltip: Default::default(),
            selection: ListSelection::new(),
            selecting: None,
            hovered_row: None,
            hovered_cell: None,
            moved_over: None,
            expandable: Default::default(),
            expanded_width: 0.,
            columns_selected: ListSelection::new(),
            selection_unseen: false,
            table_focus: cx.focus_handle(),
            table_scrollbar,
            table_scroll,
            jumps_when_laid_out: Rc::default(),
            measured_columns: Default::default(),
            stale_columns: Default::default(),
            awaits_widths: Default::default(),
            columns,
            column_widths: HashMap::new(),
            header_drag: Default::default(),
            resize_widths: None,
            prefer_commit_date: LogOption::CommitDate.is_on(cx),
            path_names: false,
            root_width: 0.,
            signatures: Default::default(),
            more: None,
            relatives_popup: None,
            speed_search: SpeedSearch::new(Comparator::DEFAULT),
            is_searchable: false,
        }
    }

    pub(crate) fn columns(&self) -> &[LogColumn] {
        &self.columns
    }

    /// Other columns, or another order of them (`onColumnOrderSettingChanged`).
    pub(crate) fn set_columns(&mut self, columns: Vec<LogColumn>, cx: &mut Context<Self>) {
        self.columns = columns;
        self.columns_selected.reset();
        cx.notify();
    }

    /// The widths given to columns with the mouse.
    pub(crate) fn column_widths(&self) -> &HashMap<LogColumn, f32> {
        &self.column_widths
    }

    pub(crate) fn set_column_widths(&mut self, widths: HashMap<LogColumn, f32>) {
        self.column_widths = widths;
    }

    pub(crate) fn shows_path_names(&self) -> bool {
        self.path_names
    }

    pub(crate) fn set_path_names(&mut self, shown: bool, cx: &mut Context<Self>) {
        self.path_names = shown;
        cx.notify();
    }

    pub(crate) fn rows(&self) -> &CommitRows {
        &self.rows
    }

    pub(crate) fn selection(&self) -> &ListSelection {
        &self.selection
    }

    /// Shows the dots under the last row, or takes them away (`TableWithProgress.setPaintBusy`).
    pub(crate) fn show_more(&mut self, on: bool, cx: &mut Context<Self>) {
        self.more = on.then(|| cx.new(|_| PicturesIcon::new(&DOTS)));
        cx.notify();
    }

    /// `VcsLogGraphTable.updateDataPack`: other rows, the selection following its commits into
    /// them. The scroll position is kept by the commit at the top (`SelectionSnapshot.restore`)
    /// when `scroll`, else as it is; `permanent_changed` when the log itself was read again.
    pub(crate) fn set_rows(&mut self, rows: CommitRows, permanent_changed: bool, scroll: bool, cx: &mut Context<Self>) {
        let snapshot = self.scroll_snapshot(cx);
        let old = std::mem::replace(&mut self.rows, rows);
        self.more = None;
        self.signatures.changes += 1;
        self.graph_selection = Default::default();
        self.carry_selection(&old, cx);
        if scroll {
            self.restore_scroll(snapshot, permanent_changed, cx);
        }
        self.search_again(cx);
        cx.notify();
    }

    /// Measures the dynamic columns again from the next rows, as other filters do.
    pub(crate) fn measure_columns_again(&mut self) {
        self.stale_columns.borrow_mut().extend([LogColumn::Author, LogColumn::Hash, LogColumn::Date]);
    }

    /// The table takes the focus of its window.
    pub(crate) fn take_focus(&self, cx: &mut Context<Self>) {
        let (table, focus) = (cx.entity_id(), self.table_focus.clone());
        cx.defer(move |cx| {
            cx.with_window(table, |window, cx| window.focus(&focus, cx));
        });
    }

    /// Selects one row and brings it to the middle (`jumpToGraphRow`).
    pub(crate) fn jump_to_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.scroll_to_row(row, cx);
        self.set_selection(ListSelection::single(row), cx);
    }

    /// A click on the graph (`GraphCommitCellController.performMouseClick`): an arrow leads to its commit, all else is for the
    /// owner of the rows.
    fn graph_click(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, x, y)) = self.point_in_commit_cell(position, window, cx) else { return };
        let Some(element) = self.print_element_at(row, x, y, window, cx) else { return };
        if let PrintElement::Half(half) = element
            && self.rows.has_arrow(row, half)
        {
            self.graph_selection = Default::default();
            self.graph_hand = false;
            match self.rows.arrow_target(row, half) {
                // `jumpToGraphRow` with the focus.
                Some(ArrowTarget::Row(target)) => {
                    self.jump_to_row(target, cx);
                    window.focus(&self.table_focus, cx);
                }
                _ => self.show_arrow_tooltip(row, half, position, window, cx),
            }
            cx.notify();
        } else if let Some(graph) = self.rows.graph.row(row).filter(|_| self.rows.collapsible) {
            cx.emit(CommitTableEvent::GraphClicked(element.graph_element(&graph, row)));
        }
    }

    /// `VcsLogUiUtil.showTooltip` for an arrow: beside the pointer, once it has rested there.
    fn show_arrow_tooltip(&mut self, row: usize, half: usize, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let size = TipText::new(&self.rows.arrow_text(row, half, cx), window, cx).size();
        let (at, key) = (position + gpui::point(px(5.), px(0.)), Tip::Arrow(row, half).key());
        self.label_tooltip.show_with(key, at, size, TooltipLook::at_right, |this: &mut Self| &mut this.label_tooltip, window, cx);
    }

    /// `SelectionSnapshot`'s scrolling: whether the table is at its top, and the commit to keep in
    /// place (the first selected row in view, else the first row in view) with its distance from
    /// the view's top.
    fn scroll_snapshot(&self, cx: &App) -> (bool, Option<(CommitHash, f32)>) {
        let viewport = self.table_viewport(cx);
        let Some((first, last)) = viewport.visible_rows().filter(|_| viewport.height > 0.) else { return (false, None) };
        let row = self.selection.rows().find(|row| (first..=last).contains(row)).unwrap_or(first);
        let target = (row < self.rows.len()).then(|| (self.rows.hash(row), row as f32 * row_height(cx) - viewport.offset));
        (first == 0, target)
    }

    /// `SelectionSnapshot.restore` with scrolling: to the top when the log was read again while
    /// at its top, else the kept commit back at its distance from the view's top
    /// (`scrollRectToVisible` of a view's height from there), if it is still shown.
    fn restore_scroll(&self, (on_top, target): (bool, Option<(CommitHash, f32)>), permanent_changed: bool, cx: &App) {
        if on_top && permanent_changed {
            self.set_table_offset(0.);
            return;
        }
        let Some((hash, gap)) = target else { return };
        let Some(row) = self.rows.find(&hash) else { return };
        let viewport = self.table_viewport(cx);
        let bottom = (self.rows.len() as f32 * row_height(cx) - viewport.height).max(0.);
        self.set_table_offset((row as f32 * row_height(cx) - gap).max(0.).min(bottom));
    }

    /// The selection carried from `old` into the shown commits: each selected row, the anchor and
    /// the lead to their commit's new row; the panels follow.
    fn carry_selection(&mut self, old: &CommitRows, cx: &mut Context<Self>) {
        self.selection.remap(|row| (row < old.len()).then(|| old.hash(row)).and_then(|hash| self.rows.find(&hash)));
        cx.emit(CommitTableEvent::SelectionChanged);
    }

    /// What shows of the table, in its window.
    pub(crate) fn visible_bounds(&self) -> gpui::Bounds<Pixels> {
        self.table_scroll.0.borrow().base_handle.bounds()
    }

    /// The selection as the debug port reports it.
    pub(crate) fn describe_selection(&self, cx: &App) -> String {
        let viewport = self.table_viewport(cx);
        let visible = self.visible_rows(cx);
        let rows: Vec<String> = self.selection.rows().map(|row| row.to_string()).collect();
        let index = |row: Option<usize>| row.map_or(-1, |row| row as isize);
        let bounds = self.visible_bounds();
        format!(
            "rows={} anchor={} lead={} visible={}..{} y={} view={},{} {}x{}",
            rows.join(","),
            index(self.selection.anchor()),
            index(self.selection.lead()),
            visible.start,
            visible.end.saturating_sub(1),
            viewport.offset,
            f32::from(bounds.origin.x),
            f32::from(bounds.origin.y),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height)
        )
    }

    /// `VcsLogGraphTable.performCopy`: each selected row (up to `MAX_SELECTED_COMMITS`) as its
    /// columns' values in view order with a space between them (the subject without its labels, and
    /// nothing for the root column, which is always there), a line for each row.
    fn copy_text(&self) -> String {
        let now = Local::now();
        self.action_commits()
            .iter()
            .map(|commit| {
                self.columns
                    .iter()
                    .map(|column| cells::column_text(commit, *column, self.prefer_commit_date, &now))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn selected_rows(&self) -> impl Iterator<Item = usize> {
        self.selection.rows().filter(|row| *row < self.rows.len())
    }

    /// The hashes of the selected commits, in the table's order (`getSelectedRows`).
    pub(crate) fn selected_hashes(&self) -> impl Iterator<Item = CommitHash> {
        self.selected_rows().map(|row| self.rows.hash(row))
    }

    /// The selected commits the log's actions take (`VcsLogUtil.MAX_SELECTED_COMMITS` of them), without waiting for those that
    /// aren't read yet: they are read now.
    pub(crate) fn action_commits(&self) -> Vec<Commit> {
        let hashes: Vec<CommitHash> = self.selected_rows().take(MAX_SELECTED_COMMITS).map(|row| self.rows.hash(row)).collect();
        self.rows.known.read(&hashes, self.rows.repository.as_ref()).ok();
        hashes.iter().filter_map(|hash| self.rows.known.get(hash)).map(|commit| Commit::clone(&commit)).collect()
    }

    /// How many commits [`action_commits`](Self::action_commits) gives.
    pub(crate) fn action_commits_count(&self) -> usize {
        self.selected_rows().take(MAX_SELECTED_COMMITS).count()
    }

    /// `GoToParentOrChildAction.getRowsToJump`: with one commit selected, the shown rows its edges go to.
    pub(crate) fn relatives(&self, parent: bool) -> Vec<usize> {
        let mut rows: Vec<usize> =
            self.selection.single_row().map(|row| self.rows.graph.edges().nodes(row, !parent).collect()).unwrap_or_default();
        rows.sort_unstable();
        rows
    }

    /// `Vcs.Log.GoToParent` and `GoToChild` (`GoToParentOrChildAction`): to the one there is, or a popup asks to which.
    pub(crate) fn go_to_relative(&mut self, parent: bool, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.relatives(parent);
        if let [row] = rows[..] {
            self.jump_to_row(row, cx);
            window.focus(&self.table_focus, cx);
            return;
        }
        if rows.is_empty() {
            return;
        }
        let entries = rows.iter().map(|&row| ListEntry::Item(ListItem::new(row.to_string(), self.rows.action_text(row, cx)))).collect();
        let title = if parent { "action.go.to.select.parent.to.navigate" } else { "action.go.to.select.child.to.navigate" };
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let choose = move |id: SharedString, cx: &mut App| {
            let Ok(row) = id.parse() else { return };
            let jump = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.jump_to_row(row, cx);
                window.focus(&this.table_focus, cx);
            };
            cx.update_window(handle, |_, window, cx| this.update(cx, |this, cx| jump(this, window, cx)).ok()).ok();
        };
        let origin = window.bounds().origin + self.best_popup_position(window, cx);
        let style = ListStyle { numbering: Numbering::Digits, ..ListStyle::actions() };
        self.relatives_popup = Some(PopupWindow::open(Some(log_message(title, &[], cx)), entries, style, origin, window, choose, cx));
    }

    /// `PopupFactoryImpl.guessBestPopupLocation` for a table: under the cell that leads the selection, which is brought into view.
    fn best_popup_position(&self, window: &Window, cx: &App) -> gpui::Point<Pixels> {
        let mut viewport = self.table_viewport(cx);
        let row = self.selection.lead().max(self.selection.anchor()).unwrap_or_default();
        viewport.scroll_row_to_visible(row);
        self.set_table_offset(viewport.offset);
        let widths = self.view_widths(self.table_width(cx), window, cx);
        // Without a column the cell starts at the table's edge (`JTable.getCellRect`).
        let x = self.columns_selected.lead().map_or(0., |column| self.root_width + widths[..column].iter().sum::<f32>());
        self.visible_bounds().origin + point(px(x), px((row + 1) as f32 * viewport.row_height - viewport.offset - 1.))
    }

    /// `VcsLogGraphTable.scrollToRowIndex` with `vcs.log.table.show.centered`: a view's worth of
    /// rows around the row brought into view, so that it shows in the middle, or the view at the
    /// table's end.
    fn scroll_to_row(&self, row: usize, cx: &App) {
        let viewport = self.table_viewport(cx);
        self.jumps_when_laid_out.set(viewport.height <= 0.);
        self.set_table_offset(Self::offset_showing(row, viewport));
    }

    /// Where the view is with a row in its middle.
    fn offset_showing(row: usize, mut viewport: list_selection::Viewport) -> f32 {
        let visible = viewport.visible_row_count();
        if visible <= 0 {
            viewport.scroll_rows_to_visible(row as isize, row as isize);
        } else {
            let last = viewport.rows as isize - 1;
            let mut top = (row as isize - (visible - 1) / 2).max(0);
            let bottom = (top + visible - 1).min(last);
            if bottom == last {
                top = (bottom - visible + 1).max(0);
            }
            viewport.scroll_rows_to_visible(top, bottom);
        }
        viewport.offset
    }

    /// Goes to the selected row when the table is first laid out, before its rows are.
    fn first_jump(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let row = self.selection.lead().filter(|_| self.jumps_when_laid_out.get())?;
        let (viewport, handle) = (self.table_viewport(cx), self.table_scroll.0.borrow().base_handle.clone());
        let jumps = self.jumps_when_laid_out.clone();
        let jump = move |bounds: gpui::Bounds<Pixels>, _: &mut Window, _: &mut App| {
            if jumps.take() {
                let viewport = list_selection::Viewport { offset: 0., height: f32::from(bounds.size.height), ..viewport };
                handle.set_offset(point(handle.offset().x, px(-Self::offset_showing(row, viewport))));
            }
        };
        Some(gpui::canvas(jump, |_, _, _, _| {}).absolute().inset_0())
    }

    /// The commits table's rows in its viewport.
    fn table_viewport(&self, cx: &App) -> list_selection::Viewport {
        let handle = &self.table_scroll.0.borrow().base_handle;
        list_selection::Viewport {
            offset: -f32::from(handle.offset().y),
            height: f32::from(handle.bounds().size.height),
            row_height: row_height(cx),
            rows: self.rows.len(),
            is_list: false,
            inset: 0.,
            bar_room: 0.,
            ends: None,
        }
    }

    /// The rows in view, also in part (`ScrollingUtil.getVisibleRows`).
    fn visible_rows(&self, cx: &App) -> std::ops::Range<usize> {
        let viewport = self.table_viewport(cx);
        if viewport.height <= 0. {
            return 0..0;
        }
        let first = (viewport.offset / viewport.row_height).floor() as usize;
        let last = ((viewport.offset + viewport.height - 1.) / viewport.row_height).floor() as usize;
        first.min(viewport.rows)..(last + 1).min(viewport.rows)
    }

    fn set_table_offset(&self, offset: f32) {
        let handle = &self.table_scroll.0.borrow().base_handle;
        let x = handle.offset().x;
        handle.set_offset(point(x, px(-offset)));
    }

    /// A table action (`list_selection::perform`): a move, a page or an extension of the
    /// selection, with the view following.
    fn perform_table_action(&mut self, action: &str, cx: &mut Context<Self>) -> bool {
        let mut viewport = self.table_viewport(cx);
        let mut selection = self.selection.clone();
        if !list_selection::perform(action, &mut selection, &mut viewport) {
            return false;
        }
        self.set_table_offset(viewport.offset);
        self.set_selection(selection, cx);
        true
    }

    /// The selection as a click on the cell at `row` and `column` changes it (`JTable.changeSelection`), the row brought
    /// into view.
    fn change_selection(&mut self, (row, column): (usize, usize), toggle: bool, extend: bool, cx: &mut Context<Self>) {
        let mut viewport = self.table_viewport(cx);
        let mut selection = self.selection.clone();
        let columns = self.columns_selected.clone();
        list_selection::change_cell(&mut selection, &mut self.columns_selected, (row, column), (toggle, extend), true);
        viewport.scroll_row_to_visible(row);
        self.selection_unseen |= self.columns_selected != columns;
        self.set_table_offset(viewport.offset);
        self.set_selection(selection, cx);
    }

    /// The column at `position`, by its place.
    fn column_under(&self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Option<usize> {
        let (specs, _) = self.column_specs(window, cx);
        jolt_ui::table_header::column_at(&specs, f32::from(position.x - self.columns_origin().x))
    }

    pub(crate) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.set_selection(ListSelection::default(), cx);
    }

    fn set_selection(&mut self, selection: ListSelection, cx: &mut Context<Self>) {
        if self.selection != selection {
            self.selection = selection;
            self.selection_unseen = true;
            cx.notify();
        }
        cx.emit(CommitTableEvent::SelectionChanged);
    }

    /// `VcsLogCommitsHighlighter.getStyle`: the current user's commits (`resolveCurrentUser`) in
    /// bold, unless they are the only user or the log is filtered by them alone
    /// (`isFilteredByCurrentUser`); in the New UI, with the author column shown, only in that
    /// column.
    fn is_bold(&self, commit: &jolt_git::Commit, column: LogColumn) -> bool {
        (column == LogColumn::Author || !self.columns.contains(&LogColumn::Author))
            && self.rows.bold_users.contains(&jolt_vcs_log::User::new(&commit.author, &commit.author_email))
    }

    /// The font of a cell's text (`VcsLogGraphTable.getStyle`).
    fn cell_font(&self, commit: &jolt_git::Commit, column: LogColumn, cx: &App) -> gpui::Font {
        let weight = if self.is_bold(commit, column) { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
        gpui::Font { weight, ..jolt_ui::fonts::ui_font(&cx.theme().ui_font_family) }
    }

    /// Asks for the commits in view and near them that aren't read, and for those that tell the columns' widths
    /// (`MiniDetailsGetter`, `GraphTableModel.getCommitMetadata`), and for more once the last one shows.
    fn commits_in_view(&mut self, window: &Window, cx: &mut Context<Self>) {
        // `GraphTableModel.UP_PRELOAD_COUNT` and `DOWN_PRELOAD_COUNT`.
        const BEFORE: usize = 20;
        const AFTER: usize = 40;
        let ask = |rows: std::ops::Range<usize>, cx: &mut Context<Self>| {
            let rows = rows.start..rows.end.min(self.rows.len());
            let missing = rows.filter(|row| self.rows.known_commit(*row).is_none()).map(|row| self.rows.hash(row));
            cx.emit(CommitTableEvent::CommitsAwaited(missing.collect()));
        };
        if self.awaits_widths.take() {
            ask(0..MAX_ROWS_TO_CALC_WIDTH, cx);
        }
        let mut visible = self.visible_rows(cx);
        if let Some(first) = visible.clone().find(|row| self.rows.known_commit(*row).is_none()) {
            visible.start = first;
            ask(visible.start.saturating_sub(BEFORE)..visible.end + AFTER, cx);
        }
        if self.rows.can_request_more && self.more.is_none() && visible.end >= self.rows.len() {
            self.show_more(true, cx);
            cx.emit(CommitTableEvent::MoreAwaited);
            jolt_ui::refresh_after_draw(window, cx);
        }
    }

    /// A dynamic column's width from its data (`VcsLogGraphTable.getColumnWidthFromData`): the
    /// widest of its first rows' texts with a "*" after it, in the row's style
    /// (`VcsLogStringCellRenderer`), plus the cell's padding, and the New UI's gap for each outer
    /// side it is on as it's measured (`VcsLogNewUiTableCellRenderer.getAdjustedWidth`).
    /// Also whether that stays: not while more than half of these rows' commits aren't read.
    fn column_width_from_data(&self, column: LogColumn, now: &chrono::DateTime<Local>, window: &Window, cx: &App) -> (f32, bool) {
        let theme = cx.theme();
        let size = theme.ui_font_size;
        let width = |text: &str, commit: &jolt_git::Commit| {
            let font = self.cell_font(commit, column, cx);
            f32::from(jolt_ui::text_metrics::java_string_width(&format!("{text}*"), &font, size, window))
        };
        let checked = self.rows.len().min(MAX_ROWS_TO_CALC_WIDTH);
        let mut known = 0;
        let mut widest = |text: &dyn Fn(&Commit) -> String| {
            let commits = (0..checked).filter_map(|row| self.rows.known_commit(row)).inspect(|_| known += 1);
            let texts = commits.map(|commit| (text(&commit), commit)).filter(|(text, _)| !text.is_empty());
            texts.map(|(text, commit)| width(&text, &commit)).fold(0., f32::max)
        };
        let data = match column {
            LogColumn::Author => widest(&author_presentation),
            // Its sample, of whatever length the hashes have (`contentSampleProvider`).
            LogColumn::Hash => {
                let bold = gpui::Font { weight: FontWeight::SEMIBOLD, ..jolt_ui::fonts::ui_font(&theme.ui_font_family) };
                f32::from(jolt_ui::text_metrics::java_string_width(&"e".repeat(crate::change_diff::SHORT_HASH_LENGTH), &bold, size, window))
            }
            LogColumn::Date => widest(&|commit| shown_date(commit, self.prefer_commit_date, now)),
            LogColumn::Commit => 0.,
            LogColumn::Signature => cells::ICON_COLUMN_WIDTH - CELL_PADDING,
        };
        let (left, right) = self.outer_sides(column);
        let gaps = if left { ADDITIONAL_GAP } else { 0. } + if right { ADDITIONAL_GAP } else { 0. };
        let stays = !matches!(column, LogColumn::Author | LogColumn::Date) || (checked - known) * 2 <= checked;
        ((data + CELL_PADDING).min(MAX_DYNAMIC_COLUMN_WIDTH) + gaps, stays)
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
                None if column.has_fixed_width() => self.column_width_from_data(column, &now, window, cx).0,
                // With no rows, a column keeps its width (`getColumnWidthFromData`'s
                // `getRowCount() <= 0`).
                None => {
                    match widths.get(&column).filter(|_| !self.stale_columns.borrow().contains(&column) || self.rows.is_empty()) {
                        Some(&width) => width,
                        None => {
                            let (width, stays) = self.column_width_from_data(column, &now, window, cx);
                            // Measured once rows have loaded (`myInitializedColumns`).
                            if stays && !self.rows.is_empty() {
                                widths.insert(column, width);
                                self.stale_columns.borrow_mut().remove(&column);
                            }
                            self.awaits_widths.set(self.awaits_widths.get() || !stays);
                            width
                        }
                    }
                }
            }
        };
        let mut view: Vec<f32> = self.columns.iter().map(|&column| if column.is_dynamic() { dynamic(column) } else { 0. }).collect();
        let others: f32 = view.iter().sum();
        if let Some(commit) = self.columns.iter().position(|&column| column == LogColumn::Commit) {
            view[commit] = (table_width - others).max(jolt_ui::table_header::MIN_COLUMN_WIDTH);
        }
        if view.iter().sum::<f32>() <= table_width || table_width <= 0. {
            return view;
        }
        let columns: Vec<_> = view.into_iter().map(jolt_ui::table_header::ColumnSpec::new).collect();
        jolt_ui::table_header::share_width(&columns, table_width)
    }

    /// The root column's width (`RootCellRenderer.getColumnWidth`): none for one path, else a stripe's or the
    /// widest name's.
    fn measure_root_column(&self, window: &Window, cx: &App) -> f32 {
        let paths = &self.rows.paths;
        if !paths.are_several() {
            return 0.;
        }
        if !self.path_names {
            return ROOT_INDICATOR_WIDTH;
        }
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let width =
            |text: &str| f32::from(jolt_ui::text_metrics::java_string_width(&format!("{text}  "), &font, theme.ui_font_size, window));
        let widest = (0..paths.paths.len()).map(|index| width(&paths.name(index))).fold(0., f32::max);
        (widest + 2. * ROOT_NAME_INSET).min(ROOT_NAME_MAX_WIDTH)
    }

    /// Where the columns after the root column start.
    fn columns_origin(&self) -> gpui::Point<Pixels> {
        let origin = self.table_scroll.0.borrow().base_handle.bounds().origin;
        point(origin.x + px(self.root_width), origin.y)
    }

    /// `RootCellRenderer.isTextShown`: the first of the rows with a path has its name, or the first one not hidden by more than
    /// half (`ScrollingUtil.getReadableRow`).
    fn shows_path_name(&self, row: usize, cx: &App) -> bool {
        let (offset, height) = (self.table_viewport(cx).offset, row_height(cx));
        let first = (offset / height).floor();
        let is_readable = offset - first * height <= (height * 0.5).round();
        let readable = (first as usize + usize::from(!is_readable)).min(self.rows.len().saturating_sub(1));
        row >= readable && (row == 0 || row == readable || self.rows.paths.at(row) != self.rows.paths.at(row - 1))
    }

    /// The root column's cell (`NewUiRootCellRenderer`): a stripe in the path's color, or its name over that color.
    fn render_root_cell(&self, row: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let paths = &self.rows.paths;
        let path = paths.at(row);
        let joins =
            |other: Option<usize>| path.is_some() && other.is_some_and(|other| other < paths.of_rows.len() && paths.at(other) == path);
        let mut cell = div().relative().flex_none().w(px(self.root_width)).h_full().overflow_hidden();
        if self.path_names {
            cell = cell.bg(jolt_ui::current_theme::tool_window::background(theme));
        }
        if let Some(index) = path {
            let color = repository_colors::color(index, paths.paths.len(), self.path_names, theme);
            let width = self.path_names.then_some(self.root_width - 2. * repository_colors::LEFT_GAP);
            cell = cell.child(repository_colors::stripe(color, width, joins(row.checked_sub(1)), joins(Some(row + 1))));
        }
        if let Some(index) = path.filter(|_| self.path_names && self.shows_path_name(row, cx)) {
            let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
            let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
            // `VcsLogUiUtil.getHorizontalTextPadding`: `SimpleColoredComponent`'s ipad and the insets, at both sides.
            let left = ROOT_NAME_INSET + jolt_ui::colored_text::IPAD_LEFT;
            let name = shorten_to_fit(&paths.name(index), self.root_width - 2. * left, &font, theme.ui_font_size, window);
            cell = cell.child(
                div()
                    .absolute()
                    .left(px(left))
                    .top(metrics.top_for_baseline(metrics.colored_component_baseline(row_height(cx) as i32)))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(jolt_ui::current_theme::tree::foreground(theme))
                    .child(name),
            );
        }
        // `RootCellRenderer.getTooltipText`.
        let key =
            if self.path_names { "vcs.log.click.to.collapse.paths.column.tooltip" } else { "vcs.log.click.to.expand.paths.column.tooltip" };
        let click = log_message(key, &[], cx);
        let tooltip = match path {
            Some(index) => format!("<html><b>{}</b><br/>{click}</html>", paths.paths[index].display()),
            None => click.to_string(),
        };
        let cell = cell.id(("log-root-cell", row)).cursor(gpui::CursorStyle::PointingHand).on_click(cx.listener(
            |this, event: &gpui::ClickEvent, _, cx| {
                if event.click_count() == 1 {
                    this.path_names = !this.path_names;
                    cx.emit(CommitTableEvent::LayoutChanged);
                    cx.notify();
                }
            },
        ));
        jolt_ui::help_tooltip::HelpTooltip::by_place(move |_, _| Some(tooltip.clone().into()))
            .wrap(cell, ("log-root-tooltip", row))
            .into_any_element()
    }

    /// The columns' width after the root column: the table's, less an opaque scroll bar's.
    fn table_width(&self, cx: &App) -> f32 {
        let scroll = self.table_scroll.0.borrow().base_handle.clone();
        let overflows = scroll.max_offset().y > px(0.);
        let room = if overflows && self.table_scrollbar.read(cx).takes_space(cx) { jolt_ui::scrollbar::THICKNESS } else { px(0.) };
        (f32::from(scroll.bounds().size.width - room) - self.root_width).max(0.)
    }

    /// The columns as the drag over the rows sees them.
    fn column_specs(&self, window: &Window, cx: &App) -> (Vec<jolt_ui::table_header::ColumnSpec>, f32) {
        let width = self.table_width(cx);
        let specs = self
            .view_widths(width, window, cx)
            .into_iter()
            .zip(&self.columns)
            .map(|(width, column)| jolt_ui::table_header::ColumnSpec {
                movable: !self.rows.is_empty(),
                resizable: column.is_resizable(),
                ..jolt_ui::table_header::ColumnSpec::new(width)
            })
            .collect();
        (specs, width)
    }

    /// A press over the rows (`InvisibleResizableHeader`'s `mousePressed`), and a double click
    /// on a dynamic column's edge (`MyMouseAdapter.mouseClicked`), which resets its width: the
    /// edge toward the commit column, which takes or gives the room.
    fn table_mouse_down(&mut self, event: &gpui::MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.graph_press = (event.click_count == 1).then_some(event.position);
        let origin = self.columns_origin();
        let (x, y) = (f32::from(event.position.x - origin.x), f32::from(event.position.y - origin.y));
        if x < 0. {
            return;
        }
        let (specs, width) = self.column_specs(window, cx);
        self.header_drag.press(&specs, width, x, y);
        // The table's `DoubleClickListener`: not while a column is resized.
        if event.click_count == 2 && !self.header_drag.resizing() && f32::from(event.position.y - origin.y) >= 0. {
            let row = (y + self.table_viewport(cx).offset) / row_height(cx);
            if (row as usize) < self.rows.len() {
                cx.emit(CommitTableEvent::DoubleClicked);
            }
        }
        if event.click_count == 2 {
            if self.reset_column_width_at(x, &specs) {
                cx.emit(CommitTableEvent::LayoutChanged);
            }
        }
        cx.notify();
    }

    /// Whether an edge was there.
    fn reset_column_width_at(&mut self, x: f32, specs: &[jolt_ui::table_header::ColumnSpec]) -> bool {
        let mut is_reset = false;
        let Some(at) = jolt_ui::table_header::column_at(specs, x) else { return false };
        let Some(commit) = self.columns.iter().position(|&column| column == LogColumn::Commit) else { return false };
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
            is_reset = true;
            if let Some((_, measured)) = self.measured_columns.borrow_mut().as_mut() {
                measured.remove(&column);
            }
        }
        is_reset
    }

    /// A drag over the rows: the resized widths, stored for the dynamic columns as they change
    /// (`MyTableColumnModel.propertyChange`), or the moved column (`moveColumn`).
    fn table_mouse_drag(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.header_drag.gesture().is_none() {
            return;
        }
        let origin = self.columns_origin();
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
                self.columns_selected.move_index(from, to);
            }
            None => {}
        }
        cx.notify();
    }

    fn table_mouse_up(&mut self, cx: &mut Context<Self>) {
        if self.header_drag.gesture().is_some() {
            self.header_drag.release();
            self.resize_widths = None;
            cx.emit(CommitTableEvent::LayoutChanged);
            cx.notify();
        }
    }

    /// A cell's renderer's preferred width (`getCellRendererAndBounds`): the commit column's
    /// graph, subject and labels (`RealCommitRendererComponent.getPreferredSize`), the others'
    /// text and padding, each with the New UI's gap on an outer side.
    fn cell_preferred_width(&self, index: usize, view: usize, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let commit = &self.rows.commit(index);
        let column = self.columns[view];
        let (font, size) = (self.cell_font(commit, column, cx), theme.ui_font_size);
        let width = |text: &str| f32::from(jolt_ui::text_metrics::java_string_width(text, &font, size, window));
        let left = if view == 0 { ADDITIONAL_GAP } else { 0. };
        let right = if view + 1 == self.columns.len() { ADDITIONAL_GAP } else { 0. };
        let content = match column {
            LogColumn::Commit => {
                let labels = self.labels(index, self.view_widths(self.table_width(cx), window, cx)[view], window, cx).width();
                let before_the_text = if LogOption::ReferencesOnTheLeft.is_on(cx) && labels > 0. { labels::RIGHT_PADDING } else { 0. };
                self.graph_and_message_width(index, window, cx) + before_the_text + labels
            }
            LogColumn::Signature => cells::ICON_COLUMN_WIDTH,
            _ => width(&cells::column_text(commit, column, self.prefer_commit_date, &Local::now())) + CELL_PADDING,
        };
        left + content + right
    }

    /// The mouse entered or left a cell: the cell under it is the handler's key
    /// (`AbstractExpandableItemsHandler.handleMouseEvent`).
    fn cell_hovered(&mut self, index: usize, view: usize, hovered: bool, window: &mut Window, cx: &mut Context<Self>) {
        let cell = (index, view);
        let next = if hovered {
            Some(cell)
        } else if self.hovered_cell == Some(cell) {
            None
        } else {
            return;
        };
        self.hovered_cell = next;
        let focused = self.table_focus.is_focused(window);
        self.expandable.hover_key(next, focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
    }

    /// `TableExpandableItemsHandler`'s selection listener (`updateSelection`): the selected cell,
    /// when one row and one column are selected, as the key, for a focused table only; and its
    /// focus listener.
    fn expandable_track_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.table_focus.is_focused(window) && window.is_window_active();
        self.expandable.focus_changed(focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
        if std::mem::take(&mut self.selection_unseen) {
            let key = self.selection.single_row().zip(self.columns_selected.single_row());
            self.expandable.selection_change(key, false, focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
        }
    }

    /// What tells of the labels at `x` of a row's commit cell (`GraphCommitCellRenderer.getTooltip`). For labels at the end the
    /// point (in the cell's data) counts from the column's width less theirs. The data starts after the New UI's gap, so their
    /// area begins that much before them.
    fn tip_of_labels(&self, row: usize, x: f32, window: &Window, cx: &App) -> Option<Tip> {
        let view = self.columns.iter().position(|&column| column == LogColumn::Commit)?;
        let width = self.view_widths(self.table_width(cx), window, cx)[view];
        let labels = self.labels(row, width, window, cx);
        let on_labels = if LogOption::ReferencesOnTheLeft.is_on(cx) {
            let x = x - self.graph_width(row, cx);
            (x > 0. && x <= labels.width()).then_some(x)
        } else {
            let x = x - (width - labels.width());
            (x >= 0. && labels.width() > 0.).then_some(x)
        };
        on_labels.map(|x| if labels.is_on_warning(x) { Tip::DetachedHead(row) } else { Tip::Labels(row) })
    }

    fn graph_width(&self, row: usize, cx: &App) -> f32 {
        self.rows.graph.row(row).map_or(0., |graph| graph_width(&graph, self.rows.graph.recommended_width, row_height(cx)))
    }

    /// The width that a row's renderer would like without its labels.
    fn graph_and_message_width(&self, row: usize, window: &Window, cx: &App) -> f32 {
        let commit = &self.rows.commit(row);
        let (font, size) = (self.cell_font(commit, LogColumn::Commit, cx), cx.theme().ui_font_size);
        let message = jolt_ui::text_metrics::java_text_width(&cells::shown_subject(commit), &font, size, window);
        (self.graph_width(row, cx) + message + COLORED_BORDERS).ceil()
    }

    /// The links in a row's subject as it is shown.
    fn subject_links(&self, row: usize, cx: &App) -> Vec<commit_links::Link> {
        let commit = &self.rows.commit(row);
        commit_links::subject_links(&cells::shown_subject(commit), &PrefixLinks::of(&commit.hash, cx))
    }

    /// The link at `x` in the data of a row's commit cell (`SimpleColoredComponent.getFragmentTagAt`), also where the labels cover it.
    fn link_at(&self, row: usize, x: f32, window: &Window, cx: &App) -> Option<SharedString> {
        let links = self.subject_links(row, cx);
        let view = self.columns.iter().position(|&column| column == LogColumn::Commit).filter(|_| !links.is_empty())?;
        let labels = if LogOption::ReferencesOnTheLeft.is_on(cx) {
            self.labels(row, self.view_widths(self.table_width(cx), window, cx)[view], window, cx).width()
        } else {
            0.
        };
        let left = self.graph_width(row, cx) + if labels > 0. { labels + labels::RIGHT_PADDING } else { 0. };
        let commit = &self.rows.commit(row);
        let (font, size) = (self.cell_font(commit, LogColumn::Commit, cx), cx.theme().ui_font_size);
        let subject = cells::shown_subject(commit);
        let end_of = |part: &str| left + jolt_ui::text_metrics::java_text_width(part, &font, size, window);
        links
            .into_iter()
            .find(|(range, _)| (end_of(&subject[..range.start])..end_of(&subject[..range.end])).contains(&x))
            .map(|(_, link)| link)
    }

    /// A click on a link in a subject (`MyLinkMouseListener.onClick`): whether there is one.
    fn follow_link(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((row, x, _)) = self.point_in_commit_cell(position, window, cx).filter(|_| self.expandable.is_enabled()) else {
            return false;
        };
        let Some(link) = self.link_at(row, x, window, cx) else { return false };
        match commit_links::target_commit(&link) {
            Some(hash) => cx.emit(CommitTableEvent::OpenCommit(hash.to_owned())),
            None => cx.open_url(&link),
        }
        true
    }

    /// The labels of a row in a commit column `width` wide (`RealCommitRendererComponent.customize` with `getAvailableWidth`).
    fn labels(&self, row: usize, width: f32, window: &Window, cx: &App) -> Labels {
        /// What the labels leave of a message at least, where they aren't compact.
        const DISPLAYED_MESSAGE_PART: f32 = 80.;
        let compact = LogOption::CompactReferences.is_on(cx);
        let groups = log_refs::label_groups(&self.rows.refs, &self.rows.hash(row).to_string(), compact, LogOption::TagNames.is_on(cx));
        if groups.is_empty() {
            return Labels::default();
        }
        let room = width - self.graph_width(row, cx);
        // On the left they are measured before the renderer has its text.
        let on_the_left = LogOption::ReferencesOnTheLeft.is_on(cx);
        let free = room - if on_the_left { COLORED_BORDERS } else { self.graph_and_message_width(row, window, cx) };
        let available = match compact {
            true => free.min((room / 3.).trunc()),
            false => free.max((room / 2.).trunc()).max(room - DISPLAYED_MESSAGE_PART),
        };
        Labels::new(&groups, available.max(0.), compact, window, cx)
    }

    /// The commit column's row under `position`, and the point in its data
    /// (`VcsLogGraphTable.getPointInCell`: from the cell's left after `getColumnDataRectLeft`'s
    /// New UI gap, and from the row's top), in whole points as AWT has them.
    fn point_in_commit_cell(&self, position: gpui::Point<Pixels>, window: &Window, cx: &App) -> Option<(usize, f32, f32)> {
        let view = self.columns.iter().position(|&column| column == LogColumn::Commit)?;
        let origin = self.columns_origin();
        let widths = self.view_widths(self.table_width(cx), window, cx);
        let left: f32 = widths[..view].iter().sum();
        let x = f32::from(position.x - origin.x).floor() - left;
        let y = f32::from(position.y - origin.y).floor() + self.table_viewport(cx).offset;
        if x < 0. || x >= widths[view] || y < 0. {
            return None;
        }
        let row = (y / row_height(cx)) as usize;
        if row >= self.rows.len() {
            return None;
        }
        let gap = if view == 0 { ADDITIONAL_GAP } else { 0. };
        Some((row, x - gap, y - row as f32 * row_height(cx)))
    }

    /// `GraphCommitCellController.findPrintElement`: what of the row's graph is under the point.
    fn print_element_at(&self, row: usize, x: f32, y: f32, window: &Window, cx: &App) -> Option<PrintElement> {
        graph_painter::print_element_at(&*self.rows.graph.row(row)?, x, y, &GraphMetrics::new(window.scale_factor(), row_height(cx)))
    }

    /// The shown rows a fragment can't pass through (`PermanentGraphInfo.getBranchNodeIds`, the
    /// commits of `RefsModel.branches`: `HEAD`, local and remote branches).
    pub(crate) fn pinned_rows(&self) -> HashSet<usize> {
        self.rows.refs.branch_targets().filter_map(|hash| self.rows.row_of(hash)).collect()
    }

    /// `CollapsedActionManager.getDottedEdge`, for a collapse's own edges (`isForDelegateGraph`):
    /// the element if it is one, else the first at the node.
    pub(crate) fn collapse_edge(&self, element: GraphElement) -> Option<(usize, usize)> {
        let mine = |up: usize, down: usize| self.rows.collapsed_edges.contains(&(self.rows.hash(up), self.rows.hash(down)));
        let edge = match element {
            GraphElement::Edge(edge) => (edge.kind == EdgeKind::Dotted).then_some((edge.up, edge.down)),
            GraphElement::Node(node) => {
                let edges = self.rows.graph.edges();
                edges.up(node).chain(edges.down(node)).find(|edge| edge.kind == EdgeKind::Dotted).map(|edge| (edge.up, edge.down))
            }
        }?;
        mine(edge.0, edge.1).then_some(edge)
    }

    /// `GraphCommitCellController.performMouseMove`: the pointer over an arrow highlights it and tells where it leads
    /// (`VisibleGraphImpl.performArrowAction`); elsewhere on the graph it highlights what a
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
        let element = self.print_element_at(row, x, y, window, cx);
        let mut is_on_link = false;
        if element.is_none() {
            let tip = if self.expandable.expanded().is_none() { self.tip_of_labels(row, x, window, cx) } else { None };
            if let Some(tip) = tip {
                let size = match tip {
                    Tip::DetachedHead(_) => labels::detached_head_tooltip(window, cx).size(),
                    _ => labels::refs_tooltip_size(
                        &log_refs::refs_tooltip_lines(&self.rows.refs, &self.rows.hash(row).to_string()),
                        window,
                        cx,
                    ),
                };
                // `showTooltip`: the expandable items handler goes off, its hint with it, so the
                // cell doesn't expand under the labels while their tooltip shows.
                self.expandable.set_enabled(false, cx);
                self.label_tooltip.show(tip.key(), position, size, |this: &mut Self| &mut this.label_tooltip, window, cx);
            } else {
                self.label_tooltip.mouse_moved_away(position, |this: &mut Self| &mut this.label_tooltip, window, cx);
                is_on_link = self.link_at(row, x, window, cx).is_some();
            }
        }
        let arrow = element.and_then(|element| match element {
            PrintElement::Half(half) if self.rows.has_arrow(row, half) => Some(half),
            _ => None,
        });
        let graph = self.rows.graph.row(row).filter(|_| self.rows.collapsible);
        let element = element.zip(graph).map(|(element, graph)| element.graph_element(&graph, row));
        let nodes = |nodes| (GraphSelection::Nodes(nodes), true);
        let (selection, hand) = if let Some(half) = arrow {
            (GraphSelection::Half(row, half), true)
        } else if let Some((up, down)) = element.and_then(|element| self.collapse_edge(element)) {
            nodes(HashSet::from([up, down]))
        } else if let Some((up, down)) =
            element.and_then(|element| self.rows.graph.edges().part_long_fragment(element, &self.pinned_rows()))
        {
            nodes(self.rows.graph.edges().middle_nodes(up, down, false))
        } else {
            Default::default()
        };
        if let Some(half) = arrow {
            self.show_arrow_tooltip(row, half, position, window, cx);
        }
        let hand = hand || is_on_link;
        if selection != self.graph_selection || hand != self.graph_hand {
            self.graph_selection = selection;
            self.graph_hand = hand;
            cx.notify();
        }
    }

    /// `calcToolTipDetails` for a cell: its renderer at its preferred width, while no column is
    /// dragged or resized.
    fn expanded_details(
        &mut self,
        key: &(usize, usize),
        bounds: gpui::Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<jolt_ui::expandable_items::ExpandableDetails> {
        let (index, view) = *key;
        if index >= self.rows.len() || self.header_drag.gesture().is_some() || self.resize_widths.is_some() {
            return None;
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
            border: jolt_ui::expandable_items::BORDER,
        };
        self.expanded_width = width;
        let background = self.row_background(index, window, cx);
        // The cell as it is now, drawn by the hint without reading the log.
        let column_width = self.view_widths(self.table_width(cx), window, cx)[view];
        let data = self.cell_data(index, view, column_width, window, cx);
        let painter: jolt_ui::expandable_items::ItemPainter = std::rc::Rc::new(move |_, cx| render_cell_data(&data, width, cx));
        Some(jolt_ui::expandable_items::ExpandableDetails { item, background, painter })
    }

    /// The background a row's cells paint under their content (`VcsLogGraphTable.getStyle`): the
    /// selection's, focused or not, the hovered row's, the current branch's, or the table's.
    fn row_background(&self, index: usize, window: &Window, cx: &App) -> Hsla {
        let theme = cx.theme();
        if self.selection.contains(index) {
            return if jolt_ui::popup_window::has_focus(&self.table_focus, window) {
                theme.color_chain(&["VersionControl.Log.Commit.selectionBackground", "List.selectionBackground"], 0x2E436E)
            } else {
                theme.color_chain(&["VersionControl.Log.Commit.selectionInactiveBackground", "List.selectionInactiveBackground"], 0x393B40)
            };
        }
        let highlight = self.rows.highlight_background(index, theme);
        let unselected = highlight.unwrap_or_else(|| jolt_ui::current_theme::tool_window::background(theme));
        if self.hovered_row == Some(index) {
            hovered_background(theme.color_opt("VersionControl.Log.Commit.hoveredBackground"), unselected)
        } else {
            unselected
        }
    }

    /// A cell's content (`VcsLogNewUiCellWrapper`: the outer columns hold the New UI's gap on their
    /// outer side, before or after the cell's renderer), `width` wide: as its column, or, expanded, as its renderer would like to
    /// be (`ExpandedItemRendererComponentWrapper`), its labels after its text.
    fn render_cell(&self, index: usize, view: usize, width: f32, window: &Window, cx: &App) -> AnyElement {
        render_cell_data(&self.cell_data(index, view, width, window, cx), width, cx)
    }

    /// What a cell's renderer draws, taken from the log: the hint draws a copy of it, so that its
    /// window never reads the log (GPUI runs an entity's window updates in the window that last
    /// drew it).
    fn cell_data(&self, index: usize, view: usize, column_width: f32, window: &Window, cx: &App) -> CellData {
        let commit = self.rows.commit(index);
        let graph = self.rows.graph.row(index);
        // `FromNodeIds.isSelected`: a node in the selection, an edge with both ends in it.
        let graph_selected = graph.as_ref().map_or((false, Vec::new()), |graph| {
            let halves = graph.edges.iter().enumerate();
            match &self.graph_selection {
                GraphSelection::Nodes(nodes) => {
                    let ends_in = |edge: graph::Edge| nodes.contains(&edge.up) && nodes.contains(&edge.down);
                    let selected = halves.map(|(_, half)| half.edge.kind != EdgeKind::NotRead && ends_in(half.edge));
                    (nodes.contains(&index), selected.collect())
                }
                GraphSelection::Half(row, selected) => (false, halves.map(|(half, _)| *row == index && half == *selected).collect()),
            }
        });
        let is_message = self.columns[view] == LogColumn::Commit;
        CellData {
            view,
            count: self.columns.len(),
            column: self.columns[view],
            is_head: self.rows.refs.head.as_deref() == Some(commit.hash.as_str()),
            row_background: self.row_background(index, window, cx),
            is_bold: self.is_bold(&commit, self.columns[view]),
            // A selected row has the selection's color (`TableCellState.modifyAttributes`).
            is_selected: self.selection.contains(index),
            is_gray: !self.selection.contains(index)
                && (self.rows.grays_merges && commit.parents.len() > 1
                    || self.rows.not_picked.as_ref().is_some_and(|not_picked| !not_picked.contains(&commit.hash))),
            subject_matches: match &self.rows.highlight {
                Some(filter) if is_message => filter.matching_ranges(&cells::shown_subject(&commit)),
                _ => Vec::new(),
            },
            subject_links: if is_message {
                self.subject_links(index, cx).into_iter().map(|(range, _)| range).collect()
            } else {
                Vec::new()
            },
            labels: if is_message { self.labels(index, column_width, window, cx) } else { Labels::default() },
            labels_on_the_left: LogOption::ReferencesOnTheLeft.is_on(cx),
            prefer_commit_date: self.prefer_commit_date,
            searched: self.speed_search.shown_matcher(),
            signature: self.signatures.known().get(&commit.hash).cloned(),
            graph,
            graph_selected,
            graph_width: self.graph_width(index, cx),
            commit,
        }
    }

    fn render_rows(&self, range: std::ops::Range<usize>, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme();
        let table_background = jolt_ui::current_theme::tool_window::background(theme);
        // `VcsLogGraphTable.getSelectionBackground`: focused or not.
        let selection = if jolt_ui::popup_window::has_focus(&self.table_focus, window) {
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
        let root_width = self.root_width;
        let lefts: Vec<f32> = widths.iter().scan(root_width, |x, width| Some(std::mem::replace(x, *x + width))).collect();
        // `SelectedRowType.tune`: beside a root column the selection starts at its column.
        let left_inset = if self.rows.paths.are_several() { 0. } else { SELECTION_INSET };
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
                let background = self.rows.highlight_background(index, cx.theme());
                let unselected_background = background.unwrap_or(table_background);
                // `VcsLogGraphTable.getStyle`: a hovered row that isn't selected takes the hovered
                // background in every cell, the labels' too.
                let hover = hovered_background(hovered, unselected_background);
                let is_hovered = !selected && self.hovered_row == Some(index);
                let group = SharedString::from(format!("log-row-{index}"));
                let expanded =
                    self.expandable.expanded().filter(|(row, _)| *row == index).map(|&(row, view)| (row, view, self.expanded_width));
                let root_cell = (root_width > 0.).then(|| self.render_root_cell(index, window, cx));
                let cell = |view: usize| {
                    let width = expanded.filter(|(_, expanded_view, _)| *expanded_view == view).map(|(_, _, width)| width);
                    self.render_cell(index, view, width.unwrap_or(widths[view]), window, cx)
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
                    .h(px(row_height(cx)))
                    .w_full()
                    .flex()
                    .when_some(background, |row, color| row.bg(color))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(root_width + left_inset))
                            .right(px(SELECTION_INSET))
                            .when(round_top, |d| d.rounded_tl(selection_radius).rounded_tr(selection_radius))
                            .when(round_bottom, |d| d.rounded_bl(selection_radius).rounded_br(selection_radius))
                            .when(selected, |d| d.bg(selection))
                            .when(is_hovered, |d| d.bg(hover)),
                    );
                row = row.children(root_cell);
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
                        .on_mouse_move(cx.listener(move |this, _, _, _| this.moved_over = Some((index, view))))
                        // Where the hovered cell is, for its hint.
                        .children(self.expandable.bounds_recorder(&(index, view)));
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
                            .left(px(if outer_left { left_inset } else { 0. }))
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
                            cx.emit(CommitTableEvent::ContextMenu(event.position));
                            return;
                        }
                        // A press on the graph's elements, and one on the root column, leaves the selection for the
                        // click (`shouldChangeSelect`, `VcsLogCellController.shouldSelectCell`).
                        if event.position.x < this.columns_origin().x {
                            this.selecting = None;
                            return;
                        }
                        if let Some((row, x, y)) = this.point_in_commit_cell(event.position, window, cx)
                            && this.print_element_at(row, x, y, window, cx).is_some()
                        {
                            this.selecting = None;
                            return;
                        }
                        // A press selects (`BasicTableUI.Handler.mousePressed`): the menu
                        // shortcut key toggles its row, Shift extends from the anchor.
                        let toggle = event.modifiers.secondary(cx);
                        this.selecting = Some(toggle);
                        let column = this.column_under(event.position, window, cx).unwrap_or(0);
                        this.change_selection((index, column), toggle, event.modifiers.shift, cx);
                    }),
                )
                // Moving with the button down extends the selection to the row under the pointer
                // (`mouseDragged`).
                .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, window, cx| {
                    if event.pressed_button == Some(gpui::MouseButton::Left)
                        && let Some(toggle) = this.selecting
                        && let Some(column) = this.column_under(event.position, window, cx)
                        && (this.selection.lead(), this.columns_selected.lead()) != (Some(index), Some(column))
                    {
                        this.change_selection((index, column), toggle, true, cx);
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
                        cx.emit(CommitTableEvent::ContextMenu(event.position));
                    }),
                )
                .into_any_element()
            })
            .collect()
    }

    fn render_table(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let search_popup = self.render_search_popup(self.visible_bounds().origin, window, cx);
        let scroll = self.table_scroll.0.borrow().base_handle.clone();
        // `VcsLogUiUtil.installScrollingAndProgress`: the table in a scroll pane with a
        // `ScrollableContentBorder` along the top, its line showing only while the table is
        // scrolled; an opaque scroll bar takes its width from the rows.
        let scrolled = scroll.offset().y < px(0.);
        let overflows = scroll.max_offset().y > px(0.);
        let room = if overflows && self.table_scrollbar.read(cx).takes_space(cx) { jolt_ui::scrollbar::THICKNESS } else { px(0.) };
        // VcsLogGraphTable is a JTable. Like BasicTableUI.paint, only build the
        // rows intersecting the clip, keeping the commit indices for selection.
        let table = uniform_list("log-table", self.rows.len(), cx.processor(|this, range, window, cx| this.render_rows(range, window, cx)))
            .track_scroll(&self.table_scroll)
            .size_full()
            .pr(room)
            .when(self.more.is_some(), |table| table.pb(px(DOTS_SIZE)));
        // `LastRowLoadingIcon.calculateBounds`: in the middle under the last row.
        let more = self.more.clone().map(|dots| {
            let width = self.root_width + self.table_width(cx);
            let top = px(self.rows.len() as f32 * row_height(cx)) + scroll.offset().y;
            // The last row's background goes on to the table's end (`paintFooter`).
            let last = self.rows.len().checked_sub(1).and_then(|last| self.rows.highlight_background(last, cx.theme()));
            let footer = div().absolute().top(top).bottom_0().left_0().right(room).when_some(last, |footer, color| footer.bg(color));
            let dots = div().absolute().top_0().left(px(((width - DOTS_SIZE) / 2.).trunc())).child(dots);
            div().absolute().top_0().left_0().size_full().overflow_hidden().child(footer.child(dots))
        });
        // The hidden header's cursor over the rows (`BasicTableHeaderUI.mouseMoved`): resizing
        // within `RESIZE_AREA` of an edge between columns, as long as there are rows and the
        // edge isn't the table's right one; moving while a column is dragged.
        let table_width = self.table_width(cx);
        let widths = self.view_widths(table_width, window, cx);
        let zones: Vec<f32> = if self.rows.is_empty() || self.header_drag.gesture().is_some() {
            Vec::new()
        } else {
            widths
                .iter()
                .scan(self.root_width, |x, width| Some(std::mem::replace(x, *x + width) + width))
                .zip(&self.columns)
                .filter(|(_, column)| column.is_resizable())
                .map(|(edge, _)| edge)
                .filter(|&edge| (self.root_width + table_width - edge).abs() > jolt_ui::table_header::RESIZE_AREA)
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
        // The table's `StatusText`, above the center.
        let empty = self.rows.is_empty().then(|| {
            let owner = gpui::size(self.root_width + table_width, self.table_viewport(cx).height);
            jolt_ui::status_text::status_lines((self.empty_text)(cx), owner, true, window, cx)
        });
        let tip = self.label_tooltip.painted().and_then(|key| match Tip::of_key(key) {
            Tip::Labels(row) => {
                let hash = (row < self.rows.len()).then(|| self.rows.hash(row).to_string())?;
                Some(labels::refs_tooltip(log_refs::refs_tooltip_lines(&self.rows.refs, &hash), window, cx))
            }
            Tip::DetachedHead(_) => Some(labels::detached_head_tooltip(window, cx).render(cx)),
            Tip::Arrow(row, half) => {
                self.rows.half(row, half)?;
                Some(TipText::new(&self.rows.arrow_text(row, half, cx), window, cx).render(cx))
            }
        });
        let tooltip = tip.and_then(|content| self.label_tooltip.render(content, window, cx));
        let view = cx.entity();
        // The table's keys (`TABLE_KEY_CONTEXT`'s keymap actions, then `ScrollingUtil`'s, then
        // the table's own), each context around the one before.
        let table = Self::with_speed_search_keys(div().id("log-table-focus"), cx)
            .children(search_popup)
            .on_key_down(cx.listener(Self::search_enter))
            // `IdeTooltipManager`'s `MOUSE_EXITED`: leaving the table takes its tooltip away at once,
            // and drops one still waiting to show (`hideCurrent`'s `showRequests.tryEmit(null)`).
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                if !*hovered {
                    this.label_tooltip.hide_now(false, |this: &mut Self| &mut this.label_tooltip, window, cx);
                    // `mouseExited`: the expandable items handler goes back on.
                    this.expandable.set_enabled(true, cx);
                }
            }))
            // `IdeTooltipManager`'s `MOUSE_PRESSED` (and `MOUSE_DRAGGED`): a press hides the tooltip.
            .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                this.label_tooltip.hide_now(true, |this: &mut Self| &mut this.label_tooltip, window, cx);
            }))
            .key_context(TABLE_KEY_CONTEXT)
            .track_focus(&self.table_focus)
            .on_action(cx.listener(|this, action: &jolt_ui::PerformAction, window, cx| {
                let handled = match action.id.as_ref() {
                    GO_TO_PARENT | GO_TO_CHILD => {
                        this.go_to_relative(action.id == GO_TO_PARENT, window, cx);
                        true
                    }
                    "Diff.ShowDiff" | "Diff.ShowStandaloneDiff" | REWORD | COPY_REVISION => {
                        cx.emit(CommitTableEvent::Perform(action.id.clone()));
                        true
                    }
                    jolt_ui::SHOW_CONTEXT_MENU => {
                        cx.emit(CommitTableEvent::ContextMenu(this.best_popup_position(window, cx)));
                        true
                    }
                    // The table is the copy provider (`VcsLogGraphTable.performCopy`).
                    "$Copy" if !this.selection.is_empty() => {
                        let text = this.copy_text();
                        jolt_ui::clipboard::write(text, cx);
                        true
                    }
                    id => list_selection::scrolling_action(id).is_some_and(|action| {
                        this.search_table_key(&list_selection::TableKey { action: action.into() }, cx)
                            || this.perform_table_action(action, cx)
                    }),
                };
                if !handled {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, key: &list_selection::TableKey, _, cx| {
                if !this.search_table_key(key, cx) && !this.perform_table_action(&key.action, cx) {
                    cx.propagate();
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| {
                    this.selecting = None;
                    // `mouseClicked`: released where it was pressed, once.
                    if this.graph_press.take() == Some(event.position)
                        && event.click_count == 1
                        && !this.follow_link(event.position, window, cx)
                    {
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
                this.expandable.set_enabled(true, cx);
                if event.pressed_button.is_none() && this.label_tooltip.painted().is_some() {
                    this.label_tooltip.owner_mouse_moved(event.position, |this: &mut Self| &mut this.label_tooltip, window, cx);
                }
                if event.pressed_button.is_none()
                    && !this.rows.is_empty()
                    && !this.header_drag.resizing()
                    && this.header_drag.moving().is_none()
                {
                    this.graph_mouse_move(event.position, window, cx);
                }
                // `handleMouseEvent` on each move: a key the hint dropped comes back.
                let hovered = this.moved_over.take();
                if this.expandable.is_enabled() {
                    let focused = this.table_focus.is_focused(window);
                    this.expandable.mouse_key(hovered, focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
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
            .children(self.first_jump(cx))
            .child(table)
            .children(more)
            .child({
                let view = cx.weak_entity();
                let laid_out = move |_, window: &mut Window, cx: &mut App| {
                    let look = |this: &mut Self, cx: &mut Context<Self>| {
                        this.commits_in_view(window, cx);
                        this.signatures_in_view(cx);
                        PrefixLinks::find(&this.rows, this.visible_rows(cx), cx);
                    };
                    view.update(cx, look).ok();
                };
                let input = self.can_search().then(|| (cx.entity(), self.table_focus.clone()));
                let typed = move |_, (), window: &mut Window, cx: &mut App| {
                    if let Some((table, focus)) = input {
                        jolt_ui::ide_scale::handle_input(window, &focus, SpeedSearchInput(table), cx);
                    }
                };
                gpui::canvas(laid_out, typed).absolute().size_0()
            })
            .children(empty)
            .children(tooltip)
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
            // A column's drag follows the pointer past the table too.
            .child(jolt_ui::mouse_drag::track_drag(
                view,
                |this: &mut Self, event, window, cx| {
                    if event.pressed_button == Some(gpui::MouseButton::Left) {
                        this.table_mouse_drag(event.position, window, cx);
                    }
                },
                |this, _, _, cx| this.table_mouse_up(cx),
            ));
        let table = div()
            .key_context(list_selection::TABLE_KEY_CONTEXT)
            .size_full()
            // `VcsLogGraphTable.getTableBackground`, a tool window's wherever it is.
            .bg(jolt_ui::current_theme::tool_window::background(cx.theme()))
            .child(div().key_context(list_selection::SCROLLING_KEY_CONTEXT).size_full().child(table));
        jolt_ui::scrollbar::vertical_pane(table, &scroll, &self.table_scrollbar, cx)
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(jolt_ui::scrollbar::content_border(scrolled, cx.theme()))
            .into_any_element()
    }
}

impl Render for CommitTable {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.root_width = self.measure_root_column(window, cx);
        self.expandable_track_selection(window, cx);
        self.render_table(window, cx)
    }
}

/// `VcsLogUiUtil.shortenTextToFit`: as many of the text's first characters as fit with "…" after them.
fn shorten_to_fit(text: &str, available: f32, font: &gpui::Font, size: Pixels, window: &Window) -> String {
    let fits = |text: &str| f32::from(jolt_ui::text_metrics::java_string_width(text, font, size, window)) <= available;
    if fits(text) {
        return text.to_owned();
    }
    let cut = |length: usize| format!("{}\u{2026}", text.chars().take(length).collect::<String>());
    (0..text.chars().count()).rev().map(cut).find(|text| fits(text)).unwrap_or_else(|| "\u{2026}".to_owned())
}
