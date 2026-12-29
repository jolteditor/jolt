// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/table/JBTable.java
// - platform/platform-api/src/com/intellij/ui/table/TableView.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/DarculaTableHeaderUI.java
// - platform/core-ui/src/ui/TableCellState.java
// - platform/platform-api/src/com/intellij/ui/hover/TableHoverListener.java
// - platform/platform-impl/src/com/intellij/ui/TableActions.java
// - platform/platform-impl/src/com/intellij/ui/TableExpandableItemsHandler.java
// - platform/platform-impl/src/com/intellij/ui/TableHeaderExpandableItemsHandler.java

//! A table with a header (`JBTable` in its scroll pane): the header's column names over the rows,
//! one row selected at a time or several (`setSelectionMode`), the hovered row highlighted, the columns sharing the width as a
//! `JTable` shares it, and the empty text over a table with no rows. A cell or a column name cut
//! off at its column's edge shows whole in a hint (`TableExpandableItemsHandler`,
//! `TableHeaderExpandableItemsHandler`), which `JBTable` installs. A click on a column's name sorts the rows by it
//! ([`Table::set_sorting`]), and rows can be dragged to others' places ([`Table::set_row_dragging`]).
//!
//! Everything outside tells a row by its number in the model, wherever sorting puts it; only [`Table::selection`] is in places from
//! the top.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement,
    KeyBinding, MouseButton, MouseDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement as _, Styled, Window, actions,
    canvas, div, px,
};

use crate::colored_text::ColoredCell;
use crate::copied_rows::CopiesRows;
use crate::current_theme::table;
use crate::drop_target::DropPlace;
use crate::list_selection::{self, ListSelection, TableKey};
use crate::mouse_drag::{self, MouseDrag};
use crate::name_matcher::MinusculeMatcher;
use crate::row_dragging::{self, RowDragging, RowDrops, RowOwner};
use crate::scrollbar::{self, Axis, ScrollRange, Scrollbar};
use crate::speed_search::{Comparator, SpeedSearch, SpeedSearchHost, SpeedSearchInput};
use crate::table_header::{self, Change, ColumnSpec, HeaderDrag};
use crate::table_sorting::{RowFilter, SortKey, Sorting};
use crate::uniform_list::{ScrollStrategy, UniformListScrollHandle, uniform_list};
use crate::{ActiveTheme, FontMetrics};

type Footer = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

actions!(table, [SelectPreviousRow, SelectNextRow, Enter]);

/// The key context of a focused table, where the keymap's moves (`ACTIONS`) are bound too.
pub const KEY_CONTEXT: &str = "JoltTable";

/// `TableActions`, by whose shortcuts the keymap moves a table's selection, and the action of the table's action map each performs.
pub const ACTIONS: [(&str, &str); 21] = [
    ("Table-selectFirstRow", "selectFirstRow"),
    ("Table-selectFirstRowExtendSelection", "selectFirstRowExtendSelection"),
    ("Table-selectLastRow", "selectLastRow"),
    ("Table-selectLastRowExtendSelection", "selectLastRowExtendSelection"),
    ("Table-selectPreviousRow", "selectPreviousRow"),
    ("Table-selectPreviousRowExtendSelection", "selectPreviousRowExtendSelection"),
    ("Table-selectNextRow", "selectNextRow"),
    ("Table-selectNextRowExtendSelection", "selectNextRowExtendSelection"),
    ("Table-selectFirstColumn", "selectFirstColumn"),
    ("Table-selectLastColumn", "selectLastColumn"),
    ("Table-selectFirstColumnExtendSelection", "selectFirstColumnExtendSelection"),
    ("Table-selectLastColumnExtendSelection", "selectLastColumnExtendSelection"),
    ("Table-selectPreviousColumn", "selectPreviousColumn"),
    ("Table-selectPreviousColumnExtendSelection", "selectPreviousColumnExtendSelection"),
    ("Table-selectNextColumn", "selectNextColumn"),
    ("Table-selectNextColumnExtendSelection", "selectNextColumnExtendSelection"),
    ("Table-scrollUpChangeSelection", "scrollUpChangeSelection"),
    ("Table-scrollUpExtendSelection", "scrollUpExtendSelection"),
    ("Table-scrollDownChangeSelection", "scrollDownChangeSelection"),
    ("Table-scrollDownExtendSelection", "scrollDownExtendSelection"),
    ("Table-startEditing", START_EDITING),
];

/// `BasicTableUI.Actions.START_EDITING`.
const START_EDITING: &str = "startEditing";

/// `BasicTableUI`'s keys for a table that selects rows. Enter isn't among them
/// (`LookAndFeelThemeAdapter`, which leaves out its `selectNextRowCell`), but ends a speed search.
pub fn bind_keys(cx: &mut App) {
    crate::speed_search::bind_keys(KEY_CONTEXT, cx);
    cx.bind_keys([
        KeyBinding::new("up", SelectPreviousRow, Some(KEY_CONTEXT)),
        KeyBinding::new("down", SelectNextRow, Some(KEY_CONTEXT)),
        KeyBinding::new("enter", Enter, Some(KEY_CONTEXT)),
    ]);
    let keys =
        [("pageup", "scrollUpChangeSelection"), ("pagedown", "scrollDownChangeSelection"), ("f2", START_EDITING), ("escape", "cancel")];
    let keys = keys.into_iter().chain(list_selection::TABLE_KEYS).chain(CELL_KEYS);
    cx.bind_keys(keys.map(|(key, action)| KeyBinding::new(key, TableKey { action: action.into() }, Some(KEY_CONTEXT))).collect::<Vec<_>>());
}

/// The keys that go from cell to cell (`BasicTableUI`).
const CELL_KEYS: [(&str, &str); 11] = [
    ("tab", "selectNextColumnCell"),
    ("shift-tab", "selectPreviousColumnCell"),
    ("shift-enter", "selectPreviousRowCell"),
    ("left", "selectPreviousColumn"),
    ("right", "selectNextColumn"),
    ("home", "selectFirstColumn"),
    ("end", "selectLastColumn"),
    ("shift-left", "selectPreviousColumnExtendSelection"),
    ("shift-right", "selectNextColumnExtendSelection"),
    ("shift-home", "selectFirstColumnExtendSelection"),
    ("shift-end", "selectLastColumnExtendSelection"),
];

/// The default renderer's `JLabel` border merged with `JBTableHeader`'s indent
/// (`JBUI.Borders.empty(0, 8)`): the header text's left inset.
const HEADER_TEXT_INSET: f32 = 8.;
/// `Table.cellNoFocusBorder` (Darcula and IntelliJ themes), at the sides.
pub const CELL_INSET: f32 = 3.;
/// Its top and bottom.
const CELL_INSET_TOP: f32 = 2.;
/// `TableHeaderExpandableItemsHandler.getCellRendererAndBounds`: the room added to a column
/// name's renderer (`JBUI.scale(5)`).
const HEADER_HINT_EXTRA: f32 = 5.;
/// `Table.ascendingSortIcon` and `Table.descendingSortIcon`, with a `JLabel`'s gap before them.
const SORT_ICON: f32 = 16.;
const SORT_ICON_GAP: f32 = 4.;

/// A column: its name in the header and its preferred width (`TableColumn.setPreferredWidth`).
#[derive(Clone)]
pub struct TableColumn {
    pub name: SharedString,
    pub preferred_width: f32,
    /// `setMinWidth` and `setMaxWidth`.
    min_width: f32,
    max_width: f32,
}

impl TableColumn {
    pub fn new(name: impl Into<SharedString>, preferred_width: f32) -> Self {
        // `TableColumn`'s own limits.
        Self { name: name.into(), preferred_width, min_width: 15., max_width: i32::MAX as f32 }
    }

    /// The least and the most width the column takes when the table shares its width out.
    pub fn limits(mut self, min: f32, max: f32) -> Self {
        (self.min_width, self.max_width) = (min, max);
        self
    }
}

/// A cell's state for its renderer (`TableCellState`).
#[derive(Clone)]
pub struct CellState {
    pub selected: bool,
    /// Whether the mouse is over the row (`TableHoverListener.getHoveredRow`).
    pub hovered: bool,
    /// Whether the cell has the lead in a table with the focus.
    pub has_focus: bool,
    /// The cell's width.
    pub width: f32,
    /// The text color: the selection's while selected (`RenderingUtil.getForeground`).
    pub foreground: Hsla,
    /// The speed search's matcher while its popup shows, for the renderer to mark the matches.
    pub speed_search: Option<Rc<MinusculeMatcher>>,
}

pub enum TableEvent {
    SelectionChanged(Option<usize>),
    /// Two clicks on a row (`DoubleClickListener`).
    DoubleClicked(usize),
    /// The second press of a double click.
    DoublePressed(usize),
    /// A press on a cell, by its row and column, the number of the click and the place, after the selection it made (`editCellAt`).
    CellPressed(usize, usize, usize, gpui::Point<gpui::Pixels>),
    /// A press and release on a row (`mouseClicked`), after the selection the press made.
    Clicked {
        row: usize,
        modifiers: gpui::Modifiers,
        count: usize,
    },
    /// A press on a table that isn't focusable, for a listener that passes the focus on
    /// (`transferFocus`).
    Pressed,
    /// A drag in the header moved or resized a column (`columnMoved`, `columnMarginChanged`), which
    /// ends the editing of a cell.
    ColumnsChanged,
    /// A click on a column's name sorted the rows by it.
    Sorted(SortKey),
    /// A row was dropped on another, and the owner of the rows exchanges them ([`Table::set_row_dragging`]). The other place is
    /// selected then.
    RowsExchanged(usize, usize),
    /// A row was dropped at another, and the owner of the rows moves and selects it ([`Table::set_row_drops`]).
    RowDropped {
        row: usize,
        other: usize,
        place: DropPlace,
    },
    /// The menu of [`Table::set_popup_menu`] was asked for, at a window position.
    ContextMenu(gpui::Point<gpui::Pixels>),
    /// The rows were scrolled, or their number or the view's size changed (an `AdjustmentListener`
    /// on the scroll bar); or they have been laid out after [`Table::report_view`].
    ViewChanged,
    /// The speed search found a node of a tree table that no row shows.
    HiddenNodeFound(usize),
}

/// A cell, from its row, its column and its state: the renderer reads what the cell shows and
/// returns the painter drawing it, which must not read an entity (the hint paints it in a window
/// of its own; see [`crate::tree::Renderer`]).
type Renderer = dyn Fn(usize, usize, CellState, &mut Window, &mut App) -> crate::tree::CellPainter;

/// A cell's renderer's preferred width, from its row and column.
type CellWidth = dyn Fn(usize, usize, &mut Window, &mut App) -> f32;

/// What a cell says, by its row and column.
type CellText = dyn Fn(usize, usize, &App) -> String;

/// A cell as `ColoredTableCellRenderer` and `DefaultTableCellRenderer` draw it: with a frame over it while it has the focus
/// (`TableCellState.getBorder`).
pub fn framed_cell(cell: crate::tree::CellPainter, has_focus: bool) -> crate::tree::CellPainter {
    if !has_focus {
        return cell;
    }
    Rc::new(move |window, cx| {
        let color = table::focused_cell_border(cx.theme());
        let frame = div().absolute().inset_0().border_1().border_color(color);
        div().relative().size_full().child(cell(window, cx)).child(frame).into_any_element()
    })
}

/// What the speed search looks through (`getElementText`): one text for each row, or that of each cell.
#[derive(Clone)]
enum SearchText {
    Rows(Rc<dyn Fn(usize, &App) -> Option<String>>),
    Cells(Rc<CellText>),
    /// The nodes of a tree table.
    Nodes(Rc<dyn SearchedNodes>),
}

/// The nodes that the speed search of a tree table looks through, which can be more than the rows.
pub(crate) trait SearchedNodes {
    fn count(&self) -> usize;

    fn text(&self, index: usize, cx: &App) -> Option<String>;

    fn in_row(&self, row: usize) -> Option<usize>;

    /// The row of a node, unless it is under a collapsed one.
    fn row_of(&self, index: usize) -> Option<usize>;
}

pub struct Table {
    columns: Vec<TableColumn>,
    /// The columns from left to right, each by its place in `columns` (`convertColumnIndexToModel`).
    /// Everything else tells a column by that place, wherever it has been moved.
    order: Vec<usize>,
    /// The column that a drag in the header moves or resizes, and whether the drag has gone
    /// anywhere yet.
    header_drag: HeaderDrag,
    header_dragged: bool,
    /// The button that is down since a press in the header, any of which drags.
    header_button: Option<MouseButton>,
    header_bounds: Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    enabled: bool,
    /// The columns' widths from left to right at the last layout.
    widths: Vec<f32>,
    /// The rows that show (`JTable.getRowCount`), and all those of the model.
    row_count: usize,
    model_rows: usize,
    /// The model's rows with a height of their own.
    row_heights: std::collections::BTreeMap<usize, f32>,
    /// The model's rows that show, while the speed search leaves others out (`DefaultRowSorter.setRowFilter`).
    filter: Option<Rc<RowFilter>>,
    selection: ListSelection,
    /// While rows are left out, the model's rows that are selected with those among them, and the selection that shows
    /// (`JTable.SortManager.modelSelection`), after which another selection forgets them.
    model_selection: Option<(ListSelection, ListSelection)>,
    /// `ListSelectionModel.MULTIPLE_INTERVAL_SELECTION`: clicks with modifiers and drags select
    /// several rows.
    multiple: bool,
    /// The left button went down on a row and is still down.
    selecting: Option<Selecting>,
    click: crate::press::Click,
    sorting: Option<Sorting>,
    row_dragging: RowDragging,
    hovered: Option<usize>,
    /// `setVisibleRowCount`: the rows the preferred height makes room for.
    visible_row_count: usize,
    /// `setPreferredScrollableViewportSize`'s width.
    viewport_width: f32,
    empty_text: SharedString,
    /// The empty text's lines, with their links, instead of a text alone (`appendLine`).
    empty_lines: Option<crate::status_text::StatusLines>,
    renderer: Rc<Renderer>,
    cell_width: Option<Rc<CellWidth>>,
    /// Which rows' hints are square (`set_square_hints`).
    square_hints: Option<Rc<dyn Fn(usize) -> bool>>,
    search_text: Option<SearchText>,
    /// See [`Self::set_cell_text`].
    cell_text: Option<Rc<CellText>>,
    /// See [`Self::set_copied_text`].
    copied_text: Option<Rc<dyn Fn(usize, &App) -> Option<String>>>,
    /// Whether a row is one cell, the first column's, across all the columns.
    spanning: Option<Rc<dyn Fn(usize) -> bool>>,
    /// Where the mouse last was over a row: GPUI repeats its place when the rows change under it.
    mouse: Option<gpui::Point<gpui::Pixels>>,
    speed_search: SpeedSearch,
    focus_handle: FocusHandle,
    scroll_handle: UniformListScrollHandle,
    scrollbar: Entity<Scrollbar>,
    /// The cell under the mouse.
    hovered_cell: Option<(usize, usize)>,
    /// The places of the selected columns (`JTable.getColumnModel().getSelectionModel()`), which change with the rows
    /// (`JTable.changeSelection`) but show nowhere: the leads of both make the cell with the focus.
    columns_selected: ListSelection,
    /// The column of the cell being pressed, for its row.
    pressed_column: Option<usize>,
    start_editing: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
    /// The hint showing a cell cut off at its column's edge, keyed by the cell, and the selection
    /// and the rows' count its listeners last saw.
    expandable: crate::expandable_items::ExpandableItemsHandler<(usize, usize)>,
    expandable_seen: (Option<usize>, Option<usize>, usize),
    /// The header's: a column name cut off at its column's edge, keyed by the column.
    header_expandable: crate::expandable_items::ExpandableItemsHandler<usize>,
    look: TableLook,
    /// A component under the last row that scrolls with the rows (the table and it in one panel,
    /// `BorderLayout.SOUTH`), and its height.
    footer: Option<(f32, Footer)>,
    report_view: bool,
    popup_menu: bool,
    busy_icon: crate::spinning_icon::BusyIcon,
    /// The rows' view in the window, from the last paint.
    rows_bounds: Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
}

/// A press on the rows that goes on, which selects the row it is dragged to.
struct Selecting {
    toggle: bool,
    drag: MouseDrag,
}

/// How a table is set up beyond the default `JBTable`: no header (`setShowColumns(false)`), a
/// fixed row height, no hover (`TableHoverListener.DEFAULT.removeFrom`), a renderer that paints
/// its own rounded selection inset from the sides (`SelectablePanel` with
/// `configListRendererFixedHeight`), a background, not focusable, its selection always drawn as
/// focused (`RenderingUtil.ALWAYS_PAINT_SELECTION_AS_FOCUSED`), its empty text centered.
#[derive(Clone, Copy)]
pub struct TableLook {
    pub header: bool,
    pub row_height: Option<f32>,
    pub hover: bool,
    /// The selection's inset from each side and its arc.
    pub panel_selection: Option<(f32, f32)>,
    /// `ALWAYS_PAINT_SELECTION_AS_FOCUSED`: the selection painted focused while the window is
    /// active.
    pub background: Option<Hsla>,
    pub focusable: bool,
    pub always_focused: bool,
    /// Whether its renderer paints the selection focused whatever has the focus
    /// (`UIUtil.getListBackground(selected, true)`).
    pub selection_focused: bool,
    pub empty_text_above_center: bool,
    /// The insets above the first row and below the last, when the rows are a list's
    /// (`JList.getInsets`).
    pub list_inset: f32,
    /// Moving the mouse selects the row under it (`setAutoselectOnMouseMove`).
    pub hover_selects: bool,
    /// Whether rows can be selected (`setRowSelectionAllowed`).
    pub selectable: bool,
    /// Whether Tab goes from cell to cell, rather than on from the table (`JBTable.resetDefaultFocusTraversalKeys`).
    pub tab_in_cells: bool,
    /// Whether Home and End go to the first and the last row, rather than along the row (`MultiStateElementsChooser.installActions`).
    pub home_and_end_in_rows: bool,
    /// The lines after the rows and the columns (`setShowGrid`, a `JTable`'s default).
    pub grid: bool,
    /// Whether dragging in the header moves and resizes the columns (`JTableHeader`'s
    /// `setReorderingAllowed` and `setResizingAllowed`).
    pub reorderable: bool,
    pub resizable: bool,
}

impl Default for TableLook {
    fn default() -> Self {
        Self {
            header: true,
            row_height: None,
            hover: true,
            panel_selection: None,
            background: None,
            focusable: true,
            always_focused: false,
            selection_focused: false,
            empty_text_above_center: true,
            list_inset: 0.,
            hover_selects: false,
            selectable: true,
            tab_in_cells: true,
            home_and_end_in_rows: false,
            grid: false,
            reorderable: true,
            resizable: true,
        }
    }
}

impl EventEmitter<TableEvent> for Table {}

impl Focusable for Table {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Table {
    /// A table of `columns` whose cells `renderer` draws, given the row, the column and the cell's
    /// state.
    pub fn new(
        columns: Vec<TableColumn>,
        renderer: impl Fn(usize, usize, CellState, &mut Window, &mut App) -> crate::tree::CellPainter + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let scroll_handle = UniformListScrollHandle::new();
        let scrollbar = {
            let handle = scroll_handle.clone();
            let this = cx.weak_entity();
            cx.new(move |_| {
                Scrollbar::new(Axis::Vertical, false, move |offset, _, cx| {
                    let base = handle.0.borrow().base_handle.clone();
                    let current = base.offset();
                    base.set_offset(gpui::point(current.x, -offset));
                    this.update(cx, |_, cx| cx.notify()).ok();
                })
            })
        };
        let viewport_width = columns.iter().map(|column| column.preferred_width).sum();
        Self {
            order: (0..columns.len()).collect(),
            columns,
            header_drag: HeaderDrag::default(),
            header_dragged: false,
            header_button: None,
            header_bounds: Default::default(),
            enabled: true,
            widths: Vec::new(),
            row_count: 0,
            row_heights: Default::default(),
            model_rows: 0,
            filter: None,
            selection: ListSelection::new(),
            model_selection: None,
            multiple: false,
            selecting: None,
            click: Default::default(),
            sorting: None,
            row_dragging: RowDragging::default(),
            hovered: None,
            visible_row_count: 4,
            viewport_width,
            // `StatusText.getDefaultEmptyText`.
            empty_text: "Nothing to show".into(),
            empty_lines: None,
            renderer: Rc::new(renderer),
            cell_width: None,
            square_hints: None,
            search_text: None,
            cell_text: None,
            copied_text: None,
            spanning: None,
            mouse: None,
            speed_search: SpeedSearch::new(Comparator::DEFAULT),
            focus_handle: cx.focus_handle().tab_stop(true),
            scroll_handle,
            scrollbar,
            hovered_cell: None,
            columns_selected: ListSelection::new(),
            pressed_column: None,
            start_editing: None,
            expandable: Default::default(),
            expandable_seen: (None, None, 0),
            header_expandable: Default::default(),
            look: TableLook::default(),
            footer: None,
            report_view: false,
            popup_menu: false,
            busy_icon: Default::default(),
            rows_bounds: Default::default(),
        }
    }

    pub fn set_renderer(
        &mut self,
        renderer: impl Fn(usize, usize, CellState, &mut Window, &mut App) -> crate::tree::CellPainter + 'static,
    ) {
        self.renderer = Rc::new(renderer);
    }

    /// What F2 does where cells can be edited: starting it, or ending it when a cell's editor has the focus.
    pub fn set_start_editing(&mut self, start: impl Fn(&mut Window, &mut App) + 'static) {
        self.start_editing = Some(Rc::new(start));
    }

    pub fn set_look(&mut self, look: TableLook) {
        self.look = look;
    }

    /// `setExpandableItemsEnabled`, for the cells and the header. A table whose parent isn't a
    /// viewport has them off (`TableExpandableItemsHandler.isEnabled`).
    pub fn set_expandable_items_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.expandable.set_enabled(enabled, cx);
        self.header_expandable.set_enabled(enabled, cx);
    }

    /// The empty text by its lines, read as the empty table paints.
    pub fn set_empty_lines(&mut self, lines: impl Fn(&App) -> Vec<crate::status_text::StatusLine> + 'static) {
        self.empty_lines = Some(Rc::new(lines));
    }

    pub fn set_empty_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        if text != self.empty_text {
            self.empty_text = text;
            cx.notify();
        }
    }

    /// The cells' renderers' preferred widths, by which a cell cut off at its column's edge shows
    /// whole in a hint.
    pub fn set_cell_width(&mut self, width: impl Fn(usize, usize, &mut Window, &mut App) -> f32 + 'static) {
        self.cell_width = Some(Rc::new(width));
    }

    /// The rows whose renderer isn't a `SelectablePanel` but has one in it, as the ones of `listCellRenderer` do: their hints are
    /// square and as wide as the row, whatever [`TableLook::panel_selection`] says (`findSelectablePanel`).
    pub fn set_square_hints(&mut self, square: impl Fn(usize) -> bool + 'static) {
        self.square_hints = Some(Rc::new(square));
    }

    /// Typing over the table searches its rows' texts (`SpeedSearchBase` with a comparator that
    /// matches anywhere and not by humps).
    /// What a cell says, by its row and column, for Copy: a row's cells with tabs between them (`BasicTableUI`'s transfer handler).
    /// Without it a row's text to search is copied.
    pub fn set_cell_text(&mut self, text: impl Fn(usize, usize, &App) -> String + 'static) {
        self.cell_text = Some(Rc::new(text));
    }

    /// What Copy takes of a row instead, for a table with a transfer handler of its own.
    pub fn set_copied_text(&mut self, text: impl Fn(usize, &App) -> Option<String> + 'static) {
        self.copied_text = Some(Rc::new(text));
    }

    /// Typing finds the rows by a text of each.
    pub fn set_search_text(&mut self, text: impl Fn(usize, &App) -> Option<String> + 'static) {
        self.search_text = Some(SearchText::Rows(Rc::new(text)));
    }

    /// Typing finds the cells one after the other by the text of each (`TableSpeedSearch.installOn`), which is also what is copied.
    pub fn set_search_cells(&mut self, text: impl Fn(usize, usize, &App) -> String + 'static) {
        let text: Rc<CellText> = Rc::new(text);
        self.cell_text.get_or_insert_with(|| text.clone());
        self.search_text = Some(SearchText::Cells(text));
    }

    /// Typing finds the nodes of a tree table.
    pub(crate) fn set_searched_nodes(&mut self, nodes: impl SearchedNodes + 'static) {
        self.search_text = Some(SearchText::Nodes(Rc::new(nodes)));
    }

    /// While something is typed only the rows it is found in show (`TableSpeedSearch.setFilteringMode`).
    pub fn set_filtering(&mut self) {
        self.sorting.get_or_insert_with(Sorting::none);
        self.speed_search.set_sticky();
    }

    /// `RenderingUtil.isFocused`: with `ALWAYS_PAINT_SELECTION_AS_FOCUSED`, while its window is active.
    fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.look.selection_focused
            || (self.look.always_focused && crate::popup_window::is_active(window, cx))
            // Not when a cell's editor has it.
            || crate::popup_window::has_focus(&self.focus_handle, window)
    }

    /// The selection of a row `width` wide whose renderer paints its own (`SelectablePanel`), `inset` from its sides.
    fn panel_selection((inset, arc): (f32, f32), width: gpui::Pixels, focused: bool, cx: &App) -> gpui::Div {
        let color = table::selection_background(cx.theme(), focused);
        div().absolute().top_0().h_full().left(px(inset)).w(width - px(2. * inset)).rounded(px(arc / 2.)).bg(color)
    }

    /// The background a row paints under its cells: the selection's, the hovered row's, or the
    /// table's.
    fn row_background(&self, index: usize, focused: bool, cx: &App) -> Hsla {
        let theme = cx.theme();
        if self.selection.contains(index) {
            table::selection_background(theme, focused)
        } else if self.look.hover && self.hovered == Some(index) {
            // `JBTable.prepareRenderer`: a translucent hover painted once, over the table's
            // background (`ColorUtil.alphaBlending`).
            let hovered = table::hover_background(theme);
            if hovered.a < 1. { crate::color_util::alpha_blending(hovered, table::background(theme)) } else { hovered }
        } else {
            self.look.background.unwrap_or_else(|| table::background(theme))
        }
    }

    /// `getIntercellSpacing`: the grid's lines, which `getCellRect(row, column, false)` leaves out.
    fn spacing(&self) -> f32 {
        if self.look.grid { 1. } else { 0. }
    }

    /// `prepareRenderer`'s `hasFocus`.
    fn is_focused_cell(&self, row: usize, column: usize, window: &Window) -> bool {
        self.selected_column() == Some(column)
            && self.selection.lead() == Some(row)
            && self.focus_handle.is_focused(window)
            && window.is_window_active()
    }

    /// `TableExpandableItemsHandler.getCellRendererAndBounds`: the cell's renderer at its
    /// preferred width (`getCellRect`), over its row's background.
    fn expanded_details(
        &mut self,
        key: &(usize, usize),
        bounds: gpui::Bounds<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<crate::expandable_items::ExpandableDetails> {
        let (row, column) = *key;
        if row >= self.row_count || column >= self.columns.len() {
            return None;
        }
        let width = (self.cell_width.clone()?)(self.row_at_place(row), column, window, cx);
        let focused = self.is_focused(window, cx) || crate::popup_window::contains_focus(&self.focus_handle, window, cx);
        let theme = cx.theme();
        let selected = self.selection.contains(row);
        let state = CellState {
            selected,
            hovered: self.hovered == Some(row),
            has_focus: self.is_focused_cell(row, column, window),
            width,
            foreground: if selected {
                table::selection_foreground(theme, focused)
            } else if self.enabled {
                table::foreground(theme)
            } else {
                table::disabled_foreground(theme)
            },
            speed_search: self.speed_search.shown_matcher(),
        };
        // `findSelectablePanel`: a renderer painting its own selection rounds the hint with its
        // arc and leaves out its inset.
        let square = self.square_hints.as_ref().is_some_and(|square| square(self.row_at_place(row)));
        let (inset, arc) = self.look.panel_selection.filter(|_| !square).unwrap_or((0., 0.));
        let item = crate::expandable_items::ExpandedItem {
            cell: gpui::Bounds::new(bounds.origin, gpui::size(px(width), bounds.size.height)),
            visible_right: bounds.right(),
            arc,
            inset_right: inset,
            border: crate::expandable_items::BORDER,
        };
        let painter = (self.renderer.clone())(self.row_at_place(row), column, state, window, cx);
        let Some(panel) = self.look.panel_selection.filter(|_| square && selected) else {
            let background = self.row_background(row, focused, cx);
            return Some(crate::expandable_items::ExpandableDetails { item, background, painter });
        };
        // The selection ends in the hint.
        let background = self.look.background.unwrap_or_else(|| table::background(cx.theme()));
        let painter: crate::expandable_items::ItemPainter = Rc::new(move |window, cx| {
            let selection = Self::panel_selection(panel, px(width), focused, cx);
            div().relative().size_full().child(selection).child(painter(window, cx)).into_any_element()
        });
        Some(crate::expandable_items::ExpandableDetails { item, background, painter })
    }

    /// `TableHeaderExpandableItemsHandler.getCellRendererAndBounds`: the column name's renderer
    /// (its text inside the header's indent) and 5 more, a pixel shorter than the header.
    fn header_details(
        &mut self,
        column: &usize,
        bounds: gpui::Bounds<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<crate::expandable_items::ExpandableDetails> {
        let name = self.columns.get(*column)?.name.clone();
        let width = self.header_cell_width(*column, window, cx) + HEADER_HINT_EXTRA;
        let theme = cx.theme();
        let item = crate::expandable_items::ExpandedItem {
            cell: gpui::Bounds::new(bounds.origin, gpui::size(px(width), bounds.size.height)),
            visible_right: bounds.right(),
            arc: 0.,
            inset_right: 0.,
            border: crate::expandable_items::BORDER,
        };
        let background = table::header_background(theme);
        let (foreground, top) = (table::header_foreground(theme), header_text_top(Self::header_height(cx) as i32 - 1, cx));
        let line_height = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx).line_height();
        let sorted = self.sort_icon(*column).map(|icon| {
            let font = crate::fonts::ui_font(&theme.ui_font_family);
            (icon, f32::from(crate::text_metrics::java_string_width(&name, &font, theme.ui_font_size, window)))
        });
        let cell_height = Self::header_height(cx) - 1.;
        let painter: crate::tree::CellPainter = Rc::new(move |_, _| {
            div()
                .relative()
                .size_full()
                .text_color(foreground)
                .child(
                    div().absolute().left(px(HEADER_TEXT_INSET)).top(top).line_height(line_height).whitespace_nowrap().child(name.clone()),
                )
                .children(sorted.map(|(icon, width)| sort_icon_at(icon, HEADER_TEXT_INSET + width, cell_height)))
                .into_any_element()
        });
        Some(crate::expandable_items::ExpandableDetails { item, background, painter })
    }

    /// `TableExpandableItemsHandler`'s listeners: a change of the selection or of the rows makes
    /// the selected cell the key when one row and one column are selected (`updateSelection`), for
    /// a focused table only; and the focus's.
    fn expandable_track(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus_handle.is_focused(window) && window.is_window_active();
        self.expandable.focus_changed(focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
        self.header_expandable.follow_owner(|this| &mut this.header_expandable, Self::header_details, window, cx);
        let selected = self.selection.single_row();
        let column = self.columns_selected.single_row().map(|place| self.column_at_place(place));
        let seen = (selected, column, self.row_count);
        if seen != self.expandable_seen {
            self.expandable_seen = seen;
            let key = selected.zip(column);
            self.expandable.selection_change(key, false, focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
        }
    }

    /// The model's rows changed (`fireTableDataChanged`): the selection is cleared.
    pub fn set_row_count(&mut self, rows: usize, cx: &mut Context<Self>) {
        self.model_rows = rows;
        self.row_heights.clear();
        self.hovered = None;
        self.selecting = None;
        if !self.selection.is_empty() {
            cx.emit(TableEvent::SelectionChanged(None));
        }
        self.selection.reset();
        self.columns_selected.reset();
        self.model_selection = None;
        self.sort(cx);
        cx.notify();
    }

    /// The rows became `rows` others, `map` telling where a row is among them: the selection stays with its rows.
    pub fn change_rows(&mut self, rows: usize, map: impl Fn(usize) -> Option<usize>, cx: &mut Context<Self>) {
        self.model_rows = rows;
        self.selecting = None;
        self.hovered = self.hovered.filter(|row| *row < rows);
        self.sort_mapped(map, cx);
        cx.notify();
    }

    /// A row was inserted at `row` (`fireTableRowsInserted`): the selection moves with its rows.
    pub fn insert_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.model_rows += 1;
        if self.sorting.is_some() {
            self.sort_mapped(|at| Some(if at >= row { at + 1 } else { at }), cx);
        } else {
            self.row_count = self.model_rows;
            self.move_heights(|at| Some(if at >= row { at + 1 } else { at }));
            let before = self.selection.clone();
            self.selection.insert_row(row);
            if self.selection != before {
                cx.emit(TableEvent::SelectionChanged(self.selection.lead()));
            }
        }
        cx.notify();
    }

    /// Rows were added after the last (`fireTableRowsInserted`): the selection stays.
    pub fn append_rows(&mut self, rows: usize, cx: &mut Context<Self>) {
        self.model_rows += rows;
        self.sort_mapped(Some, cx);
        cx.notify();
    }

    /// What the rows show changed (`fireTableRowsUpdated`), so they may be in another order (`setSortsOnUpdates`).
    pub fn rows_updated(&mut self, cx: &mut Context<Self>) {
        self.sort_mapped(Some, cx);
        cx.notify();
    }

    /// Sorts the rows by the column whose name is clicked (`setRowSorter`).
    pub fn set_sorting(&mut self, sorting: Option<Sorting>, cx: &mut Context<Self>) {
        let places = self.sorting.take();
        self.sorting = sorting;
        self.keep_selection(places, Some, cx);
        cx.notify();
    }

    /// The column the rows are sorted by.
    pub fn sort_key(&self) -> Option<SortKey> {
        self.sorting.as_ref().and_then(Sorting::key)
    }

    fn sort(&mut self, cx: &App) {
        let count = self.model_rows;
        self.row_count = self.sorting.as_mut().map_or(count, |sorting| sorting.sort(count, self.filter.as_deref(), cx));
    }

    fn sort_mapped(&mut self, map: impl Fn(usize) -> Option<usize>, cx: &mut Context<Self>) {
        let places = self.sorting.clone();
        self.keep_selection(places, map, cx);
    }

    /// `JTable.sortedTableChanged`: sorts the rows, whose places were those of `before`, and leaves the selection with its rows, `map`
    /// telling where a row is now.
    fn keep_selection(&mut self, before: Option<Sorting>, map: impl Fn(usize) -> Option<usize>, cx: &mut Context<Self>) {
        let selection = self.selection.clone();
        let kept = self.model_selection.take().filter(|(_, shown)| *shown == selection).map(|(rows, _)| rows);
        let mut rows = kept.unwrap_or_else(|| {
            let mut rows = selection.clone();
            rows.remap(|place| before.as_ref().map_or(Some(place), |before| before.row_at(place)));
            rows
        });
        rows.remap(&map);
        self.move_heights(map);
        self.sort(cx);
        self.selection = rows.clone();
        if let Some(sorting) = &self.sorting {
            self.selection.remap(|row| sorting.place_of(row));
            self.selection.anchor_at_lead();
        }
        if self.filter.is_some() {
            self.model_selection = Some((rows, self.selection.clone()));
        }
        if self.selection != selection {
            cx.emit(TableEvent::SelectionChanged(self.selected()));
        }
    }

    /// The heights stay with their rows, `map` telling where a row is now.
    fn move_heights(&mut self, map: impl Fn(usize) -> Option<usize>) {
        let heights = std::mem::take(&mut self.row_heights);
        self.row_heights = heights.into_iter().filter_map(|(row, height)| Some((map(row)?, height))).collect();
    }

    /// Gives a row a height of its own, or that of the others again (`JTable.setRowHeight(row, height)`).
    pub fn set_row_height(&mut self, row: usize, height: Option<f32>, cx: &mut Context<Self>) {
        match height {
            Some(height) => self.row_heights.insert(row, height),
            None => self.row_heights.remove(&row),
        };
        cx.notify();
    }

    /// How high the rows are that have no height of their own (`JTable.getRowHeight()`).
    pub fn usual_row_height(&self, cx: &App) -> f32 {
        self.effective_height(cx)
    }

    /// `TableUtil.scrollSelectionToVisible`.
    pub fn scroll_selection_to_visible(&mut self, cx: &mut Context<Self>) {
        let Some((first, last)) = self.selection.min().zip(self.selection.max()) else { return };
        let mut viewport = self.viewport(cx);
        viewport.scroll_rows_to_visible(first as isize, last as isize);
        self.set_view_offset(viewport.offset);
        cx.notify();
    }

    /// How high a row is (`JTable.getRowHeight(row)`).
    pub fn height_of_row(&self, row: usize, cx: &App) -> f32 {
        self.row_heights.get(&row).copied().unwrap_or_else(|| self.effective_height(cx))
    }

    /// Where each row ends, where they aren't all as high.
    fn row_ends(&self, cx: &App) -> Option<Rc<[f32]>> {
        let ends = |end: &mut f32, place| {
            *end += self.height_of_row(self.row_at_place(place), cx);
            Some(*end)
        };
        (!self.row_heights.is_empty()).then(|| (0..self.row_count).scan(0., ends).collect())
    }

    /// How high all rows are together.
    fn rows_height(&self, cx: &App) -> f32 {
        self.row_ends(cx).map_or(self.row_count as f32 * self.effective_height(cx), |ends| ends.last().copied().unwrap_or(0.))
    }

    /// The row of the model at a place from the top (`convertRowIndexToModel`).
    pub fn row_at_place(&self, place: usize) -> usize {
        self.sorting.as_ref().and_then(|sorting| sorting.row_at(place)).unwrap_or(place)
    }

    /// The place from the top of a row of the model (`convertRowIndexToView`).
    pub fn place_of_row(&self, row: usize) -> usize {
        self.shown_place(row).unwrap_or(row)
    }

    /// The same, none for a row that the speed search leaves out.
    fn shown_place(&self, row: usize) -> Option<usize> {
        self.sorting.as_ref().map_or(Some(row), |sorting| sorting.place_of(row))
    }

    /// Lets a row be dragged onto another one that it `may_exchange` places with, which [`TableEvent::RowsExchanged`] then asks for.
    pub fn set_row_dragging(&mut self, may_exchange: impl Fn(usize, usize, &App) -> bool + 'static) {
        self.row_dragging.set(may_exchange);
    }

    /// Lets a row be dragged into, above or below others, which [`TableEvent::RowDropped`] then tells.
    pub fn set_row_drops(&mut self, drops: RowDrops<usize>) {
        self.row_dragging.set_drops(drops);
    }

    pub fn row_count(&self) -> usize {
        self.row_count
    }

    pub fn set_footer(&mut self, footer: Option<(f32, Footer)>, cx: &mut Context<Self>) {
        self.footer = footer;
        cx.notify();
    }

    /// Emits [`TableEvent::ViewChanged`] once the rows have been laid out.
    pub fn report_view(&mut self, cx: &mut Context<Self>) {
        self.report_view = true;
        cx.notify();
    }

    /// The table has a menu (`setComponentPopupMenu`): a press that asks for it
    /// ([`TableEvent::ContextMenu`]) reaches none of the table's own mouse listeners
    /// (`JComponent.processMouseEvent`), so it doesn't select. On Windows the release asks, after
    /// a press that does select.
    pub fn set_popup_menu(&mut self, popup_menu: bool) {
        self.popup_menu = popup_menu;
    }

    /// Shows that the rows are being worked out (`setPaintBusy`).
    pub fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        if self.busy_icon.set(busy, cx) {
            cx.notify();
        }
    }

    /// Where a popup for the table goes (`PopupFactoryImpl.guessBestPopupLocation`): the bottom left
    /// of the row selected last, scrolled into view.
    pub fn popup_location(&mut self, cx: &mut Context<Self>) -> Option<gpui::Point<gpui::Pixels>> {
        let row = self.selection.lead().max(self.selection.anchor())?;
        let (view, _) = self.view(cx);
        let bounds = self.rows_bounds.get();
        let (mut top, height) = self.row_extent(row, cx);
        let row_top = top + f32::from(view.offset);
        if top + height <= 0. || top >= f32::from(view.viewport) {
            // `scrollRectToVisible`.
            top = if top < 0. { 0. } else { f32::from(view.viewport) - height };
            let handle = self.scroll_handle.0.borrow().base_handle.clone();
            handle.set_offset(gpui::point(handle.offset().x, px(top - row_top)));
            cx.notify();
        }
        Some(bounds.origin + gpui::point(px(0.), px(top + height - 1.)))
    }

    /// The rows' scroll model, and their height.
    pub fn view(&self, cx: &App) -> (ScrollRange, f32) {
        (self.scrollbar.read(cx).range().get(), self.rows_height(cx) + 2. * self.look.list_inset)
    }

    pub fn set_columns(&mut self, columns: Vec<TableColumn>, cx: &mut Context<Self>) {
        self.order = (0..columns.len()).collect();
        self.header_drag.release();
        self.columns = columns;
        cx.notify();
    }

    pub fn set_visible_row_count(&mut self, rows: usize) {
        self.visible_row_count = rows;
    }

    pub fn set_viewport_width(&mut self, width: f32) {
        self.viewport_width = width;
    }

    /// TableView adds Table.cellNoFocusBorder to ColumnInfo.getWidth.
    pub fn fixed_first_column(&mut self, width: f32) {
        // TableView also includes two pixels for vertical grid lines.
        self.set_first_column_width(width + 2. * CELL_INSET + 2.);
    }

    /// A first column of a set width (`TableColumn.setMinWidth` and `setMaxWidth`), the others
    /// taking the rest.
    pub fn set_first_column_width(&mut self, width: f32) {
        if let Some(first) = self.columns.first_mut() {
            *first = TableColumn::new(first.name.clone(), width).limits(width, width);
        }
    }

    /// `TableColumn.setMinWidth` for each column, which its preferred width isn't below either.
    pub fn set_least_widths(&mut self, least: &[f32], cx: &mut Context<Self>) {
        for (column, least) in self.columns.iter_mut().zip(least) {
            if column.min_width != *least {
                column.min_width = *least;
                column.preferred_width = column.preferred_width.max(*least);
                cx.notify();
            }
        }
    }

    /// `setEnabled`: a disabled table takes no input, its text and its header's grey.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        cx.notify();
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// A column's width at the last layout.
    pub fn column_width(&self, column: usize) -> f32 {
        self.widths.get(self.column_place(column)).copied().unwrap_or_default()
    }

    /// How many columns are left of a column (`convertColumnIndexToView`).
    pub fn column_place(&self, column: usize) -> usize {
        self.order.iter().position(|shown| *shown == column).unwrap_or(column)
    }

    /// The column with `place` others left of it (`convertColumnIndexToModel`).
    pub fn column_at_place(&self, place: usize) -> usize {
        self.order.get(place).copied().unwrap_or(place)
    }

    /// The rows `spanning` tells are one cell, the first column's, across the table.
    pub fn set_spanning_rows(&mut self, spanning: impl Fn(usize) -> bool + 'static) {
        self.spanning = Some(Rc::new(spanning));
    }

    fn effective_height(&self, cx: &App) -> f32 {
        self.look.row_height.unwrap_or_else(|| Self::row_height(cx))
    }

    /// The header's height, none when the table shows no header.
    fn shown_header_height(&self, cx: &App) -> f32 {
        if self.look.header { Self::header_height(cx) } else { 0. }
    }

    /// `setRowSelectionAllowed`.
    pub fn set_selectable(&mut self, selectable: bool) {
        self.look.selectable = selectable;
    }

    /// `setSelectionMode(MULTIPLE_INTERVAL_SELECTION)`.
    pub fn set_multiple_selection(&mut self) {
        self.multiple = true;
    }

    /// `JTable.getSelectedRow`: the first selected row.
    pub fn selected(&self) -> Option<usize> {
        self.selection.min().map(|place| self.row_at_place(place))
    }

    /// The model's rows that are selected (`getSelectedRows`, each through `convertRowIndexToModel`).
    pub fn selected_rows(&self) -> Vec<usize> {
        self.selection.rows().map(|place| self.row_at_place(place)).collect()
    }

    /// Whether the popup with the text to search for is open.
    pub fn is_searching(&self) -> bool {
        self.speed_search.is_active()
    }

    pub fn end_search(&mut self, cx: &mut Context<Self>) {
        self.hide_search(cx);
    }

    /// Whether several rows can be selected.
    pub fn is_multiple(&self) -> bool {
        self.multiple
    }

    /// The places of the selected rows, with their anchor and lead.
    pub fn selection(&self) -> &ListSelection {
        &self.selection
    }

    /// The column of the cell that has the lead (`JTable.getColumnModel().getSelectionModel()`'s).
    pub fn selected_column(&self) -> Option<usize> {
        self.columns_selected.lead().map(|place| self.column_at_place(place))
    }

    /// `setColumnSelectionInterval` with one column, or none.
    pub fn set_selected_column(&mut self, column: Option<usize>) {
        self.columns_selected = column.map_or_else(ListSelection::new, |column| ListSelection::single(self.column_place(column)));
    }

    /// The places of the selected columns, with their anchor and lead.
    pub fn columns_selected(&self) -> &ListSelection {
        &self.columns_selected
    }

    /// Selects one row, or none, and shows it.
    pub fn select(&mut self, row: Option<usize>, cx: &mut Context<Self>) {
        self.select_place(row.and_then(|row| self.shown_place(row)), cx);
    }

    fn select_place(&mut self, row: Option<usize>, cx: &mut Context<Self>) {
        let row = row.filter(|row| *row < self.row_count);
        if let Some(row) = row
            && self.selection.single_row() != Some(row)
        {
            self.scroll_handle.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        self.set_selection(row.map_or_else(ListSelection::new, ListSelection::single), cx);
    }

    /// `TableUtil.selectRows` and `scrollSelectionToVisible`: selects rows, and shows the first of them.
    pub fn select_rows(&mut self, rows: &[usize], cx: &mut Context<Self>) {
        let mut selection = ListSelection::new();
        for place in rows.iter().filter_map(|&row| self.shown_place(row)).filter(|place| *place < self.row_count) {
            selection.add_interval(place, place);
        }
        if let Some(first) = selection.min() {
            self.scroll_handle.scroll_to_item(first, ScrollStrategy::Nearest);
        }
        self.set_selection(selection, cx);
    }

    fn set_selection(&mut self, selection: ListSelection, cx: &mut Context<Self>) {
        if self.selection != selection && (self.look.selectable || selection.is_empty()) {
            let same_rows = self.selection.rows().eq(selection.rows());
            self.selection = selection;
            if !same_rows {
                cx.emit(TableEvent::SelectionChanged(self.selected()));
                cx.notify();
            }
        }
    }

    /// The rows in their viewport.
    fn viewport(&self, cx: &App) -> list_selection::Viewport {
        let handle = &self.scroll_handle.0.borrow().base_handle;
        list_selection::Viewport {
            offset: -f32::from(handle.offset().y),
            height: f32::from(handle.bounds().size.height),
            row_height: self.effective_height(cx),
            rows: self.row_count,
            is_list: false,
            inset: self.look.list_inset,
            bar_room: 0.,
            ends: self.row_ends(cx),
        }
    }

    fn set_view_offset(&self, offset: f32) {
        let handle = &self.scroll_handle.0.borrow().base_handle;
        handle.set_offset(gpui::point(handle.offset().x, px(-offset)));
    }

    /// An action of the table's action map (`list_selection::perform`), the view following.
    /// Returns whether it is one.
    pub fn perform_action(&mut self, action: &str, cx: &mut Context<Self>) -> bool {
        let (mut selection, mut viewport) = (self.selection.clone(), self.viewport(cx));
        if !list_selection::perform(action, &mut selection, &mut viewport) {
            return false;
        }
        self.set_view_offset(viewport.offset);
        self.set_selection(selection, cx);
        cx.notify();
        true
    }

    /// `ScrollingUtil.moveUp` and `moveDown` for a list whose selection goes round.
    pub fn move_cyclic(&mut self, down: bool, cx: &mut Context<Self>) {
        self.change_view(cx, |selection, viewport| list_selection::move_cyclic(selection, viewport, if down { 1 } else { -1 }));
    }

    /// `setSelectedIndex` and `ScrollingUtil.ensureIndexIsVisible` for a move in `direction`.
    pub fn select_towards(&mut self, row: usize, direction: isize, cx: &mut Context<Self>) {
        self.change_view(cx, |selection, viewport| {
            selection.set_interval(row, row);
            viewport.ensure_index_visible(row as isize, direction);
        });
    }

    /// The rows the view shows, in part or whole (`ScrollingUtil.getVisibleRowCount`).
    pub fn visible_row_count(&self, cx: &App) -> usize {
        self.viewport(cx).visible_row_count().max(0) as usize
    }

    fn change_view(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ListSelection, &mut list_selection::Viewport)) {
        let (mut selection, mut viewport) = (self.selection.clone(), self.viewport(cx));
        change(&mut selection, &mut viewport);
        self.set_view_offset(viewport.offset);
        self.set_selection(selection, cx);
        cx.notify();
    }

    /// The row height of a table whose cells are `ColoredTableCellRenderer`s with the border the table gives them.
    pub fn bordered_row_height(cx: &App) -> f32 {
        Self::row_height(cx).max(ColoredCell::preferred_height(cx) + 2. * CELL_INSET_TOP)
    }

    /// `JBTable.getRowHeight`: the tallest renderer's (a colored cell's without a border), at least the label font's
    /// height and `Table.rowHeight`.
    pub fn row_height(cx: &App) -> f32 {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        ColoredCell::preferred_height(cx).max(metrics.height as f32).max(table::row_height(theme))
    }

    /// The header's height (`DarculaTableHeaderUI.getPreferredSize`): the renderer's (a label in
    /// the header font), at least `TableHeader.height`.
    pub fn header_height(cx: &App) -> f32 {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        (metrics.height as f32).max(table::header_height(theme))
    }

    /// The scroll pane's preferred size: the header over the rows' preferred viewport
    /// (`JBTable.getPreferredScrollableViewportSize` with the decorator's `FORCE_VISIBLE_ROW_COUNT_KEY`):
    /// the rows there are, and `Table.rowHeight` for each missing up to the visible count.
    pub fn preferred_size(&self, cx: &App) -> gpui::Size<f32> {
        let rows = if self.row_count == 0 {
            // JBTable.getPreferredScrollableViewportSize adds another half
            // row for ide.preferred.scrollable.viewport.extra.space.
            let height = table::row_height(cx.theme());
            height * self.visible_row_count as f32 + (height / 2.).floor()
        } else {
            let row_height = self.effective_height(cx);
            row_height * self.visible_row_count as f32
                + if self.row_count > self.visible_row_count { (row_height / 2.).floor() } else { 0. }
        };
        gpui::size(self.viewport_width, Self::header_height(cx) + rows)
    }

    /// The table's scroll pane's minimum size, the header in its column header viewport and no
    /// border (`ScrollPaneLayout.minimumLayoutSize`).
    pub fn scroll_pane_minimum_size() -> gpui::Size<f32> {
        let (width, height) = crate::scrollbar::scroll_pane_minimum_size(0., true);
        gpui::size(width, height)
    }

    /// The columns' widths from left to right in a table `width` wide (`JTable.doLayout` with
    /// `AUTO_RESIZE_SUBSEQUENT_COLUMNS` and no column resized).
    fn column_widths(&self, width: f32) -> Vec<f32> {
        let widths: Vec<_> = self
            .order
            .iter()
            .map(|&column| &self.columns[column])
            .map(|column| (column.preferred_width as i64, column.min_width as i64..=column.max_width as i64))
            .collect();
        resize_columns(&widths, width as i64).into_iter().map(|width| width as f32).collect()
    }

    /// The columns as a drag in the header sees them.
    fn column_specs(&self) -> Vec<ColumnSpec> {
        let limits = self.order.iter().map(|&column| (self.columns[column].min_width, self.columns[column].max_width));
        self.widths.iter().zip(limits).map(|(&width, limits)| ColumnSpec { limits, ..ColumnSpec::new(width) }).collect()
    }

    /// How far from the header's left a point is, in whole pixels as a `MouseEvent` has it.
    fn header_x(&self, position: gpui::Point<gpui::Pixels>) -> f32 {
        f32::from(position.x - self.header_bounds.get().left()).floor()
    }

    fn header_pressed(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let x = self.header_x(event.position);
        self.header_drag.press_header(&self.column_specs(), (self.look.reorderable, self.look.resizable), x);
        (self.header_button, self.header_dragged) = (Some(event.button), false);
        cx.notify();
    }

    fn header_dragged(&mut self, event: &gpui::MouseMoveEvent, cx: &mut Context<Self>) {
        if self.header_button.is_none() || event.pressed_button != self.header_button {
            return;
        }
        self.header_dragged = true;
        if self.header_drag.gesture().is_none() {
            return;
        }
        let x = self.header_x(event.position);
        match self.header_drag.drag(&self.column_specs(), self.widths.iter().sum(), x, 0.) {
            Some(Change::Widths(widths)) => self.set_widths(widths),
            Some(Change::Moved { from, to }) => {
                let column = self.order.remove(from);
                self.order.insert(to, column);
                self.columns_selected.move_index(from, to);
                // Until the next layout.
                let width = self.widths.remove(from);
                self.widths.insert(to, width);
            }
            None => {}
        }
        cx.emit(TableEvent::ColumnsChanged);
        cx.notify();
    }

    fn header_released(&mut self, event: &gpui::MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.header_button != Some(event.button) {
            return;
        }
        self.header_button = None;
        self.header_drag.release();
        // `AbstractExpandableItemsHandler`: the release tells which column the pointer is over now.
        let header = self.header_bounds.get().contains(&event.position);
        let under = table_header::column_at(&self.column_specs(), self.header_x(event.position)).filter(|_| header);
        let under = under.map(|place| self.order[place]);
        self.header_expandable.mouse_key(under, false, |this| &mut this.header_expandable, Self::header_details, window, cx);
        cx.notify();
        let Some(column) = under.filter(|_| !self.header_dragged && event.button == MouseButton::Left) else { return };
        // `JBTableHeader.processMouseEvent`: every second click on an edge.
        let specs = self.column_specs();
        let edge = table_header::column_to_pack(&specs, self.header_x(event.position)).filter(|_| self.look.resizable);
        if let Some(place) = edge {
            if event.click_count % 2 == 0 {
                let width = self.packed_width(place, window, cx);
                self.set_widths(table_header::resize_subsequent(&specs, place, width));
                cx.emit(TableEvent::ColumnsChanged);
            }
            return;
        }
        // `BasicTableHeaderUI.MouseInputHandler.mouseClicked`: the first click, and every second one after it.
        if event.click_count % 2 == 1 {
            self.sort_by(column, cx);
        }
    }

    /// `RowSorter.toggleSortOrder`.
    fn sort_by(&mut self, column: usize, cx: &mut Context<Self>) {
        let before = self.sorting.clone();
        if self.sorting.as_mut().is_some_and(|sorting| sorting.toggle(column)) {
            self.keep_selection(before, Some, cx);
            if let Some(key) = self.sort_key() {
                cx.emit(TableEvent::Sorted(key));
            }
            cx.notify();
        }
    }

    /// The arrow after a column's name.
    fn sort_icon(&self, column: usize) -> Option<&'static str> {
        let key = self.sort_key().filter(|key| key.column == column)?;
        Some(if key.descending { "expui/general/chevronDown.svg" } else { "expui/general/chevronUp.svg" })
    }

    /// `JBTableHeader.packColumn`: the width of the widest cell or the name, or of the name alone
    /// when the column has that already.
    fn packed_width(&self, place: usize, window: &mut Window, cx: &mut Context<Self>) -> f32 {
        let column = self.order[place];
        let expanded = self.expanded_column_width(column, window, cx);
        self.spacing() + if self.widths[place] >= expanded { self.header_cell_width(column, window, cx) } else { expanded }
    }

    /// `JBTable.getExpandedColumnWidth`: as wide as the column's name and all its cells ([`Self::set_cell_width`]).
    fn expanded_column_width(&self, column: usize, window: &mut Window, cx: &mut Context<Self>) -> f32 {
        let name = self.header_cell_width(column, window, cx);
        let width = self.cell_width.clone();
        let cells = (0..self.row_count).filter_map(|row| width.as_ref().map(|width| width(row, column, window, cx)));
        cells.fold(name, f32::max).ceil()
    }

    /// Makes a column no wider than all that is in it now, and `gap` more.
    pub fn fit_column(&mut self, column: usize, gap: f32, window: &mut Window, cx: &mut Context<Self>) {
        let width = self.expanded_column_width(column, window, cx) + gap;
        (self.columns[column].preferred_width, self.columns[column].max_width) = (width, width);
        cx.notify();
    }

    /// A column's name's renderer's preferred width (`getPreferredHeaderWidth`).
    fn header_cell_width(&self, column: usize, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let text = crate::text_metrics::java_string_width(&self.columns[column].name, &font, theme.ui_font_size, window);
        f32::from(text) + 2. * HEADER_TEXT_INSET + self.sort_icon(column).map_or(0., |_| SORT_ICON_GAP + SORT_ICON)
    }

    /// The widths that a drag gave the columns, which they prefer from then on
    /// (`JTable.setWidthsFromPreferredWidths`, inversely).
    fn set_widths(&mut self, widths: Vec<f32>) {
        for (&column, &width) in self.order.iter().zip(&widths) {
            self.columns[column].preferred_width = width;
        }
        self.widths = widths;
    }

    /// How many elements the speed search has in a row.
    fn cells_searched(&self) -> usize {
        if matches!(self.search_text, Some(SearchText::Cells(_))) { self.columns.len().max(1) } else { 1 }
    }

    /// `BasicTableUI.Actions`: a key that goes to another row goes to the cell in the lead's column, or the first, and one that
    /// `extends` the rows does so from the anchor's.
    fn key_columns(&mut self, extends: bool) {
        let lead = self.columns_selected.lead().unwrap_or(0);
        let anchor = self.columns_selected.anchor().filter(|_| extends && self.multiple).unwrap_or(lead);
        if !self.columns.is_empty() {
            self.columns_selected.set_interval(anchor, lead);
        }
    }

    /// `JTable.changeSelection` for the cell at these places: its row and its column.
    fn change_cell(&mut self, row: usize, column: usize, toggle: bool, extend: bool, cx: &mut Context<Self>) {
        let (mut rows, mut viewport) = (self.selection.clone(), self.viewport(cx));
        list_selection::change_cell(&mut rows, &mut self.columns_selected, (row, column), (toggle, extend), self.multiple);
        viewport.scroll_row_to_visible(row);
        self.set_view_offset(viewport.offset);
        self.set_selection(rows, cx);
        cx.notify();
    }

    fn select_previous_row(&mut self, _: &SelectPreviousRow, _: &mut Window, cx: &mut Context<Self>) {
        if self.search_navigate("up", cx) {
            return;
        }
        self.key_columns(false);
        let row = self.selection.lead().map_or(0, |row| row.saturating_sub(1));
        self.select_place(Some(row), cx);
    }

    fn select_next_row(&mut self, _: &SelectNextRow, _: &mut Window, cx: &mut Context<Self>) {
        if self.search_navigate("down", cx) {
            return;
        }
        self.key_columns(false);
        let row = self.selection.lead().map_or(0, |row| (row + 1).min(self.row_count.saturating_sub(1)));
        self.select_place(Some(row), cx);
    }

    /// A key that goes to another cell: Tab and Shift Tab along the rows and Shift Enter up the columns, round and round, through the
    /// selected rows alone if there are several; the others along the row, which Shift leaves its other selected rows. Whether it
    /// is one, and there is a cell to go to.
    fn cell_key(&mut self, action: &str, cx: &mut Context<Self>) -> bool {
        let is_tab = action.ends_with("ColumnCell");
        let is_arrow = action.contains("PreviousColumn") || action.contains("NextColumn");
        let extends = action.ends_with("ExtendSelection");
        let (rows, columns) = (self.row_count, self.columns.len());
        if !self.enabled || !self.look.selectable || rows == 0 || columns == 0 {
            return false;
        }
        if is_tab && !self.look.tab_in_cells {
            return false;
        }
        if !extends && self.speed_search.is_active() {
            match action {
                "selectFirstColumn" => return self.search_navigate("home", cx),
                "selectLastColumn" => return self.search_navigate("end", cx),
                "selectPreviousColumn" | "selectNextColumn" => self.hide_search(cx),
                _ => {}
            }
        }
        if self.look.home_and_end_in_rows && !is_tab && !is_arrow && !action.ends_with("Cell") {
            self.key_columns(extends);
            return self.perform_action(&action.replace("Column", "Row"), cx);
        }
        let lead = self.selection.lead().filter(|&row| row < rows);
        let column = self.columns_selected.lead();
        if action.ends_with("Cell") {
            let is_back = action.contains("Previous");
            // The cells' places one after the other along the rows, or down the columns.
            let (row_step, column_step) = if is_tab { (columns, 1) } else { (1, rows) };
            // Before the first cell, or the last one, without a lead.
            let start = match (lead, column) {
                (Some(row), Some(column)) => (row * row_step + column * column_step) as isize,
                (Some(row), None) if is_tab => (row * columns) as isize - isize::from(!is_back),
                _ => -isize::from(!is_back),
            };
            let several = self.selection.len() > 1 || self.selection.single_row().is_some_and(|row| lead != Some(row));
            let count = rows * columns;
            let cells = (1..=count as isize).map(|step| {
                let place = (start + if is_back { -step } else { step }).rem_euclid(count as isize) as usize;
                if is_tab { (place / columns, place % columns) } else { (place % rows, place / rows) }
            });
            let Some((row, column)) = cells.into_iter().find(|(row, _)| !several || self.selection.contains(*row)) else { return false };
            if several {
                self.selection.add_interval(row, row);
                self.columns_selected.move_lead(column);
                self.scroll_handle.scroll_to_item(row, ScrollStrategy::Nearest);
            } else {
                self.select_place(Some(row), cx);
                self.columns_selected.set_interval(column, column);
            }
        } else {
            let place = match action.trim_end_matches("ExtendSelection") {
                "selectPreviousColumn" => column.map_or(0, |column| column.saturating_sub(1)),
                "selectNextColumn" => column.map_or(0, |column| (column + 1).min(columns - 1)),
                "selectFirstColumn" => 0,
                "selectLastColumn" => columns - 1,
                _ => return false,
            };
            self.change_cell(lead.unwrap_or(0), place, false, extends, cx);
        }
        cx.notify();
        true
    }

    fn table_key(&mut self, key: &TableKey, window: &mut Window, cx: &mut Context<Self>) {
        if key.action == START_EDITING {
            return match self.start_editing.clone().filter(|_| self.enabled) {
                Some(start) => window.defer(cx, move |window, cx| start(window, cx)),
                None => cx.propagate(),
            };
        }
        // `BasicTableUI.Actions.CANCEL_EDITING` is off unless a cell is edited.
        if key.action == "cancel" {
            return cx.propagate();
        }
        if CELL_KEYS.iter().any(|(_, action)| key.action == *action) {
            if !self.cell_key(&key.action, cx) {
                cx.propagate();
            }
            return;
        }
        // The page keys close the popup and go on (`SpeedSearchBase.processKeyEvent`).
        if key.action.starts_with("scroll") {
            self.hide_search(cx);
        }
        if !self.enabled || !self.look.selectable {
            return;
        }
        if key.action == "selectAll" && !self.multiple {
            // `JTable.selectAll` keeps the lead.
            let mut selection = self.selection.clone();
            selection.select_last(self.row_count);
            self.columns_selected.select_last(self.columns.len());
            self.set_selection(selection, cx);
            return cx.notify();
        }
        if key.action == "selectAll" && self.select_all_found(cx) {
            return;
        }
        match key.action == "selectAll" {
            true => self.columns_selected.select_all(self.columns.len()),
            false => self.key_columns(key.action.ends_with("ExtendSelection")),
        }
        self.perform_action(&key.action, cx);
        if let Some(lead) = self.selection.lead().filter(|_| !self.multiple) {
            self.set_selection(ListSelection::single(lead), cx);
        }
    }

    /// One of `ACTIONS`, for the keymap. They are off while the speed search shows, which has keys of its own.
    fn keymap_action(&mut self, action: &crate::PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        if action.id == crate::SHOW_CONTEXT_MENU && self.popup_menu {
            // A table without a selection has the cell at its corner (`JTable.getCellRect`).
            let corner = self.rows_bounds.get().origin - gpui::point(px(0.), px(1.));
            let place = self.popup_location(cx).unwrap_or(corner);
            return cx.emit(TableEvent::ContextMenu(place));
        }
        let action = ACTIONS.iter().find(|(id, _)| action.id == *id).map(|(_, action)| *action);
        if action == Some(START_EDITING) {
            // `StartEditingAction.contextTable`: none while a cell's editor has the focus.
            return match self.focus_handle.is_focused(window) {
                true => self.table_key(&TableKey { action: START_EDITING.into() }, window, cx),
                false => cx.propagate(),
            };
        }
        match action.filter(|_| !self.speed_search.is_active()) {
            Some("selectPreviousRow") => self.select_previous_row(&SelectPreviousRow, window, cx),
            Some("selectNextRow") => self.select_next_row(&SelectNextRow, window, cx),
            Some(action) => self.table_key(&TableKey { action: action.into() }, window, cx),
            None => cx.propagate(),
        }
    }

    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        // `SearchField.processKeyEvent`: Enter closes the popup and goes on.
        self.hide_search(cx);
        cx.propagate();
    }

    fn mouse_down(&mut self, place: usize, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        if self.look.focusable {
            window.focus(&self.focus_handle, cx);
        } else {
            cx.emit(TableEvent::Pressed);
        }
        if cfg!(target_os = "macos") && event.modifiers.control {
            // A Control click is the popup menu's, which leaves the selection.
            self.selecting = None;
            return;
        }
        // The menu shortcut key toggles (`BasicTableUI`'s `isMenuShortcutKeyDown`).
        let toggle = event.modifiers.secondary(cx);
        self.selecting = (!self.row_dragging.is_on()).then(|| Selecting { toggle, drag: MouseDrag::new(event.position) });
        self.click.press(event);
        let column =
            self.pressed_column.take().map_or_else(|| self.columns_selected.lead().unwrap_or(0), |column| self.column_place(column));
        self.change_cell(place, column, toggle, event.modifiers.shift, cx);
        if let Some(column) = self.selected_column() {
            cx.emit(TableEvent::CellPressed(self.row_at_place(place), column, event.click_count, event.position));
        }
        if event.click_count == 2 {
            cx.emit(TableEvent::DoublePressed(self.row_at_place(place)));
        }
    }

    fn mouse_up(&mut self, place: usize, event: &gpui::MouseUpEvent, cx: &mut Context<Self>) {
        if self.click.release(event) && event.click_count == 2 && self.enabled {
            cx.emit(TableEvent::DoubleClicked(self.row_at_place(place)));
        }
    }

    /// `BasicTableUI.mouseDragged`, and `Autoscroller`: a press that goes on selects the row it gets to, and from outside the view it
    /// goes on by itself.
    fn drag_to(&mut self, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let is_inside = self.rows_bounds.get().contains(&at);
        let Some(selecting) = &mut self.selecting else { return };
        if selecting.drag.at == at {
            return;
        }
        selecting.drag.move_to(at, is_inside, Self::select_dragged, cx);
        self.select_dragged(cx);
    }

    fn select_dragged(&mut self, cx: &mut Context<Self>) {
        let Some((at, toggle)) = self.selecting.as_ref().map(|selecting| (selecting.drag.at, selecting.toggle)) else { return };
        let bounds = self.rows_bounds.get();
        let Some(place) = self.row_under(at, cx).filter(|_| at.x >= bounds.left() && at.x < bounds.right()) else { return };
        let Some(column) = table_header::column_at(&self.column_specs(), f32::from(at.x - bounds.left())) else { return };
        if (self.selection.lead(), self.columns_selected.lead()) != (Some(place), Some(column)) {
            match self.multiple {
                true => self.change_cell(place, column, toggle, true, cx),
                false => self.change_cell(place, column, false, false, cx),
            }
        }
    }

    /// The cell at a point in the window, by its row and column (`rowAtPoint`, `columnAtPoint`).
    pub fn cell_at(&self, position: gpui::Point<gpui::Pixels>, cx: &App) -> Option<(usize, usize)> {
        let view = self.rows_bounds.get();
        let place = self.row_under(position, cx).filter(|place| *place < self.row_count && view.contains(&position))?;
        let column = table_header::column_at(&self.column_specs(), f32::from(position.x - view.left()))?;
        Some((self.row_at_place(place), self.column_at_place(column)))
    }

    /// Where a cell is in the window, with the grid's lines at its right and bottom (`getCellRect`).
    pub fn cell_bounds(&self, row: usize, column: usize, cx: &App) -> gpui::Bounds<gpui::Pixels> {
        let ((top, height), place) = (self.row_extent(self.place_of_row(row), cx), self.column_place(column));
        let left: f32 = self.widths[..place].iter().sum();
        let origin = self.rows_bounds.get().origin + gpui::point(px(left), px(top));
        gpui::Bounds::new(origin, gpui::size(px(self.widths[place]), px(height)))
    }

    /// A press on the rows selects no others as it goes on (`JTable.isEditing`).
    pub fn stop_selecting(&mut self) {
        self.selecting = None;
    }

    fn render_header(&self, widths: &[f32], window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let height = Self::header_height(cx);
        let total: f32 = widths.iter().sum();
        let separator = table::header_separator(theme);
        // The cells are laid out a pixel shorter, above the bottom separator.
        let cell_height = height as i32 - 1;
        let mut x = 0.;
        let mut cells = Vec::new();
        let mut dragged = Vec::new();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        for (place, (&index, width)) in self.order.iter().zip(widths).enumerate() {
            let column = &self.columns[index];
            // Each column but the first starts with a separator, a pixel in from the top and
            // bottom of the cell.
            if place > 0 {
                cells.push(
                    div().absolute().left(px(x)).top(px(1.)).w(px(1.)).h(px((cell_height - 2) as f32)).bg(separator).into_any_element(),
                );
            }
            let sorted = self.sort_icon(index);
            // `SwingUtilities.layoutCompoundLabel`: the arrow comes after what of the name its room leaves.
            let room = width - 2. * HEADER_TEXT_INSET;
            let name_room = room - sorted.map_or(0., |_| SORT_ICON_GAP + SORT_ICON);
            let name = crate::text_metrics::clip_string(&column.name, name_room, &font, theme.ui_font_size, window);
            let name_width = f32::from(crate::text_metrics::java_string_width(&name, &font, theme.ui_font_size, window));
            let name = |x: f32, height: i32| {
                let text = div()
                    .absolute()
                    .left_0()
                    .top(header_text_top(height, cx))
                    .w(px(room.max(0.)))
                    .overflow_hidden()
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .child(name);
                let icon = sorted.map(|icon| sort_icon_at(icon, name_width, height as f32));
                div().absolute().top_0().left(px(x + HEADER_TEXT_INSET)).w(px(room.max(0.))).h(px(height as f32)).child(text).children(icon)
            };
            match self.header_drag.moving().filter(|(moving, _)| *moving == place) {
                // Its place in the viewport's background, which is the header's, over the separator
                // that it starts with; and its name where the pointer has it, over the others. Both
                // are as high as the header, so they hide its bottom separator.
                Some((_, distance)) => {
                    let area =
                        |x: f32| div().absolute().left(px(x)).top_0().w(px(*width)).h(px(height)).bg(table::header_background(theme));
                    dragged.extend([area(x), area(x + distance), name(x + distance, height as i32)]);
                }
                None => cells.push(name(x, cell_height).into_any_element()),
            }
            // The column's bounds for the header's hint (`TableUtil.getColumnBounds`, a pixel
            // shorter), and the mouse over them (`handleMouseEvent`).
            let column_index = index;
            cells.push(
                div()
                    .id(("table-header-column", index))
                    .absolute()
                    .left(px(x))
                    .top_0()
                    .w(px(*width))
                    .h(px((cell_height) as f32))
                    .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        let key = if *hovered {
                            Some(column_index)
                        } else if this.header_expandable.key() == Some(&column_index) {
                            None
                        } else {
                            return;
                        };
                        this.header_expandable.hover_key(key, false, |this| &mut this.header_expandable, Self::header_details, window, cx);
                    }))
                    .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, window, cx| {
                        this.header_expandable.mouse_key(
                            Some(column_index),
                            false,
                            |this| &mut this.header_expandable,
                            Self::header_details,
                            window,
                            cx,
                        );
                    }))
                    .children(self.header_expandable.bounds_recorder(&index))
                    .into_any_element(),
            );
            x += width;
        }
        // `BasicTableHeaderUI.mouseMoved`: the cursor within `RESIZE_AREA` of an edge, and as long
        // as a drag resizes.
        let mut right = 0.;
        let edges: Vec<_> = widths
            .iter()
            .filter(|_| self.look.resizable && self.header_drag.gesture().is_none())
            .enumerate()
            .map(|(place, width)| {
                right += width;
                let reach = if place + 1 == widths.len() { 1. } else { 2. };
                div()
                    .id(("table-header-edge", place))
                    .absolute()
                    .top_0()
                    .h(px(height))
                    .left(px(right - table_header::RESIZE_AREA))
                    .w(px(reach * table_header::RESIZE_AREA))
                    .cursor(gpui::CursorStyle::ResizeLeftRight)
            })
            .collect();
        let bounds = self.header_bounds.clone();
        div()
            .relative()
            .flex_none()
            .h(px(height))
            .w_full()
            .overflow_hidden()
            .when(self.header_drag.resizing(), |header| header.cursor(gpui::CursorStyle::ResizeLeftRight))
            // A press in the header leaves the focus and the cell being edited.
            .on_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                this.header_pressed(event, cx);
            }))
            .text_color(if self.enabled { table::header_foreground(theme) } else { table::header_disabled_foreground(theme) })
            .child(div().absolute().top_0().left_0().w(px(total)).h(px(height)).bg(table::header_background(theme)))
            .child(div().absolute().left_0().top(px(height - 1.)).w(px(total)).h(px(1.)).bg(table::header_bottom_separator(theme)))
            .children(cells)
            .children(dragged)
            .children(edges)
            .child(canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().size_full())
            .child(mouse_drag::track_drag(
                cx.entity(),
                |this: &mut Self, event, _, cx| this.header_dragged(event, cx),
                |this, event, window, cx| this.header_released(event, window, cx),
            ))
            .into_any_element()
    }

    fn render_row(&self, index: usize, widths: &[f32], focused: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let row = self.row_at_place(index);
        let selected = self.selection.contains(index);
        let hovered = self.look.hover && self.hovered == Some(index);
        let panel = self.look.panel_selection;
        let background = (panel.is_none() && (selected || hovered)).then(|| self.row_background(index, focused, cx));
        let row_width = widths.iter().sum::<f32>();
        // An expanded row's selection goes on to the end of its hint.
        let expanded = self.expandable.expanded().filter(|(row, _)| *row == index).zip(self.cell_width.clone());
        let selection_width = expanded.map_or(row_width, |((_, column), width)| width(row, *column, window, cx).max(row_width));
        let panel_selection = panel.filter(|_| selected).map(|panel| {
            let selection = Self::panel_selection(panel, px(selection_width), focused, cx);
            div().absolute().top_0().left_0().size_full().overflow_hidden().child(selection)
        });
        let theme = cx.theme();
        let state = CellState {
            selected,
            hovered: self.hovered == Some(index),
            has_focus: false,
            width: 0.,
            foreground: if selected {
                table::selection_foreground(theme, focused)
            } else if self.enabled {
                table::foreground(theme)
            } else {
                table::disabled_foreground(theme)
            },
            speed_search: self.speed_search.shown_matcher(),
        };
        let height = self.height_of_row(row, cx);
        let (renderer, preferred, spacing) = (self.renderer.clone(), self.cell_width.clone(), self.spacing());
        let mut x = 0.;
        let mut cells = Vec::new();
        let mut dragged = Vec::new();
        let spans = self.spanning.as_ref().is_some_and(|spanning| spanning(row));
        let shown = if spans { vec![(0, widths.iter().sum())] } else { self.order.iter().copied().zip(widths.iter().copied()).collect() };
        let moving = self.header_drag.moving().filter(|_| !spans);
        let grid = self.look.grid.then(|| table::grid(theme));
        let cell_background = self.row_background(index, focused, cx);
        for (place, (column, width)) in shown.into_iter().enumerate() {
            let distance = moving.filter(|(moving, _)| *moving == place).map(|(_, distance)| distance);
            let left = x + distance.unwrap_or_default();
            let key = (index, column);
            let area = gpui::size(width - spacing, height - spacing);
            // `ExpandedItemRendererComponentWrapper`: an expanded cell is laid out at its preferred width.
            let expanded = preferred.as_ref().filter(|_| self.expandable.expanded() == Some(&key));
            let cell_width = expanded.map_or(area.width, |preferred| preferred(row, column, window, cx).max(area.width));
            let state = CellState { width: cell_width, has_focus: self.is_focused_cell(index, column, window), ..state.clone() };
            let cell = renderer(row, column, state, window, cx)(window, cx);
            let cell = div()
                .id(("table-cell", index * 64 + column))
                .absolute()
                .top_0()
                .left(px(left))
                .w(px(width))
                .h(px(height))
                .child(
                    div()
                        .relative()
                        .w(px(area.width))
                        .h(px(area.height))
                        .overflow_hidden()
                        .child(div().w(px(cell_width)).h_full().child(cell))
                        .children(self.expandable.bounds_recorder(&key)),
                )
                // `handleMouseEvent`: the cell under the mouse is the hint's key, on each move
                // too; a key press leaves it.
                .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
                .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                    let next = if *hovered {
                        Some(key)
                    } else if this.hovered_cell == Some(key) {
                        None
                    } else {
                        return;
                    };
                    this.hovered_cell = next;
                    let focused = this.focus_handle.is_focused(window);
                    this.expandable.hover_key(next, focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
                }))
                .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, window, cx| {
                    let focused = this.focus_handle.is_focused(window);
                    this.expandable.mouse_key(Some(key), focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
                }))
                // `changeSelection` also selects the pressed column.
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, _| this.pressed_column = Some(column)));
            let area = |x: f32, width: f32| div().absolute().top_0().left(px(x)).w(px(width)).h(px(height));
            if distance.is_some() {
                // `BasicTableUI.paintDraggedArea`: the column's place in the viewport's
                // background, which is the table's, and the column where the pointer has it, with
                // the grid's lines on both sides and its cells' own background.
                let table_background = self.look.background.unwrap_or_else(|| table::background(cx.theme()));
                dragged.push(area(x, width).bg(table_background).into_any_element());
                dragged.push(area(left, width).bg(cell_background).into_any_element());
                dragged.push(cell.into_any_element());
                if let Some(grid) = grid {
                    dragged.push(area(left - 1., 1.).bg(grid).into_any_element());
                    dragged.push(area(left + width - 1., 1.).bg(grid).into_any_element());
                    dragged.push(area(left, width).top(px(height - 1.)).h(px(1.)).bg(grid).into_any_element());
                }
            } else {
                cells.push(cell.into_any_element());
            }
            x += width;
            // `BasicTableUI.paintGrid`.
            if let Some(grid) = grid {
                cells.push(area(x - 1., 1.).bg(grid).into_any_element());
            }
        }
        if let Some(grid) = grid {
            let line = div().absolute().left_0().top(px(height - 1.)).w(px(x)).h(px(1.)).bg(grid);
            cells.push(line.into_any_element());
        }
        cells.extend(dragged);
        row_dragging::draggable(self, index, div().id(("table-row", index)), window, cx)
            .relative()
            .w_full()
            .h(px(height))
            .when_some(background, |row, background| row.bg(background))
            .children(panel_selection)
            .children(cells)
            .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hovered = Some(index);
                } else if this.hovered == Some(index) {
                    this.hovered = None;
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| this.mouse_down(index, event, window, cx)),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| this.mouse_up(index, event, cx)))
            .on_click(cx.listener(move |_, event: &gpui::ClickEvent, _, cx| {
                cx.emit(TableEvent::Clicked { row, modifiers: event.modifiers(), count: event.click_count() });
            }))
            // `JBTable.MyMouseListener`: a right press selects its row unless several are selected.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    if this.popup_menu && !cfg!(target_os = "windows") {
                        return;
                    }
                    this.selecting = None;
                    if this.selection.len() < 2 {
                        this.select_place(Some(index), cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                let moved = this.mouse.replace(event.position) != Some(event.position);
                if event.pressed_button != Some(MouseButton::Left) {
                    if this.look.hover_selects && moved && event.pressed_button.is_none() && this.selection.single_row() != Some(index) {
                        let mut selection = this.selection.clone();
                        selection.set_interval(index, index);
                        this.set_selection(selection, cx);
                        cx.notify();
                    }
                }
            }))
            .into_any_element()
    }
}

/// The arrow of the column that the rows are sorted by, after a name that ends at `x`, in a cell `height` high.
fn sort_icon_at(icon: &'static str, x: f32, height: f32) -> AnyElement {
    let top = crate::text_metrics::centered(height, SORT_ICON);
    div().absolute().left(px(x + SORT_ICON_GAP)).top(px(top)).child(crate::icon(icon).size(px(SORT_ICON))).into_any_element()
}

/// Where a column name's text sits in a header's cell (`DarculaTableHeaderUI`'s label, centered on
/// its baseline), which is a pixel shorter than the header unless it is dragged.
fn header_text_top(cell_height: i32, cx: &App) -> gpui::Pixels {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    metrics.top_for_baseline(metrics.label_baseline(0, cell_height))
}

/// `JTable.doLayout`'s sharing of `target` among columns, each of a preferred width and limits:
/// growing, each column in turn takes its share of
/// what is still to share in proportion to its room to grow; shrinking, in proportion to its room
/// to shrink. Each share is rounded.
fn resize_columns(columns: &[(i64, std::ops::RangeInclusive<i64>)], target: i64) -> Vec<i64> {
    let total: i64 = columns.iter().map(|(preferred, _)| preferred).sum();
    let (lower, upper): (Vec<i64>, Vec<i64>) = if target < total {
        columns.iter().map(|(preferred, limits)| (*limits.start().min(preferred), *preferred)).unzip()
    } else {
        columns.iter().map(|(preferred, limits)| (*preferred, *limits.end().max(preferred))).unzip()
    };
    let (mut total_lower, mut total_upper): (i64, i64) = (lower.iter().sum(), upper.iter().sum());
    let mut target = target.clamp(total_lower, total_upper);
    let mut widths = Vec::with_capacity(columns.len());
    for (lower, upper) in lower.iter().zip(&upper) {
        let width = if total_lower == total_upper {
            *lower
        } else {
            let share = (target - total_lower) as f64 / (total_upper - total_lower) as f64;
            (*lower as f64 + share * (upper - lower) as f64).round() as i64
        };
        widths.push(width);
        target -= width;
        total_lower -= lower;
        total_upper -= upper;
    }
    widths
}

impl CopiesRows for Table {
    fn copied_rows(&self, cx: &App) -> Vec<String> {
        let row_text = |place: usize| {
            let row = self.row_at_place(place);
            match (&self.copied_text, &self.cell_text, &self.search_text) {
                (Some(text), ..) | (None, None, Some(SearchText::Rows(text))) => text(row, cx),
                (None, None, Some(SearchText::Nodes(nodes))) => nodes.text(nodes.in_row(row)?, cx),
                (None, Some(text), _) => Some(self.order.iter().map(|&column| text(row, column, cx)).collect::<Vec<_>>().join("\t")),
                (None, None, _) => None,
            }
        };
        self.selection.rows().filter(|&place| place < self.row_count).filter_map(row_text).collect()
    }
}

impl SpeedSearchHost for Table {
    fn speed_search(&mut self) -> &mut SpeedSearch {
        &mut self.speed_search
    }

    /// `TableSpeedSearch.isSpeedSearchEnabled`: not without rows, unless what is typed left none.
    fn can_search(&self) -> bool {
        self.search_text.is_some() && (self.speed_search.is_active() || self.row_count > 0 && !self.columns.is_empty())
    }

    fn element_count(&self) -> usize {
        match &self.search_text {
            Some(SearchText::Nodes(nodes)) => nodes.count(),
            _ => self.row_count * self.cells_searched(),
        }
    }

    fn element_text(&self, index: usize, cx: &App) -> Option<String> {
        match self.search_text.as_ref()? {
            SearchText::Rows(text) => text(self.row_at_place(index), cx),
            SearchText::Cells(text) => {
                let columns = self.columns.len();
                Some(text(self.row_at_place(index / columns), self.column_at_place(index % columns), cx))
            }
            SearchText::Nodes(nodes) => nodes.text(index, cx),
        }
    }

    /// `TableSpeedSearch.getSelectedIndex`.
    fn selected_element(&self) -> Option<usize> {
        let row = self.selection.min()?;
        match &self.search_text {
            Some(SearchText::Cells(_)) => Some(row * self.columns.len() + self.columns_selected.min()?),
            Some(SearchText::Nodes(nodes)) => nodes.in_row(row),
            _ => Some(row),
        }
    }

    fn row_of_element(&self, index: usize) -> usize {
        index / self.cells_searched()
    }

    /// `TableSpeedSearch` selects all it found, `TreeTableSpeedSearch` doesn't.
    fn selected_rows(&self) -> Option<&ListSelection> {
        (!matches!(self.search_text, Some(SearchText::Nodes(_)))).then_some(&self.selection)
    }

    fn set_selected_rows(&mut self, selection: ListSelection, cx: &mut Context<Self>) {
        self.set_selection(selection, cx);
    }

    /// `setSelectionInterval` and `TableUtil.scrollSelectionToVisible`.
    fn select_element(&mut self, index: usize, cx: &mut Context<Self>) {
        if matches!(self.search_text, Some(SearchText::Cells(_))) {
            let place = index % self.columns.len();
            self.columns_selected.set_interval(place, place);
        }
        if let Some(SearchText::Nodes(nodes)) = &self.search_text {
            return match nodes.row_of(index) {
                Some(row) => self.select_place(Some(row), cx),
                None => cx.emit(TableEvent::HiddenNodeFound(index)),
            };
        }
        self.select_place(Some(self.row_of_element(index)), cx);
    }

    /// `TableSpeedSearchBase.onSearchFieldUpdated`.
    fn pattern_changed(&mut self, matcher: Option<Rc<MinusculeMatcher>>, cx: &mut Context<Self>) {
        self.filter = matcher.zip(self.search_text.clone()).map(|(matcher, text)| -> Rc<RowFilter> {
            let columns = self.columns.len();
            let is_found = move |text: String| matcher.matching_fragments(&text).is_some();
            match text {
                SearchText::Rows(text) => Rc::new(move |row, cx| text(row, cx).is_some_and(&is_found)),
                SearchText::Cells(text) => Rc::new(move |row, cx| (0..columns).any(|column| is_found(text(row, column, cx)))),
                SearchText::Nodes(nodes) => {
                    Rc::new(move |row, cx| nodes.in_row(row).and_then(|node| nodes.text(node, cx)).is_some_and(&is_found))
                }
            }
        });
        self.rows_updated(cx);
    }
}

impl RowOwner for Table {
    fn row_dragging(&self) -> &RowDragging {
        &self.row_dragging
    }

    fn row_dragging_mut(&mut self) -> &mut RowDragging {
        &mut self.row_dragging
    }

    fn takes_rows(&self) -> bool {
        self.enabled
    }

    fn rows_view(&self) -> (gpui::Bounds<gpui::Pixels>, gpui::ScrollHandle) {
        (self.rows_bounds.get(), self.scroll_handle.0.borrow().base_handle.clone())
    }

    /// `JTable.rowAtPoint`.
    fn row_under(&self, position: gpui::Point<gpui::Pixels>, cx: &App) -> Option<usize> {
        let (view, viewport) = (self.rows_bounds.get(), self.viewport(cx));
        viewport.row_at(f32::from(position.y - view.top()) + viewport.offset)
    }

    fn row_extent(&self, row: usize, cx: &App) -> (f32, f32) {
        let viewport = self.viewport(cx);
        (viewport.row_top(row as isize) - viewport.offset, self.height_of_row(self.row_at_place(row), cx))
    }

    fn row_id(&self, place: usize) -> usize {
        self.row_at_place(place)
    }

    fn exchange_rows(&mut self, row: usize, other: usize, cx: &mut Context<Self>) {
        cx.emit(TableEvent::RowsExchanged(self.row_at_place(row), self.row_at_place(other)));
        self.select_place(Some(other), cx);
    }

    fn drop_row(&mut self, row: usize, other: usize, place: DropPlace, cx: &mut Context<Self>) {
        cx.emit(TableEvent::RowDropped { row, other, place });
    }
}

impl Render for Table {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::size_aware(
            cx.processor(|this, size: gpui::Size<gpui::Pixels>, window, cx| this.render_at_size(size.map(f32::from), window, cx)),
        )
    }
}

impl Table {
    fn render_at_size(&mut self, size: gpui::Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        self.expandable_track(window, cx);
        let focused = self.is_focused(window, cx);
        let widths = self.column_widths(size.width);
        self.widths.clone_from(&widths);
        let header = self.look.header.then(|| self.render_header(&widths, window, cx));
        let range = self.scrollbar.read(cx).range();
        let handle = self.scroll_handle.clone();
        let scrollbar = self.scrollbar.clone();
        let bar_room = if self.scrollbar.read(cx).takes_space(cx) { scrollbar::THICKNESS } else { px(0.) };
        let status = (self.row_count == 0).then(|| {
            let rows = gpui::size(size.width, (size.height - self.shown_header_height(cx)).max(0.));
            let lines = match &self.empty_lines {
                Some(lines) => lines(cx),
                None => vec![crate::status_text::StatusLine::text(self.empty_text.clone(), cx)],
            };
            crate::status_text::status_lines(lines, rows, self.look.empty_text_above_center, window, cx)
        });
        let row_widths = widths.clone();
        let footer_height = self.footer.as_ref().map_or(0., |(height, _)| *height);
        let footer = self.footer.clone().map(|(height, footer)| {
            // Rows that don't fill the view leave it at the view's bottom.
            let viewport = size.height - self.shown_header_height(cx);
            let offset = f32::from(self.scroll_handle.0.borrow().base_handle.offset().y);
            let inset = self.look.list_inset;
            // A list's own last row (its loading row) comes right after the others.
            let rows = self.rows_height(cx);
            let top = if inset > 0. { inset + rows + offset } else { rows.max(viewport - height) + offset };
            div().absolute().left_0().top(px(top)).w_full().h(px(height)).child(footer(window, cx))
        });
        let report = self.report_view;
        let rows_bounds = self.rows_bounds.clone();
        let this = cx.weak_entity();
        let input = self.can_search().then(|| cx.entity());
        let input_focus = self.focus_handle.clone();
        let background = self.look.background.unwrap_or_else(|| table::background(cx.theme()));
        let search_popup = self.render_search_popup(self.rows_bounds.get().origin, window, cx);
        Self::with_speed_search_keys(div().id("table"), cx)
            .map(|table| row_dragging::droppable(self, table, cx))
            .children(search_popup)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .key_context(KEY_CONTEXT)
            .when(self.enabled, |table| table.track_focus(&self.focus_handle))
            .on_action(cx.listener(Self::select_previous_row))
            .on_action(cx.listener(Self::select_next_row))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::table_key))
            .on_action(cx.listener(Self::keymap_action))
            .map(|table| Self::with_copy_keys(table, cx))
            .on_mouse_move(move |_, _, cx| scrollbar.update(cx, |bar, cx| bar.pane_mouse_moved(cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    if this.look.focusable && this.enabled {
                        window.focus(&this.focus_handle, cx)
                    } else {
                        // GPUI would focus it.
                        window.prevent_default();
                    }
                }),
            )
            .children(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .when(self.popup_menu, |rows| {
                        if cfg!(target_os = "windows") {
                            rows.on_mouse_up(
                                MouseButton::Right,
                                cx.listener(|_, event: &gpui::MouseUpEvent, _, cx| cx.emit(TableEvent::ContextMenu(event.position))),
                            )
                        } else {
                            rows.on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|_, event: &MouseDownEvent, window, cx| {
                                    window.prevent_default();
                                    cx.emit(TableEvent::ContextMenu(event.position));
                                }),
                            )
                        }
                    })
                    .child(
                        uniform_list(
                            "table-rows",
                            self.row_count,
                            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                                range.map(|index| this.render_row(index, &row_widths, focused, window, cx)).collect::<Vec<_>>()
                            }),
                        )
                        .with_ends(self.row_ends(cx))
                        .track_scroll(&self.scroll_handle)
                        .mr(bar_room)
                        .pt(px(self.look.list_inset))
                        .pb(px(self.look.list_inset + footer_height))
                        .size_full(),
                    )
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, cx| {
                                if let Some(table) = &input {
                                    crate::ide_scale::handle_input(window, &input_focus, SpeedSearchInput(table.clone()), cx);
                                }
                                let base = handle.0.borrow().base_handle.clone();
                                let viewport = bounds.size.height;
                                rows_bounds.set(bounds);
                                let shown = ScrollRange { content: viewport + base.max_offset().y, viewport, offset: -base.offset().y };
                                if range.replace(shown) != shown || report {
                                    cx.defer(move |cx| {
                                        _ = this.update(cx, |this, cx| {
                                            this.report_view = false;
                                            cx.emit(TableEvent::ViewChanged);
                                        });
                                    });
                                }
                            },
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .child(mouse_drag::track_drag(
                        cx.entity(),
                        |this: &mut Self, event, _, cx| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                this.drag_to(event.position, cx);
                            } else {
                                this.selecting = None;
                            }
                        },
                        |this, _, _, _| this.selecting = None,
                    ))
                    .children(footer)
                    .children(status)
                    .children(self.busy_icon.in_corner(px(0.), bar_room))
                    .children(row_dragging::drop_mark(self, cx))
                    .child(scrollbar::overlay(&self.scrollbar, Axis::Vertical, false)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

    /// A 400 wide table: Subject 200, Author 100 and Date 100.
    fn shown(change: impl FnOnce(&mut TableLook), cx: &mut TestAppContext) -> (Entity<Table>, VisualTestContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut look = TableLook::default();
        change(&mut look);
        let (table, cx) = cx.add_window_view(|_, cx| {
            let columns = [("Subject", 200.), ("Author", 100.), ("Date", 100.)].map(|(name, width)| TableColumn::new(name, width));
            let mut table = Table::new(columns.to_vec(), |_, _, _, _, _| crate::tree::paint_nothing(), cx);
            table.set_look(look);
            table.set_cell_width(|_, column, _, _| [150., 90., 80.][column]);
            table.set_row_count(3, cx);
            table
        });
        cx.simulate_resize(gpui::size(px(400.), px(200.)));
        cx.run_frame();
        (table, cx)
    }

    fn at(x: f32) -> gpui::Point<gpui::Pixels> {
        point(px(x), px(10.))
    }

    fn press(x: f32, click_count: usize, cx: &mut VisualTestContext) {
        let button = MouseButton::Left;
        cx.simulate_event(MouseDownEvent { position: at(x), button, click_count, modifiers: Modifiers::none(), first_mouse: false });
    }

    fn release(x: f32, click_count: usize, cx: &mut VisualTestContext) {
        cx.simulate_event(gpui::MouseUpEvent { position: at(x), button: MouseButton::Left, click_count, modifiers: Modifiers::none() });
    }

    fn drag(from: f32, to: &[f32], cx: &mut VisualTestContext) {
        press(from, 1, cx);
        for x in to {
            cx.simulate_mouse_move(at(*x), MouseButton::Left, Modifiers::none());
            cx.run_frame();
        }
        release(*to.last().unwrap_or(&from), 1, cx);
    }

    fn columns(table: &Entity<Table>, cx: &VisualTestContext) -> (Vec<usize>, Vec<f32>) {
        table.read_with(cx, |table, _| (table.order.clone(), table.widths.clone()))
    }

    #[gpui::test]
    fn the_header_moves_and_resizes_the_columns(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(|_| {}, cx);
        let cx = &mut cx;
        assert_eq!(columns(&table, cx), (vec![0, 1, 2], vec![200., 100., 100.]));
        drag(199., &[205., 219.], cx);
        assert_eq!(columns(&table, cx), (vec![0, 1, 2], vec![220., 90., 90.]));
        // Not past half of the next column, then past it, and below the header too.
        drag(250., &[260., 294.], cx);
        assert_eq!(columns(&table, cx).0, [0, 1, 2]);
        drag(250., &[260., 296.], cx);
        assert_eq!(columns(&table, cx).0, [0, 2, 1]);
        drag(10., &[150., 260., 390.], cx);
        assert_eq!(columns(&table, cx), (vec![2, 1, 0], vec![90., 90., 220.]));
        // A wider table shares its room by the widths that the drag left.
        cx.simulate_resize(gpui::size(px(430.), px(200.)));
        cx.run_frame();
        assert_eq!(columns(&table, cx).1, [100., 100., 230.]);
        table.read_with(cx, |table, _| assert_eq!((table.column_width(0), table.column_place(0), table.column_at_place(0)), (230., 2, 2)));
    }

    #[gpui::test]
    fn a_release_tells_the_hint_where_the_pointer_is(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(|_| {}, cx);
        let cx = &mut cx;
        let key = |cx: &VisualTestContext| table.read_with(cx, |table, _| table.header_expandable.key().copied());
        press(250., 1, cx);
        // The columns change places, and the pointer is over the other one.
        cx.simulate_mouse_move(at(305.), MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(at(301.), MouseButton::Left, Modifiers::none());
        release(299., 1, cx);
        assert_eq!((columns(&table, cx).0, key(cx)), (vec![0, 2, 1], Some(2)));
        press(250., 1, cx);
        cx.simulate_mouse_move(at(260.), MouseButton::Left, Modifiers::none());
        cx.simulate_event(gpui::MouseUpEvent {
            position: point(px(260.), px(100.)),
            button: MouseButton::Left,
            click_count: 1,
            modifiers: Modifiers::none(),
        });
        assert_eq!(key(cx), None);
    }

    #[gpui::test]
    fn a_double_click_on_an_edge_fits_the_column(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(|_| {}, cx);
        let cx = &mut cx;
        let double = |x: f32, cx: &mut VisualTestContext| {
            for count in 1..=2 {
                press(x, count, cx);
                release(x, count, cx);
            }
        };
        // Wider than its cells need: as wide as its name, then as its widest cell.
        double(199., cx);
        let (_, widths) = columns(&table, cx);
        assert!(widths[0] > 2. * HEADER_TEXT_INSET && widths[0] < 100., "{widths:?}");
        assert_eq!(widths.iter().sum::<f32>(), 400.);
        double(widths[0] - 1., cx);
        assert_eq!(columns(&table, cx).1, [150., 125., 125.]);
        // A column's middle does nothing.
        double(200., cx);
        assert_eq!(columns(&table, cx).1, [150., 125., 125.]);
    }

    #[gpui::test]
    fn a_header_may_keep_its_columns(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(|look| (look.reorderable, look.resizable) = (false, false), cx);
        let cx = &mut cx;
        drag(199., &[219., 250.], cx);
        drag(250., &[296., 390.], cx);
        assert_eq!(columns(&table, cx), (vec![0, 1, 2], vec![200., 100., 100.]));
    }

    #[gpui::test]
    fn a_press_in_the_header_leaves_the_focus(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(|_| {}, cx);
        let cx = &mut cx;
        let focused = |cx: &mut VisualTestContext| table.update_in(cx, |table, window, _| table.focus_handle.is_focused(window));
        drag(250., &[], cx);
        assert!(!focused(cx));
        cx.simulate_click(point(px(50.), px(40.)), Modifiers::none());
        assert!(focused(cx));
    }

    #[gpui::test]
    fn all_rows_are_selected_and_copied(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(|_| {}, cx);
        let cx = &mut cx;
        cx.update(|_, cx| bind_keys(cx));
        table.update_in(cx, |table, window, cx| {
            table.set_multiple_selection();
            table.set_cell_text(|row, column, _| format!("{row}:{column}"));
            window.focus(&table.focus_handle, cx);
            cx.notify();
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a cmd-c" } else { "ctrl-a ctrl-c" });
        assert_eq!(cx.read(crate::clipboard::read).as_deref(), Some("0:0\t0:1\t0:2\n1:0\t1:1\t1:2\n2:0\t2:1\t2:2"));
        // The columns as they are shown.
        drag(50., &[60., 230.], cx);
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "ctrl-home cmd-c" } else { "ctrl-home ctrl-c" });
        let (shown, _) = columns(&table, cx);
        let expected: Vec<_> = shown.iter().map(|column| format!("0:{column}")).collect();
        assert_ne!(shown, [0, 1, 2]);
        assert_eq!(cx.read(crate::clipboard::read), Some(expected.join("\t")));
    }

    #[gpui::test]
    fn a_disabled_table_takes_no_focus(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(|_| {}, cx);
        let cx = &mut cx;
        table.update(cx, |table, cx| table.set_enabled(false, cx));
        cx.run_until_parked_with_frame();
        table.update_in(cx, |table, window, cx| {
            window.focus_next(cx);
            assert!(!table.focus_handle.is_focused(window));
        });
    }

    fn click(x: f32, count: usize, cx: &mut VisualTestContext) {
        press(x, count, cx);
        release(x, count, cx);
    }

    /// The rows from the top, those selected in negative numbers less one, and the anchor and the lead.
    fn order(table: &Entity<Table>, cx: &VisualTestContext) -> (Vec<isize>, Option<usize>, Option<usize>) {
        table.read_with(cx, |table, _| {
            let row = |place| (table.row_at_place(place) as isize, table.selection.contains(place));
            let rows = (0..table.row_count).map(row).map(|(row, selected)| if selected { -row - 1 } else { row }).collect();
            (rows, table.selection.anchor(), table.selection.lead())
        })
    }

    #[gpui::test]
    fn a_click_on_a_name_sorts(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(|_| {}, cx);
        let cx = &mut cx;
        // The rows in the order Subject has them, and Author, and Date, which doesn't sort.
        let keys = Rc::new(std::cell::RefCell::new([vec![4, 2, 3, 1, 0], vec![0, 0, 1, 0, 0]]));
        let compared = keys.clone();
        table.update(cx, |table, cx| {
            table.set_row_count(5, cx);
            let sorting = Sorting::new(
                |column| column < 2,
                move |column, row, other, _| {
                    let keys = compared.borrow();
                    keys[column][row].cmp(&keys[column][other])
                },
            );
            table.set_sorting(Some(sorting), cx);
            table.select(Some(2), cx);
        });
        assert_eq!(order(&table, cx), (vec![0, 1, -3, 3, 4], Some(2), Some(2)));
        click(60., 1, cx);
        assert_eq!(order(&table, cx), (vec![4, 3, 1, -3, 0], Some(3), Some(3)));
        click(60., 1, cx);
        assert_eq!(order(&table, cx), (vec![0, -3, 1, 3, 4], Some(1), Some(1)));
        // The second click of a double click doesn't sort, the third one does.
        click(60., 2, cx);
        assert_eq!(order(&table, cx).0, [0, -3, 1, 3, 4]);
        click(60., 3, cx);
        assert_eq!(order(&table, cx).0, [4, 3, 1, -3, 0]);
        click(250., 1, cx);
        assert_eq!(order(&table, cx).0, [0, 1, 3, 4, -3]);
        // A column that doesn't sort, an edge, and a drag.
        click(350., 1, cx);
        click(198., 1, cx);
        click(202., 1, cx);
        drag(60., &[70.], cx);
        cx.simulate_event(MouseDownEvent {
            position: at(60.),
            button: MouseButton::Right,
            click_count: 1,
            modifiers: Modifiers::none(),
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: at(60.),
            button: MouseButton::Right,
            click_count: 1,
            modifiers: Modifiers::none(),
        });
        assert_eq!(order(&table, cx).0, [0, 1, 3, 4, -3]);
        // Moved, a column sorts where it is now.
        drag(250., &[150., 90.], cx);
        click(30., 1, cx);
        assert_eq!((columns(&table, cx).0, order(&table, cx).0), (vec![1, 0, 2], vec![-3, 0, 1, 3, 4]));
        // Rows that come, go and change take their places.
        keys.borrow_mut()[1].push(2);
        table.update(cx, |table, cx| table.append_rows(1, cx));
        assert_eq!(order(&table, cx), (vec![5, -3, 0, 1, 3, 4], Some(1), Some(1)));
        keys.borrow_mut()[1].remove(0);
        table.update(cx, |table, cx| table.change_rows(5, |row| row.checked_sub(1), cx));
        assert_eq!(order(&table, cx).0, [4, -2, 0, 2, 3]);
        keys.borrow_mut()[1][3] = 9;
        table.update(cx, |table, cx| table.rows_updated(cx));
        assert_eq!(order(&table, cx).0, [3, 4, -2, 0, 2]);
        table.read_with(cx, |table, _| {
            assert_eq!((table.selected(), table.sort_key()), (Some(1), Some(SortKey { column: 1, descending: true })));
        });
        table.update(cx, |table, cx| table.set_sorting(None, cx));
        assert_eq!(order(&table, cx).0, [0, -2, 2, 3, 4]);
    }

    /// The rows' own height, and a point in a row.
    fn in_row(row: f32, cx: &mut VisualTestContext) -> gpui::Point<gpui::Pixels> {
        cx.update(|_, cx| point(px(30.), px(Table::header_height(cx) + (row + 0.5) * Table::row_height(cx))))
    }

    fn press_row(row: f32, cx: &mut VisualTestContext) {
        let position = in_row(row, cx);
        let button = MouseButton::Left;
        cx.simulate_event(MouseDownEvent { position, button, click_count: 1, modifiers: Modifiers::none(), first_mouse: false });
    }

    fn drag_to_row(row: f32, cx: &mut VisualTestContext) {
        let position = in_row(row, cx);
        cx.simulate_mouse_move(position, MouseButton::Left, Modifiers::none());
    }

    fn drop_at_row(row: f32, cx: &mut VisualTestContext) {
        let position = in_row(row, cx);
        cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
    }

    #[gpui::test]
    fn a_press_goes_on_selecting(cx: &mut TestAppContext) {
        for multiple in [false, true] {
            let (table, mut cx) = shown(|_| {}, cx);
            let cx = &mut cx;
            table.update(cx, |table, cx| {
                table.multiple = multiple;
                table.set_row_count(40, cx);
            });
            let rows = |cx: &VisualTestContext| table.read_with(cx, |table, _| table.selection.rows().collect::<Vec<_>>());
            let selected = |last: usize| if multiple { (1..=last).collect::<Vec<_>>() } else { vec![last] };
            press_row(1., cx);
            drag_to_row(3., cx);
            assert_eq!(rows(cx), selected(3));
            // Beside the table and over its header nothing changes.
            let beside = point(px(-5.), in_row(2., cx).y);
            cx.simulate_mouse_move(beside, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_move(at(30.), MouseButton::Left, Modifiers::none());
            assert_eq!(rows(cx), selected(3));
            // Below, the table scrolls on by itself until the pointer is back or the button up.
            drag_to_row(8., cx);
            let first = rows(cx).last().copied().unwrap_or_default();
            let wait = |cx: &mut VisualTestContext| {
                cx.advance_clock(mouse_drag::AUTOSCROLL_DELAY);
                cx.run_until_parked_with_frame();
            };
            wait(cx);
            wait(cx);
            let later = rows(cx).last().copied().unwrap_or_default();
            assert!(first >= 8 && later > first, "{first} {later}");
            drop_at_row(8., cx);
            wait(cx);
            assert_eq!(rows(cx).last(), Some(&later));
        }
    }

    #[gpui::test]
    fn rows_have_heights_of_their_own(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(|look| (look.header, look.row_height) = (false, Some(20.)), cx);
        let cx = &mut cx;
        table.update(cx, |table, cx| {
            table.set_row_count(10, cx);
            table.set_row_height(1, Some(70.), cx);
        });
        cx.simulate_resize(gpui::size(px(300.), px(100.)));
        cx.run_until_parked_with_frame();
        let press = |y: f32, cx: &mut VisualTestContext| {
            cx.simulate_click(point(px(30.), px(y)), Modifiers::none());
            cx.run_until_parked_with_frame();
            table.read_with(cx, |table, _| table.selected())
        };
        assert_eq!([10., 25., 85., 95.].map(|y| press(y, cx)), [Some(0), Some(1), Some(1), Some(2)]);
        // The last row is 20 high too, at the end of 250.
        let extent = |row: usize, cx: &mut VisualTestContext| table.read_with(cx, |table, cx| table.row_extent(row, cx));
        table.update(cx, |table, cx| table.select(Some(9), cx));
        cx.run_until_parked_with_frame();
        assert_eq!((extent(9, cx), extent(1, cx)), ((80., 20.), (-130., 70.)));
        assert_eq!(press(5., cx), Some(5));
        // The height goes along with its row.
        table.update(cx, |table, cx| table.insert_row(0, cx));
        assert_eq!(table.read_with(cx, |table, cx| [1, 2].map(|row| table.height_of_row(row, cx))), [20., 70.]);
        table.update(cx, |table, cx| table.change_rows(9, |row| row.checked_sub(2), cx));
        assert_eq!(table.read_with(cx, |table, cx| [0, 1].map(|row| table.height_of_row(row, cx))), [70., 20.]);
        table.update(cx, |table, cx| table.set_row_height(0, None, cx));
        assert_eq!(table.read_with(cx, |table, cx| (table.height_of_row(0, cx), table.view(cx).1)), (20., 180.));
    }

    #[gpui::test]
    fn a_dragged_row_changes_places(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(|_| {}, cx);
        let cx = &mut cx;
        table.update(cx, |table, cx| {
            table.set_row_count(5, cx);
            table.set_row_dragging(|_, other, _| other != 4);
        });
        let exchanged = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = exchanged.clone();
        let subscription = cx.update(|_, cx| {
            cx.subscribe(&table, move |_, event: &TableEvent, _| {
                if let TableEvent::RowsExchanged(row, other) = *event {
                    seen.borrow_mut().push((row, other));
                }
            })
        });
        let line = |cx: &VisualTestContext| table.read_with(cx, |table, _| (table.row_dragging.mark(), table.selected()));
        press_row(1., cx);
        drag_to_row(1.3, cx);
        drag_to_row(3., cx);
        assert_eq!(line(cx), (Some((3, DropPlace::Below)), Some(1)));
        // Its own row leaves the line where it is, a row that can't take it and the room below take it away.
        drag_to_row(1., cx);
        assert_eq!(line(cx).0, Some((3, DropPlace::Below)));
        drag_to_row(4., cx);
        assert_eq!(line(cx).0, None);
        drag_to_row(0., cx);
        assert_eq!(line(cx).0, Some((0, DropPlace::Above)));
        drag_to_row(5.5, cx);
        assert_eq!(line(cx), (None, Some(1)));
        drop_at_row(5.5, cx);
        assert_eq!((exchanged.borrow().as_slice(), line(cx).1), (&[][..], Some(1)));
        // At once, without a move on the row itself.
        press_row(1., cx);
        drag_to_row(2., cx);
        drag_to_row(3., cx);
        drop_at_row(3., cx);
        assert_eq!((exchanged.borrow().as_slice(), line(cx).1), (&[(1, 3)][..], Some(3)));
        drop(subscription);
    }

    #[test]
    fn growing_shares_evenly() {
        let free = |widths: &[i64]| widths.iter().map(|width| (*width, 15..=i32::MAX as i64)).collect::<Vec<_>>();
        // The remotes table: Name 75 and URL 250 in a 335 wide view take 5 more each.
        assert_eq!(resize_columns(&free(&[75, 250]), 335), vec![80, 255]);
        assert_eq!(resize_columns(&free(&[75, 250]), 325), vec![75, 250]);
    }

    #[test]
    fn a_column_without_a_limit_takes_the_rest() {
        assert_eq!(resize_columns(&[(16, 16..=16), (120, 120..=120), (200, 200..=i32::MAX as i64)], 500), vec![16, 120, 364]);
    }

    #[test]
    fn shrinking_follows_the_room_to_shrink() {
        // 65 and 235 above the least width: 25 less splits 65:235.
        let widths = resize_columns(&[(80, 15..=100), (250, 15..=500)], 305);
        assert_eq!(widths.iter().sum::<i64>(), 305);
        assert_eq!(widths, vec![75, 230]);
    }

    /// The row and the column selected after each key, or `'` and a text typed.
    #[gpui::test]
    fn typing_goes_from_cell_to_cell(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Light", cx).expect("the theme");
            bind_keys(cx);
        });
        const CELLS: [[&str; 2]; 4] = [["one", "red"], ["two", "green"], ["three", "orange"], ["four", "tomato"]];
        for (keys, expected) in [
            ("'t down down down up escape", "1.0 2.0 3.1 1.0 3.1 3.1"),
            ("'o down down down down", "0.0 1.0 2.1 3.0 3.1"),
            ("'z escape", "- 0.0"),
            ("'r 'e 'd enter", "0.1 0.1 0.1 0.1"),
            ("'t all escape", "1.0 1.0+2 1.0"),
            ("down end 'z escape", "0.0 3.0 3.0 3.0"),
        ] {
            let (table, mut cx) = cx.add_window_view(|window, cx| {
                let columns = ["a", "b"].map(|name| TableColumn::new(name, 75.));
                let mut table = Table::new(columns.into(), |_, _, _, _, _| crate::tree::paint_nothing(), cx);
                table.set_search_cells(|row, column, _| CELLS[row][column].to_owned());
                table.set_multiple_selection();
                table.set_row_count(4, cx);
                window.focus(&table.focus_handle, cx);
                table
            });
            let cx = &mut cx;
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked_with_frame();
            let states = keys.split(' ').map(|key| {
                match key.strip_prefix('\'') {
                    Some(text) => cx.simulate_input(text),
                    None if key == "end" => _ = table.update(cx, |table, cx| table.perform_action("selectLastRow", cx)),
                    None if key == "all" => _ = table.update(cx, |table, cx| table.select_all_found(cx)),
                    None => cx.simulate_keystrokes(key),
                }
                cx.run_until_parked_with_frame();
                table.read_with(cx, |table, _| match (table.selection.min(), table.selected_column()) {
                    (Some(row), column) => {
                        let others = table.selection.rows().count() - 1;
                        let others = if others > 0 { format!("+{others}") } else { String::new() };
                        format!("{row}.{}{others}", column.map_or("-".into(), |column| column.to_string()))
                    }
                    _ => "-".to_owned(),
                })
            });
            assert_eq!(states.collect::<Vec<_>>().join(" "), expected, "{keys}");
        }
    }

    /// The selected row and the lead's row and column after each of the keymap's actions, as in the reference's table.
    #[gpui::test]
    fn actions_move_the_selection(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Light", cx).expect("the theme");
            bind_keys(cx);
        });
        let (table, mut cx) = cx.add_window_view(|window, cx| {
            let columns = ["a", "b", "c"].map(|name| TableColumn::new(name, 75.));
            let mut table = Table::new(columns.into(), |_, _, _, _, _| crate::tree::paint_nothing(), cx);
            table.set_row_count(30, cx);
            table.select_rows(&[3], cx);
            window.focus(&table.focus_handle, cx);
            table
        });
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        for (id, expected) in [
            ("Table-selectNextRow", "4:4.0"),
            ("Table-selectNextRowExtendSelection", "5:5.0"),
            ("Table-selectPreviousRow", "4:4.0"),
            ("Table-selectLastRow", "29:29.0"),
            ("Table-selectFirstRow", "0:0.0"),
            ("Table-selectNextColumn", "0:0.1"),
            ("Table-selectLastColumn", "0:0.2"),
            ("Table-selectPreviousColumn", "0:0.1"),
            ("Table-selectFirstColumn", "0:0.0"),
        ] {
            cx.dispatch_action(crate::PerformAction { id: id.into() });
            let state = table.read_with(cx, |table, _| {
                let rows = table.selection().rows().map(|row| row.to_string()).collect::<Vec<_>>().join(",");
                format!("{rows}:{}.{}", table.selection().lead().expect("a lead"), table.selected_column().expect("a column"))
            });
            assert_eq!(state, expected, "{id}");
        }
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" });
        table.read_with(cx, |table, _| assert_eq!((table.selection().single_row(), table.selection().lead()), (Some(29), Some(0))));
    }

    /// The selected rows, the lead's row and column, after each key.
    #[gpui::test]
    fn keys_go_from_cell_to_cell(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Light", cx).expect("the theme");
            bind_keys(cx);
        });
        for (keys, expected) in [
            ("tab tab tab tab shift-tab shift-tab shift-tab shift-tab", "0:0.0 0:0.1 1:1.0 1:1.1 1:1.0 0:0.1 0:0.0 3:3.1"),
            ("shift-tab shift-tab", "3:3.1 3:3.0"),
            ("right right right left left", "0:0.0 0:0.1 0:0.1 0:0.0 0:0.0"),
            ("left", "0:0.0"),
            ("two tab tab tab tab tab", "12:2.0 12:2.1 12:1.0 12:1.1 12:2.0 12:2.1"),
            ("two shift-tab shift-tab shift-tab right", "12:2.0 12:1.1 12:1.0 12:2.1 2:2.1"),
            ("two left", "12:2.0 2:2.0"),
            ("two shift-right", "12:2.0 12:2.1"),
            ("end tab tab tab home", "0:0.1 1:1.0 1:1.1 2:2.0 2:2.0"),
            ("tab shift-enter shift-enter", "0:0.0 3:3.1 2:2.1"),
            ("two shift-enter shift-enter shift-enter", "12:2.0 12:1.0 12:2.1 12:1.1"),
            ("shift-enter", "3:3.1"),
            ("tab enter enter", "0:0.0 0:0.0 0:0.0"),
            ("two enter enter", "12:2.0 12:2.0 12:2.0"),
            ("home", "0:0.0"),
            ("tab home end home", "0:0.0 0:0.0 0:0.1 0:0.0"),
            ("two home", "12:2.0 2:2.0"),
            ("two end", "12:2.0 2:2.1"),
            ("two shift-end", "12:2.0 12:2.1"),
            ("tab shift-end shift-home", "0:0.0 0:0.1 0:0.0"),
        ] {
            let (table, mut cx) = cx.add_window_view(|window, cx| {
                let columns = ["a", "b"].map(|name| TableColumn::new(name, 75.));
                let mut table = Table::new(columns.into(), |_, _, _, _, _| crate::tree::paint_nothing(), cx);
                table.set_multiple_selection();
                table.set_row_count(4, cx);
                window.focus(&table.focus_handle, cx);
                table
            });
            let cx = &mut cx;
            cx.run_until_parked_with_frame();
            let states = keys.split(' ').map(|key| {
                if key == "two" {
                    table.update(cx, |table, cx| {
                        let mut rows = ListSelection::new();
                        rows.set_interval(1, 2);
                        table.set_selection(rows, cx);
                        table.set_selected_column(Some(0));
                    });
                } else {
                    cx.simulate_keystrokes(key);
                }
                table.read_with(cx, |table, _| {
                    let rows: String = table.selection.rows().map(|row| row.to_string()).collect();
                    let cell = [table.selection.lead(), table.selected_column()].map(|at| at.map_or("-".into(), |at| at.to_string()));
                    format!("{rows}:{}", cell.join("."))
                })
            });
            assert_eq!(states.collect::<Vec<_>>().join(" "), expected, "{keys}");
        }
    }

    /// Presses (`m` with the menu shortcut key, `s` with Shift) and drags (`d`) at a row and a column, and keys; and after each the
    /// selected rows, their anchor and lead, and the same of the columns, as IntelliJ's `JBTable` gives them.
    #[gpui::test]
    fn columns_are_selected_with_the_rows(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Light", cx).expect("the theme");
            bind_keys(cx);
        });
        for (multiple, inputs, expected) in [
            (true, "0.0 m2.1 m2.2 m2.1 m0.3 m0.3", "0:00/0:00 02:22/01:11 0:22/01:22 02:22/01:11 2:00/01:33 02:00/013:33"),
            (false, "0.0 m2.1 m2.2 m2.1 m0.3 m0.3", "0:00/0:00 2:22/1:11 :22/1:22 2:22/1:11 0:00/3:33 :00/:33"),
            (true, "0.0 s2.2 s1.3 s0.0", "0:00/0:00 012:02/012:02 01:01/0123:03 0:00/0:00"),
            (false, "0.0 s2.2 s1.3 s0.0", "0:00/0:00 2:22/2:22 1:11/3:33 0:00/0:00"),
            (true, "1.1 m3.3 ms4.0 ms1.2", "1:11/1:11 13:33/13:33 134:34/0123:30 1234:31/0123:32"),
            (false, "1.1 m3.3 ms4.0 ms1.2", "1:11/1:11 3:33/3:33 4:44/0:00 1:11/2:22"),
            (true, "1.1 m1.1 ms3.3 s2.2", "1:11/1:11 :11/:11 :13/:13 12:12/12:12"),
            (false, "1.1 m1.1 ms3.3 s2.2", "1:11/1:11 :11/:11 :13/:13 2:22/2:22"),
            (true, "0.1 d0.2 d2.3 d1.0", "0:00/1:11 0:00/12:12 012:02/123:13 01:01/01:10"),
            (false, "0.1 d0.2 d2.3 d1.0", "0:00/1:11 0:00/2:22 2:22/3:33 1:11/0:00"),
            (true, "0.1 md1.2 d3.3", "0:00/1:11 01:01/12:12 0123:03/123:13"),
            (false, "0.1 md1.2 d3.3", "0:00/1:11 1:11/2:22 3:33/3:33"),
            (true, "0.0 m1.1 m2.2 DOWN sDOWN", "0:00/0:00 01:11/01:11 012:22/012:22 3:33/2:22 34:34/2:22"),
            (false, "0.0 m1.1 m2.2 DOWN sDOWN", "0:00/0:00 1:11/1:11 2:22/2:22 3:33/2:22 4:44/2:22"),
            (true, "0.0 m1.1 m2.2 RIGHT", "0:00/0:00 01:11/01:11 012:22/012:22 2:22/3:33"),
            (false, "0.0 m1.1 m2.2 RIGHT", "0:00/0:00 1:11/1:11 2:22/2:22 2:22/3:33"),
            (true, "0.0 m1.1 m2.2 sRIGHT", "0:00/0:00 01:11/01:11 012:22/012:22 2:22/23:23"),
            (false, "0.0 m1.1 m2.2 sRIGHT", "0:00/0:00 1:11/1:11 2:22/2:22 2:22/3:33"),
            (true, "0.0 m1.1 m2.2 mA", "0:00/0:00 01:11/01:11 012:22/012:22 01234:22/0123:22"),
            (false, "0.0 m1.1 m2.2 mA", "0:00/0:00 1:11/1:11 2:22/2:22 4:22/3:22"),
            (true, "0.0 m1.1 m2.2 END", "0:00/0:00 01:11/01:11 012:22/012:22 2:22/3:33"),
            (false, "0.0 m1.1 m2.2 END", "0:00/0:00 1:11/1:11 2:22/2:22 2:22/3:33"),
            (true, "0.0 m1.1 m2.2 PGDN", "0:00/0:00 01:11/01:11 012:22/012:22 4:44/2:22"),
            (false, "0.0 m1.1 m2.2 PGDN", "0:00/0:00 1:11/1:11 2:22/2:22 4:44/2:22"),
            (true, "mA DOWN", "01234:--/0123:-- 0:00/0:00"),
            (false, "mA DOWN", "4:--/3:-- 0:00/0:00"),
            (true, "s2.2", "012:02/012:02"),
            (false, "s2.2", "2:22/2:22"),
            (true, "ms2.2", ":02/:02"),
            (false, "ms2.2", ":02/:02"),
            (true, "0.0 m1.1 ROWS m2.2", "0:00/0:00 01:11/01:11 :--/:-- 2:22/2:22"),
            (false, "0.0 m1.1 ROWS m2.2", "0:00/0:00 1:11/1:11 :--/:-- 2:22/2:22"),
        ] {
            let (table, mut cx) = cx.add_window_view(|window, cx| {
                let columns = ["a", "b", "c", "d"].map(|name| TableColumn::new(name, 60.));
                let mut table = Table::new(columns.into(), |_, _, _, _, _| crate::tree::paint_nothing(), cx);
                table.multiple = multiple;
                table.set_row_count(5, cx);
                window.focus(&table.focus_handle, cx);
                table
            });
            let cx = &mut cx;
            cx.simulate_resize(gpui::size(px(240.), px(200.)));
            cx.run_until_parked_with_frame();
            let states = inputs.split(' ').map(|input| {
                let place = input.trim_start_matches(['m', 's', 'd']);
                let held = &input[..input.len() - place.len()];
                let mut modifiers = if held.contains('m') { cx.update(|_, cx| Modifiers::secondary_key(cx)) } else { Modifiers::none() };
                modifiers.shift = held.contains('s');
                if let Some((row, column)) = place.split_once('.') {
                    let [row, column] = [row, column].map(|at| at.parse::<f32>().expect("a place"));
                    let position = point(px(column * 60. + 8.), in_row(row, cx).y);
                    if held.contains('d') {
                        cx.simulate_mouse_move(position, MouseButton::Left, modifiers);
                    } else {
                        let button = MouseButton::Left;
                        cx.simulate_event(MouseDownEvent { position, button, click_count: 1, modifiers, first_mouse: false });
                    }
                } else if place == "ROWS" {
                    table.update(cx, |table, cx| table.set_row_count(5, cx));
                } else {
                    let key = match place {
                        "A" => "a",
                        "PGDN" => "pagedown",
                        key => &key.to_lowercase(),
                    };
                    let shift = if modifiers.shift { "shift-" } else { "" };
                    let menu = if held.contains('m') { if cfg!(target_os = "macos") { "cmd-" } else { "ctrl-" } } else { "" };
                    cx.simulate_keystrokes(&format!("{menu}{shift}{key}"));
                }
                table.read_with(cx, |table, _| {
                    let shown = |selection: &ListSelection| {
                        let ends = [selection.anchor(), selection.lead()].map(|at| at.map_or("-".into(), |at| at.to_string()));
                        format!("{}:{}", selection.rows().map(|at| at.to_string()).collect::<String>(), ends.concat())
                    };
                    format!("{}/{}", shown(&table.selection), shown(&table.columns_selected))
                })
            });
            assert_eq!(states.collect::<Vec<_>>().join(" "), expected, "{inputs}, several: {multiple}");
        }
    }
}
