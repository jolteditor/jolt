// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/table/JBTable.java
// - platform/platform-api/src/com/intellij/ui/table/TableView.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/DarculaTableHeaderUI.java
// - platform/core-ui/src/ui/TableCellState.java
// - platform/platform-api/src/com/intellij/ui/hover/TableHoverListener.java
// - platform/platform-impl/src/com/intellij/ui/TableExpandableItemsHandler.java
// - platform/platform-impl/src/com/intellij/ui/TableHeaderExpandableItemsHandler.java

//! A table with a header (`JBTable` in its scroll pane): the header's column names over the rows,
//! one row selected at a time or several (`setSelectionMode`), the hovered row highlighted, the columns sharing the width as a
//! `JTable` shares it, and the empty text over a table with no rows. A cell or a column name cut
//! off at its column's edge shows whole in a hint (`TableExpandableItemsHandler`,
//! `TableHeaderExpandableItemsHandler`), which `JBTable` installs.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement,
    KeyBinding, MouseButton, MouseDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement as _, Styled, Window, actions,
    canvas, div, px,
};

use crate::colored_text::ColoredCell;
use crate::current_theme::table;
use crate::list_selection::{self, ListSelection, TableKey};
use crate::name_matcher::MinusculeMatcher;
use crate::scrollbar::{self, Axis, ScrollRange, Scrollbar};
use crate::speed_search::{Comparator, SpeedSearch, SpeedSearchHost, SpeedSearchInput};
use crate::uniform_list::{ScrollStrategy, UniformListScrollHandle, uniform_list};
use crate::{ActiveTheme, FontMetrics};

type Footer = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;
type EmptyLines = Rc<dyn Fn(&App) -> Vec<crate::status_text::StatusLine>>;

actions!(table, [SelectPreviousRow, SelectNextRow, Enter]);

const KEY_CONTEXT: &str = "JoltTable";

/// `BasicTableUI`'s keys for a table that selects rows. Enter isn't among them
/// (`LookAndFeelThemeAdapter`, which leaves out its `selectNextRowCell`), but ends a speed search.
pub fn bind_keys(cx: &mut App) {
    crate::speed_search::bind_keys(KEY_CONTEXT, cx);
    cx.bind_keys([
        KeyBinding::new("up", SelectPreviousRow, Some(KEY_CONTEXT)),
        KeyBinding::new("down", SelectNextRow, Some(KEY_CONTEXT)),
        KeyBinding::new("enter", Enter, Some(KEY_CONTEXT)),
    ]);
    let keys = [
        ("pageup", "scrollUpChangeSelection"),
        ("pagedown", "scrollDownChangeSelection"),
        ("ctrl-home", "selectFirstRow"),
        ("ctrl-end", "selectLastRow"),
        ("shift-up", "selectPreviousRowExtendSelection"),
        ("shift-down", "selectNextRowExtendSelection"),
        ("shift-pageup", "scrollUpExtendSelection"),
        ("shift-pagedown", "scrollDownExtendSelection"),
        ("ctrl-shift-home", "selectFirstRowExtendSelection"),
        ("ctrl-shift-end", "selectLastRowExtendSelection"),
    ];
    cx.bind_keys(keys.map(|(key, action)| KeyBinding::new(key, TableKey { action: action.into() }, Some(KEY_CONTEXT))));
}

/// The default renderer's `JLabel` border merged with `JBTableHeader`'s indent
/// (`JBUI.Borders.empty(0, 8)`): the header text's left inset.
const HEADER_TEXT_INSET: f32 = 8.;
/// Table.cellNoFocusBorder (Darcula and IntelliJ themes).
pub const CELL_INSET: f32 = 3.;
/// `TableHeaderExpandableItemsHandler.getCellRendererAndBounds`: the room added to a column
/// name's renderer (`JBUI.scale(5)`).
const HEADER_HINT_EXTRA: f32 = 5.;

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
    DoubleClicked(usize),
    /// A press on a cell, by its row and column, after the selection it made (`editCellAt`).
    CellPressed(usize, usize),
    /// A press and release on a row (`mouseClicked`), after the selection the press made.
    Clicked {
        row: usize,
        modifiers: gpui::Modifiers,
        count: usize,
    },
    /// A press on a table that isn't focusable, for a listener that passes the focus on
    /// (`transferFocus`).
    Pressed,
    /// The menu of [`Table::set_popup_menu`] was asked for, at a window position.
    ContextMenu(gpui::Point<gpui::Pixels>),
    /// The rows were scrolled, or their number or the view's size changed (an `AdjustmentListener`
    /// on the scroll bar); or they have been laid out after [`Table::report_view`].
    ViewChanged,
}

/// A cell, from its row, its column and its state: the renderer reads what the cell shows and
/// returns the painter drawing it, which must not read an entity (the hint paints it in a window
/// of its own; see [`crate::tree::Renderer`]).
type Renderer = dyn Fn(usize, usize, CellState, &mut Window, &mut App) -> crate::tree::CellPainter;

/// A cell's renderer's preferred width, from its row and column.
type CellWidth = dyn Fn(usize, usize, &mut Window, &mut App) -> f32;

/// A row's text for the speed search (`getElementText`).
type SearchText = dyn Fn(usize, &App) -> Option<String>;

pub struct Table {
    columns: Vec<TableColumn>,
    enabled: bool,
    fixed_first: Option<f32>,
    /// The columns' widths at the last layout.
    widths: Vec<f32>,
    row_count: usize,
    selection: ListSelection,
    /// `ListSelectionModel.MULTIPLE_INTERVAL_SELECTION`: clicks with modifiers and drags select
    /// several rows.
    multiple: bool,
    /// The left button went down on a row and is still down, with whether it toggles.
    selecting: Option<bool>,
    hovered: Option<usize>,
    /// `setVisibleRowCount`: the rows the preferred height makes room for.
    visible_row_count: usize,
    /// `setPreferredScrollableViewportSize`'s width.
    viewport_width: f32,
    empty_text: SharedString,
    /// The empty text's lines, with their links, instead of a text alone (`appendLine`).
    empty_lines: Option<EmptyLines>,
    renderer: Rc<Renderer>,
    cell_width: Option<Rc<CellWidth>>,
    search_text: Option<Rc<SearchText>>,
    /// Whether a row is one cell, the first column's, across all the columns.
    spanning: Option<Rc<dyn Fn(usize) -> bool>>,
    /// Where the mouse last was over a row: GPUI repeats its place when the rows change under it.
    mouse: Option<gpui::Point<gpui::Pixels>>,
    speed_search: SpeedSearch,
    focus_handle: FocusHandle,
    scroll_handle: UniformListScrollHandle,
    scrollbar: Entity<Scrollbar>,
    /// The cell under the mouse, and the column selection's lead (`JTable.changeSelection` sets it
    /// to the clicked column), which with the selected row makes the selected cell.
    hovered_cell: Option<(usize, usize)>,
    selected_column: Option<usize>,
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
    /// The rows' view in the window, from the last paint.
    rows_bounds: Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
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
    /// The lines after the rows and the columns (`setShowGrid`, a `JTable`'s default).
    pub grid: bool,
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
            grid: false,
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
            columns,
            enabled: true,
            fixed_first: None,
            widths: Vec::new(),
            row_count: 0,
            selection: ListSelection::new(),
            multiple: false,
            selecting: None,
            hovered: None,
            visible_row_count: 4,
            viewport_width,
            // `StatusText.getDefaultEmptyText`.
            empty_text: "Nothing to show".into(),
            empty_lines: None,
            renderer: Rc::new(renderer),
            cell_width: None,
            search_text: None,
            spanning: None,
            mouse: None,
            speed_search: SpeedSearch::new(Comparator::DEFAULT),
            focus_handle: cx.focus_handle().tab_stop(true),
            scroll_handle,
            scrollbar,
            hovered_cell: None,
            selected_column: None,
            expandable: Default::default(),
            expandable_seen: (None, None, 0),
            header_expandable: Default::default(),
            look: TableLook::default(),
            footer: None,
            report_view: false,
            popup_menu: false,
            rows_bounds: Default::default(),
        }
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

    /// Typing over the table searches its rows' texts (`SpeedSearchBase` with a comparator that
    /// matches anywhere and not by humps).
    pub fn set_search_text(&mut self, text: impl Fn(usize, &App) -> Option<String> + 'static) {
        self.search_text = Some(Rc::new(text));
    }

    /// The background a row paints under its cells: the selection's, the hovered row's, or the
    /// table's.
    fn row_background(&self, index: usize, focused: bool, cx: &App) -> Hsla {
        let theme = cx.theme();
        if self.selection.contains(index) {
            table::selection_background(theme, focused)
        } else if self.hovered == Some(index) {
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
        self.selected_column == Some(column)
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
        let width = (self.cell_width.clone()?)(row, column, window, cx);
        let focused = crate::popup_window::contains_focus(&self.focus_handle, window, cx);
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
        let (inset, arc) = self.look.panel_selection.unwrap_or((0., 0.));
        let item = crate::expandable_items::ExpandedItem {
            cell: gpui::Bounds::new(bounds.origin, gpui::size(px(width), bounds.size.height)),
            visible_right: bounds.right(),
            arc,
            inset_right: inset,
            border: crate::expandable_items::BORDER,
        };
        let background = self.row_background(row, focused, cx);
        let painter = (self.renderer.clone())(row, column, state, window, cx);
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
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let text_width = crate::text_metrics::java_string_width(&name, &font, theme.ui_font_size, window);
        let width = f32::from(text_width) + 2. * HEADER_TEXT_INSET + HEADER_HINT_EXTRA;
        let item = crate::expandable_items::ExpandedItem {
            cell: gpui::Bounds::new(bounds.origin, gpui::size(px(width), bounds.size.height)),
            visible_right: bounds.right(),
            arc: 0.,
            inset_right: 0.,
            border: crate::expandable_items::BORDER,
        };
        let background = table::header_background(theme);
        let (foreground, top) = (table::header_foreground(theme), header_text_top(cx));
        let line_height = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx).line_height();
        let painter: crate::tree::CellPainter = Rc::new(move |_, _| {
            div()
                .relative()
                .size_full()
                .text_color(foreground)
                .child(
                    div().absolute().left(px(HEADER_TEXT_INSET)).top(top).line_height(line_height).whitespace_nowrap().child(name.clone()),
                )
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
        let seen = (selected, self.selected_column, self.row_count);
        if seen != self.expandable_seen {
            self.expandable_seen = seen;
            let key = selected.zip(self.selected_column);
            self.expandable.selection_change(key, false, focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
        }
    }

    /// The model's rows changed (`fireTableDataChanged`): the selection is cleared.
    pub fn set_row_count(&mut self, rows: usize, cx: &mut Context<Self>) {
        self.row_count = rows;
        self.hovered = None;
        self.selecting = None;
        if !self.selection.is_empty() {
            cx.emit(TableEvent::SelectionChanged(None));
        }
        self.selection.reset();
        cx.notify();
    }

    /// A row was inserted at `row` (`fireTableRowsInserted`): the selection moves with its rows.
    pub fn insert_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.row_count += 1;
        let before = self.selection.clone();
        self.selection.insert_row(row);
        if self.selection != before {
            cx.emit(TableEvent::SelectionChanged(self.selection.lead()));
        }
        cx.notify();
    }

    /// Rows were added after the last (`fireTableRowsInserted`): the selection stays.
    pub fn append_rows(&mut self, rows: usize, cx: &mut Context<Self>) {
        self.row_count += rows;
        cx.notify();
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

    /// Where a popup for the table goes (`PopupFactoryImpl.guessBestPopupLocation`): the bottom left
    /// of the row selected last, scrolled into view.
    pub fn popup_location(&mut self, cx: &mut Context<Self>) -> Option<gpui::Point<gpui::Pixels>> {
        let row = self.selection.lead().max(self.selection.anchor())?;
        let (view, _) = self.view(cx);
        let height = self.effective_height(cx);
        let bounds = self.rows_bounds.get();
        let row_top = self.look.list_inset + row as f32 * height;
        let mut top = row_top - f32::from(view.offset);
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
        (self.scrollbar.read(cx).range().get(), self.row_count as f32 * self.effective_height(cx) + 2. * self.look.list_inset)
    }

    pub fn set_columns(&mut self, columns: Vec<TableColumn>, cx: &mut Context<Self>) {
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
        self.fixed_first = Some(width + 2. * CELL_INSET + 2.);
    }

    /// A first column of a set width (`TableColumn.setMinWidth` and `setMaxWidth`), the second
    /// taking the rest.
    pub fn set_first_column_width(&mut self, width: f32) {
        self.fixed_first = Some(width);
    }

    /// `setEnabled`: a disabled table takes no input, its text and its header's grey.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        cx.notify();
    }

    /// A column's width at the last layout.
    pub fn column_width(&self, column: usize) -> f32 {
        self.widths.get(column).copied().unwrap_or_default()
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

    /// `setSelectionMode(MULTIPLE_INTERVAL_SELECTION)`.
    pub fn set_multiple_selection(&mut self) {
        self.multiple = true;
    }

    /// `JTable.getSelectedRow`: the first selected row.
    pub fn selected(&self) -> Option<usize> {
        self.selection.min()
    }

    /// The selected rows, with their anchor and lead.
    pub fn selection(&self) -> &ListSelection {
        &self.selection
    }

    /// The column of the cell that has the lead (`JTable.getColumnModel().getSelectionModel()`'s).
    pub fn selected_column(&self) -> Option<usize> {
        self.selected_column
    }

    pub fn set_selected_column(&mut self, column: Option<usize>) {
        self.selected_column = column;
    }

    /// Selects one row, or none, and shows it.
    pub fn select(&mut self, row: Option<usize>, cx: &mut Context<Self>) {
        let row = row.filter(|row| *row < self.row_count);
        if let Some(row) = row
            && self.selection.single_row() != Some(row)
        {
            self.scroll_handle.scroll_to_item(row, ScrollStrategy::Nearest);
        }
        self.set_selection(row.map_or_else(ListSelection::new, ListSelection::single), cx);
    }

    fn set_selection(&mut self, selection: ListSelection, cx: &mut Context<Self>) {
        if self.selection != selection && (self.look.selectable || selection.is_empty()) {
            let same_rows = self.selection.rows().eq(selection.rows());
            self.selection = selection;
            if !same_rows {
                cx.emit(TableEvent::SelectionChanged(self.selection.min()));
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
            ends: None,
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

    /// `JTable.changeSelection`: the selection a click on `row` makes, the row brought into view.
    fn change_selection(&mut self, row: usize, toggle: bool, extend: bool, cx: &mut Context<Self>) {
        let (mut selection, mut viewport) = (self.selection.clone(), self.viewport(cx));
        list_selection::change_selection(&mut selection, &mut viewport, row, toggle, extend);
        self.set_view_offset(viewport.offset);
        self.set_selection(selection, cx);
        cx.notify();
    }

    /// `JBTable.getRowHeight`: the tallest renderer's (a colored cell's), at least the label font's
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

    /// The columns' widths in a table `width` wide (`JTable.doLayout` with
    /// `AUTO_RESIZE_SUBSEQUENT_COLUMNS` and no column resized).
    fn column_widths(&self, width: f32) -> Vec<f32> {
        if let Some(first) = self.fixed_first
            && self.columns.len() == 2
        {
            return vec![first, (width - first).max(0.)];
        }
        let widths: Vec<_> =
            self.columns.iter().map(|column| (column.preferred_width as i64, column.min_width as i64..=column.max_width as i64)).collect();
        resize_columns(&widths, width as i64).into_iter().map(|width| width as f32).collect()
    }

    fn select_previous_row(&mut self, _: &SelectPreviousRow, _: &mut Window, cx: &mut Context<Self>) {
        if self.search_navigate("up", cx) {
            return;
        }
        let row = self.selection.lead().map_or(0, |row| row.saturating_sub(1));
        self.select(Some(row), cx);
    }

    fn select_next_row(&mut self, _: &SelectNextRow, _: &mut Window, cx: &mut Context<Self>) {
        if self.search_navigate("down", cx) {
            return;
        }
        let row = self.selection.lead().map_or(0, |row| (row + 1).min(self.row_count.saturating_sub(1)));
        self.select(Some(row), cx);
    }

    fn table_key(&mut self, key: &TableKey, _: &mut Window, cx: &mut Context<Self>) {
        // The page keys close the popup and go on (`SpeedSearchBase.processKeyEvent`).
        if key.action.starts_with("scroll") {
            self.hide_search(cx);
        }
        if !self.enabled || !self.look.selectable {
            return;
        }
        self.perform_action(&key.action, cx);
        if let Some(lead) = self.selection.lead().filter(|_| !self.multiple) {
            self.set_selection(ListSelection::single(lead), cx);
        }
    }

    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        // `SearchField.processKeyEvent`: Enter closes the popup and goes on.
        self.hide_search(cx);
        cx.propagate();
    }

    fn mouse_down(&mut self, row: usize, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
        if self.multiple {
            // The menu shortcut key toggles (`BasicTableUI`'s `isMenuShortcutKeyDown`).
            let toggle = event.modifiers.secondary(cx);
            self.selecting = Some(toggle);
            self.change_selection(row, toggle, event.modifiers.shift, cx);
        } else {
            self.select(Some(row), cx);
        }
        if let Some(column) = self.selected_column {
            cx.emit(TableEvent::CellPressed(row, column));
        }
        // `DoubleClickListener`.
        if event.click_count == 2 {
            cx.emit(TableEvent::DoubleClicked(row));
        }
    }

    fn render_header(&self, widths: &[f32], window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let height = Self::header_height(cx);
        let total: f32 = widths.iter().sum();
        let separator = table::header_separator(theme);
        // The cells are laid out a pixel shorter, above the bottom separator.
        let cell_height = height as i32 - 1;
        let top = header_text_top(cx);
        let mut x = 0.;
        let mut cells = Vec::new();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        for (index, (column, width)) in self.columns.iter().zip(widths).enumerate() {
            // Each column but the first starts with a separator, a pixel in from the top and
            // bottom of the cell.
            if index > 0 {
                cells.push(
                    div().absolute().left(px(x)).top(px(1.)).w(px(1.)).h(px((cell_height - 2) as f32)).bg(separator).into_any_element(),
                );
            }
            let room = (width - 2. * HEADER_TEXT_INSET).max(0.);
            let name = crate::text_metrics::clip_string(&column.name, room, &font, theme.ui_font_size, window);
            cells.push(
                div()
                    .absolute()
                    .left(px(x + HEADER_TEXT_INSET))
                    .top(top)
                    .w(px(room))
                    .overflow_hidden()
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .child(name)
                    .into_any_element(),
            );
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
        div()
            .relative()
            .flex_none()
            .h(px(height))
            .w_full()
            .text_color(if self.enabled { table::header_foreground(theme) } else { table::header_disabled_foreground(theme) })
            .child(div().absolute().top_0().left_0().w(px(total)).h(px(height)).bg(table::header_background(theme)))
            .child(div().absolute().left_0().top(px(height - 1.)).w(px(total)).h(px(1.)).bg(table::header_bottom_separator(theme)))
            .children(cells)
            .into_any_element()
    }

    fn render_row(&self, index: usize, widths: &[f32], focused: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.selection.contains(index);
        let hovered = self.look.hover && self.hovered == Some(index);
        let panel = self.look.panel_selection;
        let background = (panel.is_none() && (selected || hovered)).then(|| self.row_background(index, focused, cx));
        let panel_selection = panel.filter(|_| selected).map(|(inset, arc)| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(inset))
                .right(px(inset))
                .rounded(px(arc / 2.))
                .bg(table::selection_background(cx.theme(), focused))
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
        let height = self.effective_height(cx);
        let (renderer, preferred, spacing) = (self.renderer.clone(), self.cell_width.clone(), self.spacing());
        let mut x = 0.;
        let mut cells = Vec::new();
        let whole = [widths.iter().sum()];
        let spans = self.spanning.as_ref().is_some_and(|spanning| spanning(index));
        for (column, width) in if spans { &whole } else { widths }.iter().enumerate() {
            let key = (index, column);
            let area = gpui::size(width - spacing, height - spacing);
            // `ExpandedItemRendererComponentWrapper`: an expanded cell is laid out at its preferred width.
            let expanded = preferred.as_ref().filter(|_| self.expandable.expanded() == Some(&key));
            let cell_width = expanded.map_or(area.width, |preferred| preferred(index, column, window, cx).max(area.width));
            let state = CellState { width: cell_width, has_focus: self.is_focused_cell(index, column, window), ..state.clone() };
            let cell = renderer(index, column, state, window, cx)(window, cx);
            cells.push(
                div()
                    .id(("table-cell", index * 64 + column))
                    .absolute()
                    .top_0()
                    .left(px(x))
                    .w(px(*width))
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
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, _| this.selected_column = Some(column)),
                    )
                    .into_any_element(),
            );
            x += width;
            // `BasicTableUI.paintGrid`.
            if self.look.grid {
                let line = div().absolute().left(px(x - 1.)).top_0().w(px(1.)).h(px(height)).bg(table::grid(cx.theme()));
                cells.push(line.into_any_element());
            }
        }
        if self.look.grid {
            let line = div().absolute().left_0().top(px(height - 1.)).w(px(x)).h(px(1.)).bg(table::grid(cx.theme()));
            cells.push(line.into_any_element());
        }
        div()
            .id(("table-row", index))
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
            .on_click(cx.listener(move |_, event: &gpui::ClickEvent, _, cx| {
                cx.emit(TableEvent::Clicked { row: index, modifiers: event.modifiers(), count: event.click_count() });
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
                        this.select(Some(index), cx);
                    }
                }),
            )
            // Moving with the button down extends the selection to the row under the pointer
            // (`mouseDragged`).
            .on_mouse_move(cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                let moved = this.mouse.replace(event.position) != Some(event.position);
                if event.pressed_button != Some(MouseButton::Left) {
                    this.selecting = None;
                    if this.look.hover_selects && moved && event.pressed_button.is_none() && this.selection.single_row() != Some(index) {
                        let mut selection = this.selection.clone();
                        selection.set_interval(index, index);
                        this.set_selection(selection, cx);
                        cx.notify();
                    }
                } else if let Some(toggle) = this.selecting
                    && this.selection.lead() != Some(index)
                {
                    this.change_selection(index, toggle, true, cx);
                }
            }))
            .into_any_element()
    }
}

/// Where a column name's text sits in the header's cell, a pixel shorter than the header
/// (`DarculaTableHeaderUI`'s label, centered on its baseline).
fn header_text_top(cx: &App) -> gpui::Pixels {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    let cell_height = Table::header_height(cx) as i32 - 1;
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

impl SpeedSearchHost for Table {
    fn speed_search(&mut self) -> &mut SpeedSearch {
        &mut self.speed_search
    }

    fn can_search(&self) -> bool {
        self.search_text.is_some()
    }

    fn element_count(&self) -> usize {
        self.row_count
    }

    fn element_text(&self, index: usize, cx: &App) -> Option<String> {
        self.search_text.as_ref().and_then(|text| text(index, cx))
    }

    fn selected_element(&self) -> Option<usize> {
        self.selected()
    }

    /// `setSelectionInterval` and `TableUtil.scrollSelectionToVisible`.
    fn select_element(&mut self, index: usize, cx: &mut Context<Self>) {
        self.select(Some(index), cx);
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
        // `RenderingUtil.isFocused`: with `ALWAYS_PAINT_SELECTION_AS_FOCUSED`, while its window is
        // active.
        let focused = self.look.selection_focused
            || (self.look.always_focused && crate::popup_window::is_active(window, cx))
            || crate::popup_window::contains_focus(&self.focus_handle, window, cx);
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
            let rows = self.row_count as f32 * self.effective_height(cx);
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
            .children(search_popup)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::select_previous_row))
            .on_action(cx.listener(Self::select_next_row))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::table_key))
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
                    .children(footer)
                    .children(status)
                    .child(scrollbar::overlay(&self.scrollbar, Axis::Vertical, false)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
