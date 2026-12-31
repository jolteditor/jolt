// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/table/JBTable.java
// - platform/platform-api/src/com/intellij/ui/table/TableView.java
// - platform/platform-api/src/com/intellij/ui/TableToolbarDecorator.java
// - platform/platform-api/src/com/intellij/util/ui/ComboBoxCellEditor.java
// - platform/util/ui/src/com/intellij/ui/TableUtil.java

//! A table whose cells are edited in place: in a text field, one with a button to browse for a file, a combo box or a button that opens
//! a list; or they are check boxes, or open a list themselves. What is wrong with a text shows as an icon in its cell, and in a popup.

mod cells;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Edges, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    KeystrokeEvent, MouseButton, ParentElement as _, Pixels, Point, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px, size,
};
use jolt_util::machine_path::MachinePath;

use crate::browse_field::{Browse, browse};
use crate::combo_box::ComboBox;
use crate::combo_box_button::{ComboBoxButton, PANEL_INSET};
use crate::field_extensions::{self, Extension};
use crate::form::Outline;
use crate::form::{field_style, outline_ring};
use crate::table::{CELL_INSET, CellState, Table, TableColumn, TableEvent, TableLook, framed_cell};
use crate::text_field::TextField;
use crate::text_metrics::java_string_width;
use crate::tree::CellPainter;
use crate::validation_popup::ValidationTooltip;
use crate::{ActiveTheme as _, FontMetrics, checkbox};
use cells::{CELL_INSET_Y, OpenList, VALIDATION_ROOM};

pub use cells::{CellList, CellLook, CellValue, ListPlace};

/// A text field's margin and border at its sides in a cell (`DarculaTextFieldUI.getDefaultMargins`, `DarculaTextBorder`).
const EDITOR_INSET: f32 = 3. + EDITOR_BORDER_ROOM;
/// `DarculaTextFieldUI.getDefaultMargins` in a cell.
const EDITOR_MARGINS: Edges<Pixels> = Edges { top: px(0.), right: px(3.), bottom: px(0.), left: px(3.) };
/// `DarculaTextBorder.getBorderInsets`' sides in a cell.
const EDITOR_BORDER_ROOM: f32 = 3.;
/// `CellEditor.border.width`.
const EDITOR_BORDER: f32 = 2.;
/// The grid's line after each cell.
pub const GRID: f32 = 1.;

/// What a column's cells are.
pub enum CellKind {
    Text,
    /// A text chosen or typed in a combo box.
    Combo(CellCombo),
    /// A path, with a button to browse for it (`TextFieldWithBrowseButton`).
    Path(Browse),
    /// A text chosen from the list that a button opens (`ComboBoxAction`), which [`EditableTable::on_choose`] shows.
    Choice,
    /// A value with an arrow, which opens a list to choose from (`ComboBoxTableRenderer`).
    List(Rc<CellList>),
    CheckBox,
}

/// A combo box that edits a cell (`DefaultCellEditor` with a `JComboBox`). Choosing a value ends the editing.
#[derive(Clone)]
pub struct CellCombo {
    items: Vec<SharedString>,
    is_editable: bool,
    has_border: bool,
    click_count: usize,
}

impl CellCombo {
    /// One of `items`, with a border that shows the focus and what is wrong with the value.
    pub fn new(items: Vec<SharedString>) -> Self {
        Self { items, is_editable: false, has_border: true, click_count: 1 }
    }

    /// Other texts can be typed.
    pub fn editable(mut self) -> Self {
        self.is_editable = true;
        self
    }

    /// Without the border (`ComboBoxCellEditor`), and so without a sign of the focus and of errors.
    pub fn without_border(mut self) -> Self {
        self.has_border = false;
        self
    }

    /// The clicks that start the editing (`setClickCountToStart`): one, or two in a `ComboBoxCellEditor` that doesn't say.
    pub fn with_click_count(mut self, count: usize) -> Self {
        self.click_count = count;
        self
    }
}

/// What is wrong with a cell, and whether that is only a warning (`ValidationInfo`).
pub type Wrong = (String, bool);

/// The rows of an [`EditableTable`] (`EditableModel`).
pub trait EditableModel {
    fn row_count(&self) -> usize;
    fn kind(&self, column: usize) -> CellKind;
    /// `getValueAt` and `setValueAt` of a text.
    fn text(&self, row: usize, column: usize) -> String;
    fn set_text(&mut self, row: usize, column: usize, text: String);
    /// What the button of a [`CellKind::Choice`] shows for the text.
    fn button_text(&self, row: usize, column: usize) -> String {
        self.text(row, column)
    }
    /// The same of a check box.
    fn is_checked(&self, _row: usize, _column: usize) -> bool {
        false
    }
    fn set_checked(&mut self, _row: usize, _column: usize, _checked: bool) {}
    fn add_row(&mut self) {}
    fn remove_row(&mut self, _row: usize) {}
    fn exchange_rows(&mut self, _row: usize, _other: usize) {}
    /// `isCellEditable`, and whether the cell's editor has a component for it.
    fn is_editable(&self, _row: usize, _column: usize) -> bool {
        true
    }
    /// The painter of a cell `height` high whose column has a renderer of its own, and its preferred width.
    fn painter(&self, _row: usize, _column: usize, _state: &CellState, _height: f32, _cx: &App) -> Option<CellPainter> {
        None
    }
    fn width(&self, _row: usize, _column: usize, _window: &Window, _cx: &App) -> Option<f32> {
        None
    }
    /// What is wrong with a text, as an HTML message (`TableCellValidator`).
    fn validate(&self, _row: usize, _column: usize, _text: &str) -> Option<Wrong> {
        None
    }
    /// Whether a text is checked as it is typed (`ComponentValidator.andRegisterOnDocumentListener`), rather than shows what was wrong
    /// with the old one until it is changed (`StatefulValidatingCellEditor`).
    fn validates_typed(&self, _column: usize) -> bool {
        false
    }
    /// Whether the list of a row's cell offers a value (`ComboBoxTableRenderer.isApplicable`).
    fn is_applicable(&self, _row: usize, _column: usize, _value: &str) -> bool {
        true
    }
}

/// What edits a cell.
enum CellEditor {
    Text(Entity<TextField>),
    Path(Entity<TextField>, Browse),
    Combo(Entity<ComboBox>),
    Choice(Choice),
    List(Option<OpenList>, SharedString),
}

/// A button with what is chosen now.
struct Choice {
    text: SharedString,
    button_text: SharedString,
    focus: FocusHandle,
    /// The press that started the editing goes on to the button.
    opens: Rc<Cell<bool>>,
    open: Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>,
}

impl CellEditor {
    fn field(&self, cx: &App) -> Option<Entity<TextField>> {
        match self {
            Self::Text(field) | Self::Path(field, _) => Some(field.clone()),
            Self::Combo(combo) => combo.read(cx).editor().cloned(),
            Self::Choice(_) | Self::List(..) => None,
        }
    }

    fn focus_handle(&self, cx: &App) -> Option<FocusHandle> {
        match self {
            Self::Choice(choice) => Some(choice.focus.clone()),
            Self::Combo(combo) => Some(combo.focus_handle(cx)),
            _ => self.field(cx).map(|field| field.focus_handle(cx)),
        }
    }

    /// `getCellEditorValue`.
    fn text(&self, cx: &App) -> Option<String> {
        match self {
            Self::Choice(choice) => Some(choice.text.to_string()),
            Self::List(_, text) => Some(text.to_string()),
            Self::Combo(combo) => Some(combo.read(cx).selected_text(cx).to_string()),
            _ => self.field(cx).map(|field| field.read(cx).text().to_owned()),
        }
    }
}

struct Editing {
    row: usize,
    column: usize,
    editor: CellEditor,
    /// What was wrong with the text (`CELL_VALIDATION_PROPERTY`), until it changes from the one it was.
    wrong: Rc<RefCell<Option<Wrong>>>,
    before: String,
    tooltip: ValidationTooltip,
    /// `terminateEditOnFocusLost`.
    _focus_lost: Option<Subscription>,
}

impl Editing {
    /// What is wrong with what the editor has.
    fn wrong(&self, model: &dyn EditableModel, cx: &App) -> Option<Wrong> {
        let text = self.editor.text(cx).filter(|_| !matches!(self.editor, CellEditor::Choice(_) | CellEditor::List(..)))?;
        if model.validates_typed(self.column) {
            return model.validate(self.row, self.column, &text);
        }
        if text != self.before {
            self.wrong.take();
        }
        self.wrong.borrow().clone()
    }
}

/// Told of a cell's new text, given its row, its column and the text it had.
type Edited = Rc<dyn Fn(usize, usize, &str, &mut App)>;

/// Shows the list of a cell's button, given its row, its column and the button's bounds in the window.
type Choose = Rc<dyn Fn(usize, usize, Bounds<Pixels>, &mut Window, &mut App)>;

pub struct EditableTable {
    model: Rc<RefCell<dyn EditableModel>>,
    table: Entity<Table>,
    row_height: f32,
    columns: usize,
    editing: Rc<RefCell<Option<Editing>>>,
    edited: Option<Edited>,
    choose: Option<Choose>,
    /// Typing searches rather than edits (`TableSpeedSearch`).
    is_searched: bool,
    /// See [`Self::set_space_ticks`].
    space_ticks: Option<usize>,
    grid: f32,
    enabled: bool,
    /// What is wrong with the cell under the mouse (`CellTooltipManager`).
    tooltip: ValidationTooltip,
    _keys: Subscription,
}

/// The cell `offset` cells after another, going round (`BasicTableUI`'s `selectNextColumnCell` and the like).
fn cell_after(row: usize, column: usize, (rows, columns): (usize, usize), offset: isize) -> (usize, usize) {
    let cells = (rows * columns) as isize;
    let next = ((row * columns + column) as isize + offset).rem_euclid(cells.max(1)) as usize;
    (next / columns, next % columns)
}

/// The cell above another, or the bottom one of the column before (`selectPreviousRowCell`).
fn cell_above(row: usize, column: usize, (rows, columns): (usize, usize)) -> (usize, usize) {
    if row > 0 { (row - 1, column) } else { (rows.saturating_sub(1), (column + columns - 1) % columns) }
}

impl EditableTable {
    /// A table of `columns` over the rows of `model`, each `row_height` high with the grid's line.
    pub fn new(columns: Vec<TableColumn>, model: Rc<RefCell<dyn EditableModel>>, row_height: f32, cx: &mut Context<Self>) -> Self {
        // `DefaultTableCellRenderer` paints the selection the same without the focus.
        let look = TableLook { row_height: Some(row_height), grid: true, selection_focused: true, ..Default::default() };
        Self::with_look(columns, model, look, cx)
    }

    /// The same with another look.
    pub fn with_look(columns: Vec<TableColumn>, model: Rc<RefCell<dyn EditableModel>>, look: TableLook, cx: &mut Context<Self>) -> Self {
        let row_height = look.row_height.unwrap_or_else(|| Table::row_height(cx));
        let grid = if look.grid { GRID } else { 0. };
        let (count, rows, this) = (columns.len(), model.borrow().row_count(), cx.weak_entity());
        let editing: Rc<RefCell<Option<Editing>>> = Default::default();
        let (shown, edited) = (model.clone(), editing.clone());
        let (measured, measured_editing) = (model.clone(), editing.clone());
        let copied = model.clone();
        let cell_height = row_height - grid;
        let table = cx.new(|cx: &mut Context<Table>| {
            let focus: Rc<std::cell::OnceCell<FocusHandle>> = Default::default();
            let of_table = focus.clone();
            let renderer = move |row: usize, column: usize, state: CellState, window: &mut Window, cx: &mut App| {
                let model = shown.borrow();
                if row >= model.row_count() {
                    return crate::tree::paint_nothing();
                }
                if let Some(editing) = edited.borrow().as_ref().filter(|editing| (editing.row, editing.column) == (row, column)) {
                    let area = size(state.width, cell_height);
                    if !matches!(editing.editor, CellEditor::List(..)) {
                        let wrong = editing.wrong(&*model, cx);
                        return crate::tree::paint_once(render_editor(editing, wrong, area, of_table.get(), window, cx));
                    }
                }
                let kind = model.kind(column);
                let is_edited = edited.borrow().as_ref().is_some_and(|editing| (editing.row, editing.column) == (row, column));
                if let CellKind::List(list) = &kind
                    && list.place != ListPlace::Below
                    && is_edited
                {
                    // The editor is a label without a text or a background, over the table's.
                    let background = crate::current_theme::table::background(cx.theme());
                    return Rc::new(move |_, _| div().size_full().bg(background).into_any_element());
                }
                if let CellKind::List(list) = &kind
                    && list.look != CellLook::Text
                {
                    let has_focus = state.has_focus || is_edited;
                    // `TableCellState.collectState`: a selection's color goes by the focus, unlike in the other cells.
                    let is_focused = of_table.get().is_some_and(|focus| crate::popup_window::has_focus(focus, window));
                    let background = state.selected.then(|| crate::current_theme::table::selection_background(cx.theme(), is_focused));
                    return list.cell(model.text(row, column), cell_height, state.foreground, background, has_focus);
                }
                if !matches!(kind, CellKind::CheckBox) {
                    let wrong = model.validate(row, column, &model.text(row, column));
                    let room = if wrong.is_some() { VALIDATION_ROOM } else { 0. };
                    let content = CellState { width: state.width - room, has_focus: state.has_focus && wrong.is_none(), ..state.clone() };
                    let cell = model.painter(row, column, &content, cell_height, cx).unwrap_or_else(|| {
                        framed_cell(cells::text_cell(model.text(row, column), cell_height, state.foreground), content.has_focus)
                    });
                    return match wrong {
                        Some((_, warning)) => framed_cell(cells::validated_cell(cell, warning, cell_height), state.has_focus),
                        None => cell,
                    };
                }
                if let Some(painter) = model.painter(row, column, &state, cell_height, cx) {
                    return painter;
                }
                let (checked, this, width, has_focus) = (model.is_checked(row, column), this.clone(), state.width, state.has_focus);
                Rc::new(move |_: &mut Window, cx: &mut App| {
                    let frame = has_focus.then(|| cells::box_focus_frame(cx));
                    let this = this.clone();
                    // `JTable.BooleanRenderer`, and an editor as large as the cell: a check box with its icon in the middle.
                    let icon = crate::icon(checkbox::icon_path(false, checked, true, false)).size(px(checkbox::ICON_SIZE));
                    let middle = |side: f32| px(((side - checkbox::ICON_SIZE) / 2.).floor());
                    div()
                        .id(("editable-table-box", row))
                        .relative()
                        .size_full()
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| this.toggle(row, column, cx)).ok();
                        })
                        .child(div().absolute().left(middle(width)).top(middle(cell_height)).child(icon))
                        .children(frame)
                        .into_any_element()
                })
            };
            let mut table = Table::new(columns, renderer, cx);
            focus.get_or_init(|| table.focus_handle(cx));
            table.set_look(look);
            // `TableExpandableItemsHandler`: neither the edited cell nor a check box expands.
            table.set_cell_width(move |row, column, window, cx| {
                let model = measured.borrow();
                let is_edited = |editing: &Editing| (editing.row, editing.column) == (row, column);
                if row >= model.row_count()
                    || matches!(model.kind(column), CellKind::CheckBox)
                    || measured_editing.borrow().as_ref().is_some_and(is_edited)
                {
                    return 0.;
                }
                let text = model.text(row, column);
                if let CellKind::List(list) = model.kind(column)
                    && list.look != CellLook::Text
                {
                    return list.preferred_width(&text, window, cx);
                }
                let room = if model.validate(row, column, &text).is_some() { VALIDATION_ROOM } else { 0. };
                if let Some(width) = model.width(row, column, window, cx) {
                    return width + room;
                }
                let theme = cx.theme();
                let font = crate::fonts::ui_font(&theme.ui_font_family);
                f32::from(java_string_width(&text, &font, theme.ui_font_size, window)) + 2. * CELL_INSET + room
            });
            table.set_cell_text(move |row, column, _| {
                let model = copied.borrow();
                match model.kind(column) {
                    CellKind::CheckBox => model.is_checked(row, column).to_string(),
                    _ => model.text(row, column),
                }
            });
            table.set_row_count(rows, cx);
            table
        });
        cx.subscribe(&table, |this, _, event: &TableEvent, cx| {
            // `JTable.columnMoved` and `columnMarginChanged`, and `removeEditor`, which hands the
            // editor's focus to the table.
            if matches!(event, TableEvent::ColumnsChanged) && this.editing.borrow().is_some() {
                let field = this.editing.borrow().as_ref().and_then(|editing| editing.editor.field(cx));
                this.stop(true, cx);
                let table = this.table.focus_handle(cx);
                cx.defer(move |cx| {
                    let Some(field) = field else { return };
                    cx.with_window(field.entity_id(), |window, cx| {
                        if field.read(cx).is_focused(window) {
                            window.focus(&table, cx);
                        }
                    });
                });
            }
            if let TableEvent::RowsExchanged(row, other) = *event {
                this.stop(true, cx);
                this.model.borrow_mut().exchange_rows(row, other);
            }
            if matches!(event, TableEvent::Sorted(_)) {
                // `sorterChanged`.
                this.stop(true, cx);
            }
            if let TableEvent::CellPressed(row, column, count, at) = *event {
                let this = cx.entity();
                cx.defer(move |cx| {
                    cx.with_window(this.entity_id(), |window, cx| {
                        this.update(cx, |this, cx| this.pressed(row, column, count, at, window, cx));
                    });
                });
            }
            cx.notify();
        })
        .detach();
        let this = cx.weak_entity();
        table.update(cx, |table, _| {
            let this = this.clone();
            table.set_start_editing(move |window, cx| _ = this.update(cx, |this, cx| this.start_editing(window, cx)));
        });
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if this.update(cx, |this, cx| this.key(event, window, cx)).unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        Self {
            model,
            table,
            row_height,
            columns: count,
            editing,
            edited: None,
            choose: None,
            is_searched: false,
            space_ticks: None,
            grid,
            enabled: true,
            tooltip: Default::default(),
            _keys: keys,
        }
    }

    /// The row height of a table with check boxes: that of `JTable.BooleanRenderer`, which is measured with the focus.
    pub fn box_row_height(cx: &App) -> f32 {
        Table::row_height(cx).max(checkbox::ICON_SIZE + 2. * cells::BOX_FOCUS_INSET)
    }

    /// The row height at which the cells are as tall as the fields that edit them (`ValidatingTableCellRendererWrapper.bindToEditorSize`).
    pub fn editor_row_height(cx: &App) -> f32 {
        Table::row_height(cx).max(cells::editor_height())
    }

    /// What a click on a link does in the message for what is wrong with a cell (`CellTooltipManager.withHyperlinkListener`).
    pub fn on_validation_link(&mut self, open: impl Fn(&SharedString, &mut Window, &mut App) + 'static) {
        self.tooltip = ValidationTooltip::default().on_link(open);
    }

    /// Shows the list of a cell that has one, whose choice comes back by [`Self::choose`].
    pub fn on_choose(&mut self, choose: impl Fn(usize, usize, Bounds<Pixels>, &mut Window, &mut App) + 'static) {
        self.choose = Some(Rc::new(choose));
    }

    /// Typing searches the rows' texts (`TableSpeedSearch`).
    pub fn set_search_text(&mut self, text: impl Fn(usize, &App) -> Option<String> + 'static, cx: &mut Context<Self>) {
        self.is_searched = true;
        self.table.update(cx, |table, _| table.set_search_text(text));
    }

    /// Several rows can be selected.
    pub fn set_multiple_selection(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, _| table.set_multiple_selection());
    }

    /// Space ticks the check boxes of all selected rows in `column`, or clears them if all are ticked, wherever the lead is.
    pub fn set_space_ticks(&mut self, column: usize) {
        self.space_ticks = Some(column);
    }

    /// What was chosen from the list of the cell being edited, which ends the editing.
    pub fn choose(&mut self, text: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        match self.editing.borrow_mut().as_mut().map(|editing| &mut editing.editor) {
            Some(CellEditor::Choice(choice)) => choice.text = text.into(),
            Some(CellEditor::List(_, chosen)) => *chosen = text.into(),
            _ => {}
        }
        self.stop(true, cx);
        // `removeEditor`.
        window.focus(&self.table.focus_handle(cx), cx);
    }

    /// Tells `edited` of each text a cell's editor has set.
    pub fn on_edited(&mut self, edited: impl Fn(usize, usize, &str, &mut App) + 'static) {
        self.edited = Some(Rc::new(edited));
    }

    /// Lets the rows be dragged to others' places, as a toolbar with Up and Down buttons does (`ToolbarDecorator.installDnD`).
    pub fn set_row_dragging(&mut self, cx: &mut Context<Self>) {
        self.table.update(cx, |table, _| table.set_row_dragging(|_, _, _| true));
    }

    pub fn table(&self) -> &Entity<Table> {
        &self.table
    }

    /// Another set of rows (`setItems`), none of them selected.
    pub fn rows_changed(&mut self, cx: &mut Context<Self>) {
        self.rows_changed_to(&[], cx);
    }

    /// Another set of rows, some of them selected.
    pub fn rows_changed_to(&mut self, selected: &[usize], cx: &mut Context<Self>) {
        self.stop(false, cx);
        let rows = self.model.borrow().row_count();
        self.table.update(cx, |table, cx| {
            table.set_row_count(rows, cx);
            table.select_rows(selected, cx);
        });
        cx.notify();
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.stop(true, cx);
        self.enabled = enabled;
        self.table.update(cx, |table, cx| table.set_enabled(enabled, cx));
        cx.notify();
    }

    fn is_edited(&self, column: usize) -> bool {
        !matches!(self.model.borrow().kind(column), CellKind::CheckBox)
    }

    /// A press starts to edit the cell (`setClickCountToStart(1)`), or goes to its box. A list may wait for a second click.
    fn pressed(&mut self, row: usize, column: usize, count: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let is_edited = self.editing.borrow().as_ref().is_some_and(|editing| (editing.row, editing.column) == (row, column));
        if is_edited || !self.enabled {
            return;
        }
        // `BasicTableUI.mouseDragged` selects nothing while a cell is edited.
        self.table.update(cx, |table, _| table.stop_selecting());
        self.stop(true, cx);
        let kind = self.model.borrow().kind(column);
        if self.is_edited(column)
            && self.model.borrow().is_editable(row, column)
            && !matches!(&kind, CellKind::List(list) if count < list.click_count)
            && !matches!(&kind, CellKind::Combo(combo) if count < combo.click_count)
        {
            self.edit(row, column, Some(at), window, cx);
        } else {
            window.focus(&self.table.focus_handle(cx), cx);
        }
    }

    fn toggle(&mut self, row: usize, column: usize, cx: &mut Context<Self>) {
        if !self.enabled || !self.model.borrow().is_editable(row, column) {
            return;
        }
        let checked = self.model.borrow().is_checked(row, column);
        self.model.borrow_mut().set_checked(row, column, !checked);
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// The Space of [`Self::set_space_ticks`]: nothing changes if one of the boxes can't.
    fn tick_selected(&mut self, column: usize, cx: &mut Context<Self>) {
        let selected = self.table.read(cx).selected_rows();
        let model = self.model.borrow();
        if !selected.iter().all(|row| model.is_editable(*row, column)) {
            return;
        }
        let are_ticked = selected.iter().all(|row| model.is_checked(*row, column));
        drop(model);
        let mut model = self.model.borrow_mut();
        selected.iter().for_each(|row| model.set_checked(*row, column, !are_ticked));
        drop(model);
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// `BasicTableUI.Actions.START_EDITING`: edits the selected cell, or keeps an editor's text and gives the focus back.
    fn start_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.table.focus_handle(cx);
        if !focus.is_focused(window) {
            self.stop(true, cx);
            return window.focus(&focus, cx);
        }
        let table = self.table.read(cx);
        let Some(lead) = table.selection().lead().filter(|_| !table.selection().is_empty()) else { return };
        let (row, column) = (table.row_at_place(lead), table.selected_column().unwrap_or_else(|| table.column_at_place(0)));
        if self.is_edited(column) {
            self.edit(row, column, None, window, cx);
        }
    }

    /// `editCellAt`.
    fn edit(&mut self, row: usize, column: usize, pressed: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        let (text, kind) = {
            let model = self.model.borrow();
            if row >= model.row_count() || !model.is_editable(row, column) {
                return;
            }
            (model.text(row, column), model.kind(column))
        };
        let text_field = |text: &str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(text, cx);
                field.claim_keys(&["up", "down"]);
                field
            })
        };
        let editor = match kind {
            CellKind::CheckBox => return,
            CellKind::List(list) => {
                let (cell, model) = (self.table.read(cx).cell_bounds(row, column, cx), self.model.clone());
                let list = OpenList::show(
                    &list,
                    &text,
                    |value| model.borrow().is_applicable(row, column, value),
                    cell,
                    Self::list_closed,
                    |this, cx| this.stop(false, cx),
                    |this| this.open_list(|list| list.window()),
                    window,
                    cx,
                );
                CellEditor::List(Some(list), text.clone().into())
            }
            CellKind::Path(what) => CellEditor::Path(text_field(&text, cx), what),
            CellKind::Choice => {
                let choose = self.choose.clone();
                let open = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                    if let Some(choose) = &choose {
                        choose(row, column, bounds, window, cx);
                    }
                };
                let opens = Rc::new(Cell::new(pressed.is_some()));
                let button_text = self.model.borrow().button_text(row, column).into();
                CellEditor::Choice(Choice { text: text.clone().into(), button_text, focus: cx.focus_handle(), opens, open: Rc::new(open) })
            }
            CellKind::Combo(CellCombo { items, is_editable, has_border, .. }) => {
                let width = self.table.read(cx).column_width(column) - self.grid;
                let area = size(width, self.row_height - self.grid);
                let this = cx.weak_entity();
                let chosen = move |window: &mut Window, cx: &mut App| _ = this.update(cx, |this, cx| this.combo_chosen(window, cx));
                CellEditor::Combo(cx.new(|cx| {
                    let mut combo = if is_editable { ComboBox::editable(items, &text, cx) } else { ComboBox::new(items, 0, cx) };
                    combo.set_cell_editor(area, has_border, &text, pressed, chosen);
                    combo.set_default_renderer();
                    combo
                }))
            }
            CellKind::Text => CellEditor::Text(text_field(&text, cx)),
        };
        if let Some(field) = editor.field(cx) {
            field.update(cx, |field, cx| {
                field.move_to_end(cx);
                if let Some(position) = pressed {
                    field.press_when_shown(position);
                }
            });
            TextField::focus(&field, window, cx);
        } else if let CellEditor::Choice(_) | CellEditor::Combo(_) = &editor
            && let Some(focus) = editor.focus_handle(cx)
        {
            window.focus(&focus, cx);
        }
        let focus_lost = editor.focus_handle(cx).map(|focus| {
            cx.on_blur(&focus, window, |this, window, cx| {
                // `MyCellEditorRemover`: another window's focus is a temporary loss.
                if window.is_window_active() {
                    this.stop(true, cx);
                }
            })
        });
        let wrong = Rc::new(RefCell::new(self.model.borrow().validate(row, column, &text)));
        // `isEditingStarted`.
        self.tooltip.close(cx);
        let tooltip = self.tooltip.with_same_links();
        self.editing.replace(Some(Editing { row, column, editor, wrong, before: text, tooltip, _focus_lost: focus_lost }));
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// `stopCellEditing`, or `cancelCellEditing`.
    pub fn stop(&mut self, commits: bool, cx: &mut Context<Self>) {
        let Some(mut editing) = self.editing.take() else { return };
        editing.tooltip.close(cx);
        if let CellEditor::List(list, _) = &mut editing.editor
            && let Some(list) = list.take()
        {
            list.close(cx);
        }
        if let CellEditor::Combo(combo) = &editing.editor {
            combo.update(cx, |combo, cx| combo.close_list(cx));
        }
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
        let Some(text) = editing.editor.text(cx).filter(|_| commits) else { return };
        let old = self.model.borrow().text(editing.row, editing.column);
        self.model.borrow_mut().set_text(editing.row, editing.column, text);
        if let Some(edited) = self.edited.clone() {
            edited(editing.row, editing.column, &old, cx);
        }
        self.table.update(cx, |table, cx| table.rows_updated(cx));
    }

    /// A value was taken from a combo box's list or by its keys (`DefaultCellEditor.EditorDelegate.actionPerformed`).
    fn combo_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.editing.borrow().as_ref().map(|editing| &editing.editor), Some(CellEditor::Combo(_))) {
            return;
        }
        self.stop(true, cx);
        // `removeEditor`.
        window.focus(&self.table.focus_handle(cx), cx);
    }

    /// What `read` tells of the open list of the cell that is edited.
    fn open_list<T>(&self, read: impl Fn(&OpenList) -> Option<T>) -> Option<T> {
        match &self.editing.borrow().as_ref()?.editor {
            CellEditor::List(list, _) => read(list.as_ref()?),
            _ => None,
        }
    }

    /// `ComboBoxTableRenderer.onClosed`, and its `ListStep.onChosen` before.
    fn list_closed(&mut self, list: gpui::EntityId, chosen: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_list(|open| Some(open.id())) != Some(list) {
            return;
        }
        match chosen {
            Some(text) => self.choose(text, window, cx),
            None => self.stop(false, cx),
        }
    }

    /// Shows what is wrong with the cell under the mouse (`CellTooltipManager.handleMouseEvent`).
    fn hovered(&mut self, cell: Option<(usize, usize)>, window: &Window, cx: &mut Context<Self>) {
        let is_edited = |editing: &Editing| Some((editing.row, editing.column)) == cell;
        let cell = cell.filter(|_| !self.editing.borrow().as_ref().is_some_and(is_edited));
        let wrong = cell.and_then(|(row, column)| {
            let model = self.model.borrow();
            let has_text = row < model.row_count() && !matches!(model.kind(column), CellKind::CheckBox | CellKind::List(_));
            let wrong = has_text.then(|| model.validate(row, column, &model.text(row, column))).flatten()?;
            Some((wrong, self.table.read(cx).cell_bounds(row, column, cx).origin))
        });
        self.tooltip.over_cell(wrong, CELL_INSET_Y, window, cx);
    }

    /// While a list is open: any press closes it (`cancelOnClickOutside`), and one on its cell does nothing else
    /// (`setPopupToggleComponent`).
    fn list_mouse(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        gpui::canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event(move |event: &gpui::MouseDownEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Capture {
                        return;
                    }
                    let is_toggle = |this: &Self, cx: &App| {
                        // One over the cell isn't toggled: the press opens it again.
                        if this.open_list(|list| Some(list.place)) != Some(ListPlace::Below) {
                            return false;
                        }
                        let editing = this.editing.borrow();
                        let modifiers = event.modifiers;
                        let is_plain = event.button == MouseButton::Left
                            && !(modifiers.shift || modifiers.control || modifiers.alt || modifiers.platform);
                        let cell = editing.as_ref().map(|editing| this.table.read(cx).cell_bounds(editing.row, editing.column, cx));
                        is_plain && cell.is_some_and(|cell| cell.contains(&event.position))
                    };
                    let is_taken = this.update(cx, |this, cx| {
                        let is_toggle = is_toggle(this, cx);
                        this.stop(false, cx);
                        is_toggle
                    });
                    if is_taken.unwrap_or(false) {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn select(&mut self, (row, column): (usize, usize), window: &mut Window, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.select(Some(row), cx);
            table.set_selected_column(Some(column));
        });
        window.focus(&self.table.focus_handle(cx), cx);
    }

    /// A key while the table or a cell's editor has the focus; whether it was taken.
    fn key(&mut self, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let is_table = self.table.focus_handle(cx).is_focused(window);
        let editing = self.editing.borrow().as_ref().map(|editing| (editing.row, editing.column));
        let editor = self.editing.borrow().as_ref().and_then(|editing| editing.editor.focus_handle(cx));
        let is_editor = editor.is_some_and(|focus| focus.is_focused(window));
        let (keystroke, rows) = (&event.keystroke, self.model.borrow().row_count());
        let modifiers = keystroke.modifiers;
        if !(is_table || is_editor) || !self.enabled || rows == 0 || modifiers.platform || modifiers.control || modifiers.alt {
            return false;
        }
        if self.open_list(|_| Some(())).is_some() {
            // The list has no focus, so the keys are the table's, but for Escape (`StackingPopupDispatcherImpl.dispatchKeyEvent`).
            let is_escape = keystroke.key == "escape";
            if is_escape || matches!(keystroke.key.as_str(), "up" | "down" | "left" | "right" | "home" | "end" | "tab" | "enter") {
                self.stop(!is_escape, cx);
            }
            return is_escape;
        }
        let combo = match self.editing.borrow().as_ref().map(|editing| &editing.editor) {
            Some(CellEditor::Combo(combo)) => Some((combo.read(cx).is_open(), combo.read(cx).editor().is_some())),
            _ => None,
        };
        let is_choice = combo.is_some_and(|(_, is_editable)| !is_editable);
        let is_combos = match (combo, keystroke.key.as_str()) {
            (None, _) | (_, "tab") => false,
            // A box without an editor has no use for them, so they are the table's.
            (Some((_, false)), "left" | "right") => false,
            // Enter on a closed one goes on to the dialog.
            (Some((is_open, is_editable)), "enter") => is_open || !is_editable,
            (Some((is_open, _)), "escape") => is_open,
            (Some((is_open, _)), key) => is_open || matches!(key, "up" | "down"),
        };
        if is_combos {
            return false;
        }
        // A table's own keys go from cell to cell.
        let is_step = matches!(keystroke.key.as_str(), "up" | "down" | "left" | "right" | "home" | "end" | "tab" | "enter");
        if is_table && is_step && editing.is_none() {
            return false;
        }
        let table = self.table.read(cx);
        let lead = table.selection().lead().filter(|_| !table.selection().is_empty());
        let selected = (table.row_at_place(lead.unwrap_or(0)), table.selected_column());
        // The row of the model, and its place from the top, by which the keys go.
        let (model_row, column) = editing.unwrap_or((selected.0, selected.1.unwrap_or_else(|| table.column_at_place(0))));
        let row = table.place_of_row(model_row);
        // The keys go through the columns as they are shown.
        let place = table.column_place(column);
        let next = match keystroke.key.as_str() {
            // The editor's: it ends (`JTextField.notifyAction`).
            "enter" if !modifiers.shift => (row, place),
            "enter" => cell_above(row, place, (rows, self.columns)),
            "tab" => cell_after(row, place, (rows, self.columns), if modifiers.shift { -1 } else { 1 }),
            "up" => (row.saturating_sub(1), place),
            "down" => ((row + 1).min(rows - 1), place),
            "left" if is_choice => (row, place.saturating_sub(1)),
            "right" if is_choice => (row, (place + 1).min(self.columns.saturating_sub(1))),
            "escape" if editing.is_some() => {
                self.stop(false, cx);
                window.focus(&self.table.focus_handle(cx), cx);
                return true;
            }
            "space" if is_table && self.space_ticks.is_some() => {
                self.space_ticks.into_iter().for_each(|column| self.tick_selected(column, cx));
                return true;
            }
            "backspace" | "delete" => return false,
            _ if self.is_searched => return false,
            _ => {
                let Some(typed) = keystroke.key_char.clone().filter(|_| is_table && selected.1.is_some()) else { return false };
                if self.is_edited(column) {
                    self.edit(model_row, column, None, window, cx);
                    let field = self.editing.borrow().as_ref().and_then(|editing| editing.editor.field(cx));
                    if let Some(field) = field {
                        field.update(cx, |field, cx| field.type_text(&typed, cx));
                    }
                } else if typed == " " {
                    self.toggle(model_row, column, cx);
                }
                return true;
            }
        };
        self.stop(true, cx);
        let next = (self.table.read(cx).row_at_place(next.0), self.table.read(cx).column_at_place(next.1));
        self.select(next, window, cx);
        true
    }

    /// The Add button: a new row, its first cell edited.
    pub fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(true, cx);
        self.model.borrow_mut().add_row();
        let rows = self.model.borrow().row_count();
        self.table.update(cx, |table, cx| table.set_row_count(rows, cx));
        let first = self.table.read(cx).column_at_place(0);
        self.select((rows.saturating_sub(1), first), window, cx);
        self.edit(rows.saturating_sub(1), first, None, window, cx);
    }

    /// The Remove button (`doRemoveSelectedItems`): the row after the removed one is selected, or the last.
    pub fn remove_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(true, cx);
        let table = self.table.read(cx);
        let (column, Some(place)) = (table.selected_column(), table.selection().min()) else { return };
        let mut selected: Vec<usize> = table.selection().rows().map(|place| table.row_at_place(place)).collect();
        selected.sort_unstable();
        for row in selected.into_iter().rev() {
            self.model.borrow_mut().remove_row(row);
        }
        let rows = self.model.borrow().row_count();
        self.table.update(cx, |table, cx| {
            table.set_row_count(rows, cx);
            let row = rows.checked_sub(1).map(|last| table.row_at_place(place.min(last)));
            table.select(row, cx);
            table.set_selected_column(column);
        });
        window.focus(&self.table.focus_handle(cx), cx);
        cx.notify();
    }

    /// The Edit button of a table whose first column has paths: edits the selected row's, and presses its button
    /// (`TextFieldWithBrowseButton`).
    pub fn browse_selected(&mut self, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.table.read(cx).selected() else { return };
        self.stop(true, cx);
        self.edit(row, column, None, window, cx);
        let editing = self.editing.borrow();
        if let Some(CellEditor::Path(field, what)) = editing.as_ref().map(|editing| &editing.editor) {
            browse(field, *what, None, MachinePath::new(""), window, cx, |_, _| {});
        }
    }

    /// The Up and Down buttons (`TableToolbarDecorator.MoveRunnable`): the selected rows each go `by` rows on, and a cell that is
    /// edited goes on being so.
    pub fn move_selected(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let edited = self.editing.borrow().as_ref().map(|editing| (editing.row, editing.column));
        self.stop(true, cx);
        let count = self.model.borrow().row_count();
        let to = |row: usize| row.checked_add_signed(by).filter(|to| *to < count);
        let mut rows = self.table.read(cx).selected_rows();
        rows.sort_unstable();
        if by > 0 {
            rows.reverse();
        }
        let Some(moved) = rows.iter().map(|&row| to(row)).collect::<Option<Vec<_>>>().filter(|moved| !moved.is_empty()) else { return };
        for (row, to) in rows.into_iter().zip(&moved) {
            self.model.borrow_mut().exchange_rows(row, *to);
        }
        self.table.update(cx, |table, cx| table.select_rows(&moved, cx));
        window.focus(&self.table.focus_handle(cx), cx);
        if let Some((row, column)) = edited.and_then(|(row, column)| Some((to(row)?, column))) {
            self.edit(row, column, None, window, cx);
        }
        cx.notify();
    }
}

/// A cell's editor, which keeps the presses on it from the table, whose focus handle is `table`. `wrong` is wrong with what it has.
fn render_editor(
    editing: &Editing,
    wrong: Option<Wrong>,
    area: gpui::Size<f32>,
    table: Option<&FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let outline = wrong.as_ref().map(|(_, warning)| if *warning { Outline::Warning } else { Outline::Error });
    let icon = wrong.as_ref().map(|(_, warning)| Extension { icon: Some(cells::validation_icon(*warning).into()), ..Extension::plain() });
    let content = match &editing.editor {
        CellEditor::List(..) => div().into_any_element(),
        CellEditor::Combo(combo) => {
            combo.update(cx, |combo, _| combo.set_cell_outline(outline));
            combo.clone().into_any_element()
        }
        CellEditor::Text(field) => render_field(field, icon.into_iter().collect(), outline, area, window, cx),
        CellEditor::Path(field, what) => {
            let (chosen, what) = (field.clone(), *what);
            let choose = move |window: &mut Window, cx: &mut App| browse(&chosen, what, None, MachinePath::new(""), window, cx, |_, _| {});
            let button = crate::browse_field::button(Some(choose.clone()), cx);
            let field = render_field(field, std::iter::once(button).chain(icon).collect(), outline, area, window, cx);
            div()
                .capture_key_down(move |event, window, cx| {
                    if crate::browse_field::is_shortcut(event) {
                        choose(window, cx);
                        cx.stop_propagation();
                    }
                })
                .child(field)
                .into_any_element()
        }
        CellEditor::Choice(choice) => {
            let has_focus = |focus: &FocusHandle| crate::popup_window::has_focus(focus, window);
            let is_focused = has_focus(&choice.focus) || table.is_some_and(has_focus);
            let open = choice.open.clone();
            let button = ComboBoxButton::new("editable-table-choice", None, choice.button_text.clone(), move |bounds, window, cx| {
                open(bounds, window, cx)
            });
            let area = size(area.width - 2. * PANEL_INSET, area.height);
            div()
                .size_full()
                .px(px(PANEL_INSET))
                // The button's room lies on the row's selection (`createActionPanel`).
                .bg(crate::current_theme::table::selection_background(cx.theme(), is_focused))
                .child(button.in_cell(area, choice.focus.clone(), choice.opens.clone()))
                .into_any_element()
        }
    };
    let watched = editing.editor.focus_handle(cx).zip(editing.editor.text(cx)).filter(|_| !matches!(editing.editor, CellEditor::Choice(_)));
    let tooltip = watched.map(|(focus, text)| editing.tooltip.over(wrong, focus, &text, EDITOR_BORDER));
    let editor = div().relative().size_full().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    editor.child(content).children(tooltip).into_any_element()
}

/// A text field in a cell `area` large, with buttons and icons after the text or without, outlined for what is wrong with it.
fn render_field(
    field: &Entity<TextField>,
    extensions: Vec<Extension>,
    outline: Option<Outline>,
    area: gpui::Size<f32>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let ring = outline_ring(outline, field.read(cx).has_focus(window), cx);
    let style = field_style(cx);
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    // `FieldView.adjustAllocation`: the line in the middle of the field less its border, half a pixel up.
    let line = EDITOR_BORDER as i32 + (area.height as i32 - 2 * EDITOR_BORDER as i32 - metrics.height) / 2;
    field.update(cx, |field, _| {
        field.set_style(style);
        field.set_baseline(Some(line + metrics.ascent));
    });
    let border = ring.map(|color| div().absolute().inset_0().border(px(EDITOR_BORDER)).border_color(color));
    let layout = field_extensions::layout_in(area.width, area.height, (EDITOR_BORDER_ROOM, EDITOR_BORDER), EDITOR_MARGINS, &extensions);
    let right = if extensions.is_empty() { EDITOR_INSET } else { layout.text_right };
    let id = gpui::ElementId::from(("editable-table-extension", field.entity_id()));
    let holders = extensions.iter().zip(&layout.holders).enumerate();
    let holders = holders.filter_map(|(index, (extension, holder))| {
        field_extensions::render_holder(gpui::ElementId::from((id.clone(), index.to_string())), extension, *holder)
    });
    let text = div().absolute().left(px(EDITOR_INSET)).top_0().w(px((area.width - EDITOR_INSET - right).max(0.))).h(px(area.height));
    div()
        .relative()
        .w(px(area.width))
        .h(px(area.height))
        .bg(cx.theme().color_or("TextField.background", 0x191A1C))
        .children(border)
        .child(text.child(field.clone()))
        .children(holders)
        .into_any_element()
}

impl Focusable for EditableTable {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
    }
}

impl Render for EditableTable {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.open_list(|_| Some(())).is_some().then(|| self.list_mouse(cx));
        div()
            .id("editable-table")
            .size_full()
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                let cell = this.table.read(cx).cell_at(event.position, cx);
                this.hovered(cell, window, cx);
            }))
            .on_hover(cx.listener(|this, is_over: &bool, window, cx| {
                if !is_over {
                    this.hovered(None, window, cx);
                }
            }))
            .child(self.table.clone())
            .children(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, point};

    struct Names([[String; 2]; 2]);

    impl EditableModel for Names {
        fn row_count(&self) -> usize {
            2
        }

        fn kind(&self, _: usize) -> CellKind {
            CellKind::Text
        }

        fn text(&self, row: usize, column: usize) -> String {
            self.0[row][column].clone()
        }

        fn set_text(&mut self, row: usize, column: usize, text: String) {
            self.0[row][column] = text;
        }
    }

    /// F2 edits the selected cell, and ends the editing. The keymap's action only does the first.
    #[gpui::test]
    fn f2_starts_and_ends_editing(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::table::bind_keys(cx);
        });
        let model = Rc::new(RefCell::new(Names([["a", "b"], ["c", "d"]].map(|row| row.map(str::to_owned)))));
        let shown = model.clone();
        let (editable, mut cx) = cx.add_window_view(|_, cx| {
            EditableTable::new(["First", "Second"].map(|name| TableColumn::new(name, 100.)).to_vec(), shown, 25., cx)
        });
        let cx = &mut cx;
        cx.simulate_resize(size(px(200.), px(200.)));
        let edited = |cx: &gpui::VisualTestContext| {
            editable.read_with(cx, |editable, _| editable.editing.borrow().as_ref().map(|editing| (editing.row, editing.column)))
        };
        let has_focus =
            |cx: &mut gpui::VisualTestContext| cx.update(|window, cx| editable.read(cx).table.focus_handle(cx).is_focused(window));
        cx.update(|window, cx| window.focus(&editable.read(cx).table.focus_handle(cx), cx));
        cx.run_until_parked_with_frame();
        cx.simulate_keystrokes("f2");
        assert_eq!(edited(cx), None, "no cell is selected");
        cx.simulate_keystrokes("down down right f2");
        cx.run_until_parked_with_frame();
        assert_eq!(edited(cx), Some((1, 1)));
        assert!(!has_focus(cx));
        editable.update(cx, |editable, cx| {
            let field = editable.editing.borrow().as_ref().and_then(|editing| editing.editor.field(cx)).expect("a field");
            field.update(cx, |field, cx| field.set_text("changed", cx));
        });
        cx.dispatch_action(crate::PerformAction { id: "Table-startEditing".into() });
        assert_eq!(edited(cx), Some((1, 1)), "the editor has the focus");
        cx.simulate_keystrokes("f2");
        cx.run_until_parked_with_frame();
        assert_eq!((edited(cx), has_focus(cx)), (None, true));
        assert_eq!(model.borrow().0[1][1], "changed");
        cx.dispatch_action(crate::PerformAction { id: "Table-startEditing".into() });
        cx.run_until_parked_with_frame();
        assert_eq!(edited(cx), Some((1, 1)));
    }

    #[gpui::test]
    fn moving_a_column_ends_the_editing(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::table::bind_keys(cx);
        });
        let model = Rc::new(RefCell::new(Names([["a", "b"], ["c", "d"]].map(|row| row.map(str::to_owned)))));
        let shown = model.clone();
        let (editable, mut cx) = cx.add_window_view(|_, cx| {
            EditableTable::new(["First", "Second"].map(|name| TableColumn::new(name, 100.)).to_vec(), shown, 25., cx)
        });
        let cx = &mut cx;
        cx.simulate_resize(size(px(200.), px(200.)));
        let state = |cx: &gpui::VisualTestContext| {
            editable.read_with(cx, |editable, cx| {
                let table = editable.table.read(cx);
                (editable.editing.borrow().is_some(), table.selected(), table.selected_column())
            })
        };
        // The second cell of the first row.
        cx.simulate_click(point(px(150.), px(35.)), Modifiers::none());
        assert_eq!(state(cx), (true, Some(0), Some(1)));
        editable.update(cx, |editable, cx| {
            let field = editable.editing.borrow().as_ref().and_then(|editing| editing.editor.field(cx)).expect("a field");
            field.update(cx, |field, cx| field.set_text("changed", cx));
        });
        let header = |x: f32| point(px(x), px(10.));
        cx.simulate_mouse_down(header(150.), MouseButton::Left, Modifiers::none());
        assert!(state(cx).0, "a press alone leaves it");
        cx.simulate_mouse_move(header(90.), MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(header(90.), MouseButton::Left, Modifiers::none());
        assert_eq!(state(cx), (false, Some(0), Some(1)));
        assert_eq!(model.borrow().0[0], ["a", "changed"]);
        // The table has the focus, and the second column is the first now: Right goes on to the
        // other one.
        cx.simulate_keystrokes("right");
        assert_eq!(state(cx), (false, Some(0), Some(0)));
        cx.simulate_keystrokes("home");
        assert_eq!(state(cx), (false, Some(0), Some(1)));
        // A moved column takes the lead.
        cx.simulate_mouse_down(header(150.), MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(header(90.), MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(header(90.), MouseButton::Left, Modifiers::none());
        assert_eq!(state(cx), (false, Some(0), Some(0)));
    }

    #[gpui::test]
    fn keys_in_a_sorted_table(cx: &mut TestAppContext) {
        struct Words(Vec<&'static str>);
        impl EditableModel for Words {
            fn row_count(&self) -> usize {
                self.0.len()
            }
            fn kind(&self, _: usize) -> CellKind {
                CellKind::Text
            }
            fn text(&self, row: usize, _: usize) -> String {
                self.0[row].to_owned()
            }
            fn set_text(&mut self, _: usize, _: usize, _: String) {}
            fn remove_row(&mut self, row: usize) {
                self.0.remove(row);
            }
        }
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::table::bind_keys(cx);
        });
        let model = Rc::new(RefCell::new(Words(vec!["dog", "ape", "doe", "cat", "ant"])));
        let (shown, sorted, searched) = (model.clone(), model.clone(), model.clone());
        let (editable, mut cx) = cx.add_window_view(|_, cx| {
            let mut editable = EditableTable::new(vec![TableColumn::new("Word", 100.)], shown, 25., cx);
            editable.set_multiple_selection(cx);
            editable.set_search_text(move |row, _| searched.borrow().0.get(row).map(|&word| word.to_owned()), cx);
            let compare = move |_: usize, row: usize, other: usize, _: &App| sorted.borrow().0[row].cmp(sorted.borrow().0[other]);
            let sorting = crate::table_sorting::Sorting::new(|_| true, compare).by(0, false);
            editable.table().clone().update(cx, |table, cx| table.set_sorting(Some(sorting), cx));
            editable
        });
        let cx = &mut cx;
        cx.simulate_resize(size(px(200.), px(300.)));
        cx.update(|window, cx| window.focus(&editable.focus_handle(cx), cx));
        // The selected words from the top: they are shown as ant, ape, cat, doe, dog.
        let selected = |cx: &mut gpui::VisualTestContext| -> Vec<&'static str> {
            editable.read_with(cx, |editable, cx| {
                let table = editable.table.read(cx);
                table.selection().rows().map(|place| model.borrow().0[table.row_at_place(place)]).collect()
            })
        };
        cx.simulate_keystrokes("down");
        assert_eq!(selected(cx), ["ant"]);
        cx.simulate_keystrokes("down shift-down");
        assert_eq!(selected(cx), ["ape", "cat"]);
        cx.simulate_keystrokes("down");
        assert_eq!(selected(cx), ["doe"]);
        // While searching, the arrows go through the words that match, round and round.
        cx.simulate_keystrokes("home");
        cx.simulate_input("a");
        cx.simulate_keystrokes("down");
        assert_eq!(selected(cx), ["ape"]);
        cx.simulate_keystrokes("down");
        assert_eq!(selected(cx), ["cat"]);
        cx.simulate_keystrokes("right down");
        assert_eq!(selected(cx), ["doe"]);
        cx.simulate_keystrokes("shift-up");
        cx.update(|window, cx| editable.update(cx, |editable, cx| editable.remove_selected(window, cx)));
        assert_eq!((selected(cx), model.borrow().0.clone()), (vec!["dog"], vec!["dog", "ape", "ant"]));
    }

    /// The words after the selected ones, in brackets, were moved up (`-`) or down (`+`).
    #[gpui::test]
    fn selected_rows_move_together(cx: &mut TestAppContext) {
        struct Words(Vec<&'static str>);
        impl EditableModel for Words {
            fn row_count(&self) -> usize {
                self.0.len()
            }
            fn kind(&self, _: usize) -> CellKind {
                CellKind::Text
            }
            fn text(&self, row: usize, _: usize) -> String {
                self.0[row].to_owned()
            }
            fn set_text(&mut self, _: usize, _: usize, _: String) {}
            fn exchange_rows(&mut self, row: usize, other: usize) {
                self.0.swap(row, other);
            }
        }
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        for (selected, moves, expected) in [
            (&[1, 2][..], "+", "a d [b] [c] e"),
            (&[1, 2], "-", "[b] [c] a d e"),
            (&[1, 3], "+", "a c [b] e [d]"),
            (&[1, 3], "+-", "a [b] c [d] e"),
            // At an end none moves.
            (&[0, 2], "-", "[a] b [c] d e"),
            (&[2, 4], "+", "a b [c] d [e]"),
        ] {
            let model = Rc::new(RefCell::new(Words(vec!["a", "b", "c", "d", "e"])));
            let shown = model.clone();
            let (editable, mut cx) = cx.add_window_view(|_, cx| {
                let mut editable = EditableTable::new(vec![TableColumn::new("Word", 100.)], shown, 25., cx);
                editable.set_multiple_selection(cx);
                editable
            });
            cx.update(|window, cx| {
                editable.update(cx, |editable, cx| {
                    editable.table.update(cx, |table, cx| table.select_rows(selected, cx));
                    moves.chars().for_each(|to| editable.move_selected(if to == '+' { 1 } else { -1 }, window, cx));
                });
            });
            let selection = editable.read_with(&cx, |editable, cx| editable.table.read(cx).selected_rows());
            let words = model.borrow().0.clone().into_iter().enumerate();
            let words = words.map(|(row, word)| if selection.contains(&row) { format!("[{word}]") } else { word.to_owned() });
            assert_eq!(words.collect::<Vec<_>>().join(" "), expected, "{selected:?} {moves}");
        }
    }

    #[test]
    fn the_selection_goes_round() {
        assert_eq!(cell_after(0, 3, (2, 4), 1), (1, 0));
        assert_eq!(cell_after(1, 3, (2, 4), 1), (0, 0));
        assert_eq!(cell_after(0, 0, (2, 4), -1), (1, 3));
        assert_eq!(cell_above(1, 1, (2, 4)), (0, 1));
        assert_eq!(cell_above(0, 1, (2, 4)), (1, 0));
        assert_eq!(cell_above(0, 0, (2, 4)), (1, 3));
    }
}
