// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/VcsLogGraphTable.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/GraphCommitCellController.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/SelectionSnapshot.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/highlighters/CurrentBranchHighlighter.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/highlighters/VcsLogCommitsHighlighter.java

//! The table of commits with their graph (`VcsLogGraphTable`), which the log and a file's history
//! show: its columns, selection, scrolling, the graph under the mouse, and the hints and tooltips
//! of its cells. Its owner gives it the rows and hears of the selection.

pub(crate) mod cells;
pub(crate) mod graph_painter;
pub(crate) mod labels;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use chrono::Local;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, point, px,
};
use jolt_git::{Commit, RefKind};
use jolt_ui::ActiveTheme as _;
use jolt_ui::date_format::pretty_date;
use jolt_ui::list_selection::{self, ListSelection, RowShape};
use jolt_ui::status_text::StatusLine;
use jolt_ui::uniform_list::{UniformListScrollHandle, uniform_list};

use crate::log_filters;
use crate::log_graph::{self, GraphElement, Row as GraphRow};
use crate::log_refs::LogRefs;
use cells::{
    ADDITIONAL_GAP, CELL_PADDING, CellData, LogColumn, SELECTION_INSET, author_presentation, hovered_background, render_cell_data,
    row_height,
};
use graph_painter::{GraphMetrics, graph_width};
use labels::label_width;

/// `VcsLogGraphTable.BORDER_THICKNESS`: how near a column's edge a double click resets its width.
const BORDER_THICKNESS: f32 = 3.;

/// Dynamic columns' widths measured from the data, and the UI font they were measured in.
type MeasuredColumns = ((SharedString, Pixels), HashMap<LogColumn, f32>);

/// `VcsLogGraphTable.MAX_ROWS_TO_CALC_WIDTH` and `MAX_DEFAULT_DYNAMIC_COLUMN_WIDTH`.
const MAX_ROWS_TO_CALC_WIDTH: usize = 1000;

const MAX_DYNAMIC_COLUMN_WIDTH: f32 = 300.;

/// The commits table's key context, where the keymap's actions that need the table focused
/// (`TABLE_ACTIONS`) are bound.
pub const TABLE_KEY_CONTEXT: &str = "GitLogTable";

/// The keymap actions the commits table performs while it has the focus
/// (`GoToParentOrChildAction`, enabled for a key only then); they come before `ScrollingUtil`'s.
pub const TABLE_ACTIONS: [&str; 2] = ["Vcs.Log.GoToParent", "Vcs.Log.GoToChild"];

/// `VcsLogUtil.MAX_SELECTED_COMMITS`: the most selected commits the log's actions take.
const MAX_SELECTED_COMMITS: usize = 1000;

/// What the table shows (`VisiblePack`): the commits, their graph, and what highlights them.
pub(crate) struct CommitRows {
    pub(crate) commits: Vec<Commit>,
    pub(crate) graph: Vec<GraphRow>,
    /// The shown graph as its actions walk it (`LinearGraph`): each row's edges, dotted ones too.
    pub(crate) lite_graph: log_graph::LiteGraph,
    /// Each shown row's parents (row, dotted) as the graph has them.
    pub(crate) graph_parents: Vec<Vec<(usize, bool)>>,
    /// The graph's recommended width in elements (`VisibleGraph.getRecommendedWidth`).
    pub(crate) recommended_width: usize,
    /// Whether clicks on the graph collapse it (`CollapsedController`), and the edges that stand
    /// for what they collapsed (upper and lower commit).
    pub(crate) collapsible: bool,
    pub(crate) collapsed_edges: Vec<(String, String)>,
    /// The rows of the commits `HEAD` reaches (`CurrentBranchHighlighter`).
    pub(crate) on_current_branch: HashSet<usize>,
    pub(crate) refs: Rc<LogRefs>,
    /// The users whose commits show in bold (`MyCommitsHighlighter`): the current one's names.
    pub(crate) bold_users: HashSet<log_filters::User>,
    /// The text filter, whose matches the subjects highlight.
    pub(crate) highlight: Option<crate::log_filter::TextFilter>,
}

impl Default for CommitRows {
    fn default() -> Self {
        Self {
            commits: Vec::new(),
            graph: Vec::new(),
            lite_graph: log_graph::LiteGraph::new(&[]),
            graph_parents: Vec::new(),
            recommended_width: 0,
            collapsible: false,
            collapsed_edges: Vec::new(),
            on_current_branch: HashSet::new(),
            refs: Default::default(),
            bold_users: HashSet::new(),
            highlight: None,
        }
    }
}

pub(crate) enum CommitTableEvent {
    /// The selection was set, maybe to the rows it had, or its commits changed under it.
    SelectionChanged,
    ContextMenu(gpui::Point<Pixels>),
    /// A click on an element of the graph (`GraphCommitCellController.performMouseClick`).
    GraphClicked(GraphElement),
}

/// The lines of the table's empty text, asked for while it has no rows.
type EmptyText = Rc<dyn Fn(&App) -> Vec<StatusLine>>;

pub(crate) struct CommitTable {
    rows: CommitRows,
    empty_text: EmptyText,
    /// The rows of the graph's nodes the pointer highlights, with the edges between them
    /// (`PrintElementPresentationManagerImpl`'s selection, `Selection.FromNodeIds`).
    graph_selection: HashSet<usize>,
    /// The pointer is on an element of the graph (`LinearGraphUtils.getCursor(true)`).
    graph_hand: bool,
    /// Where the left button went down on the commit column, for `mouseClicked`.
    graph_press: Option<gpui::Point<Pixels>>,
    /// The labels' tooltip (`GraphCommitCellController.showTooltip`), keyed by its row.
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
    /// The column selection's lead (`JTable.changeSelection` sets it to the clicked column), which
    /// with one selected row makes the selected cell.
    selected_column: Option<usize>,
    /// The row selection changed since the handler last saw it (`ListSelectionListener`).
    selection_unseen: bool,
    /// The table's focus, which colors its selection as focused.
    table_focus: FocusHandle,
    table_scroll: UniformListScrollHandle,
    table_scrollbar: Entity<jolt_ui::scrollbar::Scrollbar>,
    /// The author and date columns' widths, measured once from the first rows to load
    /// (`VcsLogGraphTable.myInitializedColumns`), and the UI font they were measured in. New rows
    /// leave them; only changed filters measure again, as would a new font here.
    measured_columns: std::cell::RefCell<Option<MeasuredColumns>>,
    /// The measured columns to measure again from the shown rows, as the filters changed
    /// (`updateDataPack` clearing `myInitializedColumns`).
    stale_columns: std::cell::RefCell<HashSet<LogColumn>>,
    /// The columns' order (`COLUMN_ID_ORDER`) and the widths the user gave the dynamic ones
    /// (`COLUMN_ID_WIDTH`), for the session: IntelliJ keeps them with the project.
    columns: Vec<LogColumn>,
    column_widths: HashMap<LogColumn, f32>,
    /// A column being moved or resized by dragging over the rows (`InvisibleResizableHeader`),
    /// and the columns' widths while one is resized.
    header_drag: jolt_ui::table_header::HeaderDrag,
    resize_widths: Option<Vec<f32>>,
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
        Self {
            rows: CommitRows::default(),
            empty_text: Rc::new(empty_text),
            graph_selection: HashSet::new(),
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
            selected_column: None,
            selection_unseen: false,
            table_focus: cx.focus_handle(),
            table_scrollbar,
            table_scroll,
            measured_columns: Default::default(),
            stale_columns: Default::default(),
            columns,
            column_widths: HashMap::new(),
            header_drag: Default::default(),
            resize_widths: None,
        }
    }

    pub(crate) fn rows(&self) -> &CommitRows {
        &self.rows
    }

    pub(crate) fn selection(&self) -> &ListSelection {
        &self.selection
    }

    /// `VcsLogGraphTable.updateDataPack`: other rows, the selection following its commits into
    /// them. The scroll position is kept by the commit at the top (`SelectionSnapshot.restore`)
    /// when `scroll`, else as it is; `permanent_changed` when the log itself was read again.
    pub(crate) fn set_rows(&mut self, rows: CommitRows, permanent_changed: bool, scroll: bool, cx: &mut Context<Self>) {
        let snapshot = self.scroll_snapshot(cx);
        let old = std::mem::replace(&mut self.rows, rows);
        self.graph_selection.clear();
        self.carry_selection(&old.commits, cx);
        if scroll {
            self.restore_scroll(snapshot, permanent_changed, cx);
        }
        cx.notify();
    }

    /// Measures the dynamic columns again from the next rows, as other filters do.
    pub(crate) fn measure_columns_again(&mut self) {
        self.stale_columns.borrow_mut().extend([LogColumn::Author, LogColumn::Date]);
    }

    /// Selects one row and brings it to the middle (`jumpToGraphRow`).
    pub(crate) fn jump_to_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.scroll_to_row(row, cx);
        self.set_selection(ListSelection::single(row), cx);
    }

    /// A click on the graph (`GraphCommitCellController.performMouseClick`), which the owner of
    /// the rows answers.
    fn graph_click(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.rows.collapsible
            && let Some((row, x, y)) = self.point_in_commit_cell(position, window, cx)
            && let Some(element) = self.graph_element_at(row, x, y, window, cx)
        {
            cx.emit(CommitTableEvent::GraphClicked(element));
        }
    }

    /// `SelectionSnapshot`'s scrolling: whether the table is at its top, and the commit to keep in
    /// place (the first selected row in view, else the first row in view) with its distance from
    /// the view's top.
    fn scroll_snapshot(&self, cx: &App) -> (bool, Option<(String, f32)>) {
        let viewport = self.table_viewport(cx);
        let Some((first, last)) = viewport.visible_rows().filter(|_| viewport.height > 0.) else { return (false, None) };
        let row = self.selection.rows().find(|row| (first..=last).contains(row)).unwrap_or(first);
        let target = self.rows.commits.get(row).map(|commit| (commit.hash.clone(), row as f32 * row_height(cx) - viewport.offset));
        (first == 0, target)
    }

    /// `SelectionSnapshot.restore` with scrolling: to the top when the log was read again while
    /// at its top, else the kept commit back at its distance from the view's top
    /// (`scrollRectToVisible` of a view's height from there), if it is still shown.
    fn restore_scroll(&self, (on_top, target): (bool, Option<(String, f32)>), permanent_changed: bool, cx: &App) {
        if on_top && permanent_changed {
            self.set_table_offset(0.);
            return;
        }
        let Some((hash, gap)) = target else { return };
        let Some(row) = self.rows.commits.iter().position(|commit| commit.hash == hash) else { return };
        let viewport = self.table_viewport(cx);
        let bottom = (self.rows.commits.len() as f32 * row_height(cx) - viewport.height).max(0.);
        self.set_table_offset((row as f32 * row_height(cx) - gap).max(0.).min(bottom));
    }

    /// The selection carried from `old` into the shown commits: each selected row, the anchor and
    /// the lead to their commit's new row; the panels follow.
    fn carry_selection(&mut self, old: &[Commit], cx: &mut Context<Self>) {
        let rows: HashMap<&str, usize> = self.rows.commits.iter().enumerate().map(|(row, commit)| (commit.hash.as_str(), row)).collect();
        self.selection.remap(|row| old.get(row).and_then(|commit| rows.get(commit.hash.as_str()).copied()));
        cx.emit(CommitTableEvent::SelectionChanged);
    }

    /// The selection as the debug port reports it.
    pub(crate) fn describe_selection(&self, cx: &App) -> String {
        let viewport = self.table_viewport(cx);
        let first = (viewport.offset / row_height(cx)).floor() as usize;
        let last = ((viewport.offset + viewport.height - 1.) / row_height(cx)).floor() as usize;
        let rows: Vec<String> = self.selection.rows().map(|row| row.to_string()).collect();
        let index = |row: Option<usize>| row.map_or(-1, |row| row as isize);
        let bounds = self.table_scroll.0.borrow().base_handle.bounds();
        format!(
            "rows={} anchor={} lead={} visible={first}..{} y={} view={},{} {}x{}",
            rows.join(","),
            index(self.selection.anchor()),
            index(self.selection.lead()),
            last.min(self.rows.commits.len().saturating_sub(1)),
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
    pub(crate) fn selected_commits(&self) -> Vec<&Commit> {
        self.selection.rows().filter_map(|row| self.rows.commits.get(row)).collect()
    }

    /// The selected commits the log's actions take (`VcsLogUtil.MAX_SELECTED_COMMITS` of them),
    /// cloned.
    pub(crate) fn action_commits(&self) -> Vec<Commit> {
        self.selected_commits().into_iter().take(MAX_SELECTED_COMMITS).cloned().collect()
    }

    /// The selected commit while only one is.
    pub(crate) fn selected_commit(&self) -> Option<&Commit> {
        self.selection.single_row().and_then(|row| self.rows.commits.get(row))
    }

    /// `Vcs.Log.GoToParent` and `GoToChild` (`GoToParentOrChildAction.getRowsToJump`): with one
    /// commit selected, its first parent or its first child among the shown commits, selected and
    /// centered (`jumpToGraphRow`).
    pub(crate) fn go_to_relative(&mut self, parent: bool, cx: &mut Context<Self>) {
        let Some(commit) = self.selected_commit().cloned() else { return };
        let target = if parent {
            commit.parents.first().and_then(|hash| self.rows.commits.iter().position(|c| &c.hash == hash))
        } else {
            self.rows.commits.iter().rposition(|c| c.parents.iter().any(|p| *p == commit.hash))
        };
        if let Some(row) = target {
            self.scroll_to_row(row, cx);
            self.set_selection(ListSelection::single(row), cx);
        }
    }

    /// `VcsLogGraphTable.scrollToRowIndex` with `vcs.log.table.show.centered`: a view's worth of
    /// rows around the row brought into view, so that it shows in the middle, or the view at the
    /// table's end.
    fn scroll_to_row(&self, row: usize, cx: &App) {
        let mut viewport = self.table_viewport(cx);
        let visible = viewport.visible_row_count();
        if visible <= 0 {
            viewport.scroll_rows_to_visible(row as isize, row as isize);
        } else {
            let last = self.rows.commits.len() as isize - 1;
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
    fn table_viewport(&self, cx: &App) -> list_selection::Viewport {
        let handle = &self.table_scroll.0.borrow().base_handle;
        list_selection::Viewport {
            offset: -f32::from(handle.offset().y),
            height: f32::from(handle.bounds().size.height),
            row_height: row_height(cx),
            rows: self.rows.commits.len(),
            is_list: false,
            inset: 0.,
            bar_room: 0.,
            ends: None,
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
        let mut viewport = self.table_viewport(cx);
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
        let mut viewport = self.table_viewport(cx);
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
        cx.emit(CommitTableEvent::SelectionChanged);
    }

    /// `VcsLogCommitsHighlighter.getStyle`: the current user's commits (`resolveCurrentUser`) in
    /// bold, unless they are the only user or the log is filtered by them alone
    /// (`isFilteredByCurrentUser`); in the New UI, with the author column shown, only in that
    /// column.
    fn highlights_author(&self, commit: &jolt_git::Commit) -> bool {
        self.rows.bold_users.contains(&log_filters::User::new(&commit.author, &commit.author_email))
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
        let rows = || self.rows.commits.iter().take(MAX_ROWS_TO_CALC_WIDTH);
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
                None => {
                    match widths.get(&column).filter(|_| !self.stale_columns.borrow().contains(&column) || self.rows.commits.is_empty()) {
                        Some(&width) => width,
                        None => {
                            let width = self.column_width_from_data(column, &now, window, cx);
                            // Measured once rows have loaded (`myInitializedColumns`).
                            if !self.rows.commits.is_empty() {
                                widths.insert(column, width);
                                self.stale_columns.borrow_mut().remove(&column);
                            }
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
            .map(|width| jolt_ui::table_header::ColumnSpec {
                movable: !self.rows.commits.is_empty(),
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
        let commit = &self.rows.commits[index];
        let column = self.columns[view];
        let left = if view == 0 { ADDITIONAL_GAP } else { 0. };
        let right = if view + 1 == self.columns.len() { ADDITIONAL_GAP } else { 0. };
        let content = match column {
            LogColumn::Commit => {
                let graph = self.rows.graph.get(index).map_or(0., |graph| graph_width(graph, self.rows.recommended_width, row_height(cx)));
                let labels = self.rows.refs.ref_label(&commit.hash).map_or(0., |label| label_width(&label, window, cx));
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
            let key = self.selection.single_row().zip(self.selected_column);
            self.expandable.selection_change(key, false, focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
        }
    }

    /// `GraphCommitCellRenderer.getTooltip`'s test for right-aligned labels: the point (in the
    /// cell's data) at or past the column's width less the labels' width. The data starts after
    /// the New UI's gap, so the area begins that much before the labels.
    fn on_labels(&self, row: usize, x: f32, window: &Window, cx: &App) -> bool {
        let Some(label) = self.rows.refs.ref_label(&self.rows.commits[row].hash) else { return false };
        let Some(view) = self.columns.iter().position(|&column| column == LogColumn::Commit) else { return false };
        let width = self.view_widths(self.table_width(cx), window, cx)[view];
        width - label_width(&label, window, cx) <= x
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
        let y = f32::from(position.y - origin.y).floor() + self.table_viewport(cx).offset;
        if x < 0. || x >= widths[view] || y < 0. {
            return None;
        }
        let row = (y / row_height(cx)) as usize;
        if row >= self.rows.commits.len() {
            return None;
        }
        let gap = if view == 0 { ADDITIONAL_GAP } else { 0. };
        Some((row, x - gap, y - row as f32 * row_height(cx)))
    }

    /// `GraphCommitCellController.findPrintElement`: the graph's element under the point.
    fn graph_element_at(&self, row: usize, x: f32, y: f32, window: &Window, cx: &App) -> Option<GraphElement> {
        graph_painter::graph_element_at(self.rows.graph.get(row)?, row, x, y, &GraphMetrics::new(window.scale_factor(), row_height(cx)))
    }

    /// The shown rows a fragment can't pass through (`PermanentGraphInfo.getBranchNodeIds`, the
    /// commits of `RefsModel.branches`: `HEAD`, local and remote branches).
    pub(crate) fn pinned_rows(&self) -> HashSet<usize> {
        let mut targets: HashSet<&str> = self.rows.refs.refs.iter().filter(|r| r.kind != RefKind::Tag).map(|r| r.target.as_str()).collect();
        targets.extend(self.rows.refs.head.as_deref());
        self.rows.commits.iter().enumerate().filter(|(_, commit)| targets.contains(commit.hash.as_str())).map(|(row, _)| row).collect()
    }

    /// `CollapsedActionManager.getDottedEdge`, for a collapse's own edges (`isForDelegateGraph`):
    /// the element if it is one, else the first at the node.
    pub(crate) fn collapse_edge(&self, element: GraphElement) -> Option<(usize, usize)> {
        let mine = |up: usize, down: usize| {
            let (up, down) = (&self.rows.commits[up].hash, &self.rows.commits[down].hash);
            self.rows.collapsed_edges.iter().any(|(a, b)| a == up && b == down)
        };
        let edge = match element {
            GraphElement::Edge(up, down, true) => Some((up, down)),
            GraphElement::Edge(..) => None,
            GraphElement::Node(node) => {
                let above = (0..node).find(|&up| self.rows.graph_parents[up].contains(&(node, true))).map(|up| (up, node));
                above.or_else(|| self.rows.graph_parents[node].iter().find(|(_, dotted)| *dotted).map(|&(down, _)| (node, down)))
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
        if self.graph_element_at(row, x, y, window, cx).is_none() {
            if self.expandable.expanded().is_none() && self.on_labels(row, x, window, cx) {
                let size = labels::refs_tooltip_size(&self.rows.refs.refs_tooltip_lines(&self.rows.commits[row].hash), window, cx);
                // `showTooltip`: the expandable items handler goes off, its hint with it, so the
                // cell doesn't expand under the labels while their tooltip shows.
                self.expandable.set_enabled(false, cx);
                self.label_tooltip.show(row as u64, position, size, |this: &mut Self| &mut this.label_tooltip, window, cx);
            } else {
                self.label_tooltip.mouse_moved_away(position, |this: &mut Self| &mut this.label_tooltip, window, cx);
            }
        }
        let element = self.graph_element_at(row, x, y, window, cx).filter(|_| self.rows.collapsible);
        let (selection, hand) = match element {
            Some(element) => {
                if let Some((up, down)) = self.collapse_edge(element) {
                    (HashSet::from([up, down]), true)
                } else if let Some((up, down)) = self.rows.lite_graph.part_long_fragment(element, &self.pinned_rows()) {
                    (self.rows.lite_graph.middle_nodes(up, down, false), true)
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
        if index >= self.rows.commits.len() || self.header_drag.gesture().is_some() || self.resize_widths.is_some() {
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
        let data = self.cell_data(index, view, window, cx);
        let painter: jolt_ui::expandable_items::ItemPainter =
            std::rc::Rc::new(move |window, cx| render_cell_data(&data, Some(width), window, cx));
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
        let current_branch = theme.color_or("VersionControl.Log.Commit.currentBranchBackground", 0x1D2336);
        let unselected = if self.rows.on_current_branch.contains(&index) {
            current_branch
        } else {
            jolt_ui::current_theme::tool_window::background(theme)
        };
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
        let commit = self.rows.commits[index].clone();
        let graph = self.rows.graph.get(index).cloned();
        // `FromNodeIds.isSelected`: a node in the selection, an edge with both ends in it.
        let graph_selected = graph.as_ref().map_or((false, Vec::new()), |graph| {
            let selected = &self.graph_selection;
            let edges = graph.edges.iter().map(|edge| selected.contains(&edge.nodes.0) && selected.contains(&edge.nodes.1)).collect();
            (selected.contains(&index), edges)
        });
        let graph_width = graph.as_ref().map_or(0., |graph| graph_width(graph, self.rows.recommended_width, row_height(cx)));
        CellData {
            view,
            count: self.columns.len(),
            column: self.columns[view],
            is_head: self.rows.refs.head.as_deref() == Some(commit.hash.as_str()),
            row_background: self.row_background(index, window, cx),
            is_me: self.highlights_author(&commit),
            subject_matches: self
                .rows
                .highlight
                .as_ref()
                .map(|filter| filter.matching_ranges(&commit.subject))
                .filter(|ranges| !ranges.is_empty()),
            label: self.rows.refs.ref_label(&commit.hash),
            graph,
            graph_selected,
            graph_width,
            commit,
        }
    }

    fn render_rows(&self, range: std::ops::Range<usize>, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme();
        let current_branch = theme.color_or("VersionControl.Log.Commit.currentBranchBackground", 0x1D2336);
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
                let background = self.rows.on_current_branch.contains(&index).then_some(current_branch);
                let unselected_background = background.unwrap_or(table_background);
                // `VcsLogGraphTable.getStyle`: a hovered row that isn't selected takes the hovered
                // background in every cell, the labels' too.
                let hover = hovered_background(hovered, unselected_background);
                let is_hovered = !selected && self.hovered_row == Some(index);
                let group = SharedString::from(format!("log-row-{index}"));
                let expanded =
                    self.expandable.expanded().filter(|(row, _)| *row == index).map(|&(row, view)| (row, view, self.expanded_width));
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
                    .h(px(row_height(cx)))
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
                            cx.emit(CommitTableEvent::ContextMenu(event.position));
                            return;
                        }
                        // A press on the graph's elements leaves the selection for the click
                        // (`shouldChangeSelect`, `GraphCommitCellController.shouldSelectCell`).
                        if let Some((row, x, y)) = this.point_in_commit_cell(event.position, window, cx)
                            && this.graph_element_at(row, x, y, window, cx).is_some()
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
                        cx.emit(CommitTableEvent::ContextMenu(event.position));
                    }),
                )
                .into_any_element()
            })
            .collect()
    }

    fn render_table(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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
            uniform_list("log-table", self.rows.commits.len(), cx.processor(|this, range, window, cx| this.render_rows(range, window, cx)))
                .track_scroll(&self.table_scroll)
                .size_full()
                .pr(room);
        // The hidden header's cursor over the rows (`BasicTableHeaderUI.mouseMoved`): resizing
        // within `RESIZE_AREA` of an edge between columns, as long as there are rows and the
        // edge isn't the table's right one; moving while a column is dragged.
        let table_width = self.table_width(cx);
        let widths = self.view_widths(table_width, window, cx);
        let zones: Vec<f32> = if self.rows.commits.is_empty() || self.header_drag.gesture().is_some() {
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
        // The table's `StatusText`, above the center.
        let empty = self.rows.commits.is_empty().then(|| {
            let owner = gpui::size(table_width, self.table_viewport(cx).height);
            jolt_ui::status_text::status_lines((self.empty_text)(cx), owner, true, window, cx)
        });
        let refs_tooltip = self
            .label_tooltip
            .painted()
            .and_then(|row| self.rows.commits.get(row as usize))
            .map(|commit| labels::refs_tooltip(self.rows.refs.refs_tooltip_lines(&commit.hash), window, cx));
        let tooltip = refs_tooltip.and_then(|content| self.label_tooltip.render(content, window, cx));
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
                    this.expandable.set_enabled(true, cx);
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
                this.expandable.set_enabled(true, cx);
                if event.pressed_button.is_none() && this.label_tooltip.painted().is_some() {
                    this.label_tooltip.owner_mouse_moved(event.position, |this: &mut Self| &mut this.label_tooltip, window, cx);
                }
                if event.pressed_button.is_none()
                    && !this.rows.commits.is_empty()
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
            .child(table)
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
        self.expandable_track_selection(window, cx);
        self.render_table(window, cx)
    }
}
