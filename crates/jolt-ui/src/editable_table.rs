// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/table/JBTable.java
// - platform/platform-api/src/com/intellij/ui/table/TableView.java
// - platform/platform-api/src/com/intellij/ui/TableToolbarDecorator.java
// - platform/platform-api/src/com/intellij/util/ui/ComboBoxCellEditor.java
// - platform/util/ui/src/com/intellij/ui/TableUtil.java

//! A table whose cells are edited in place, in a text field or a combo box, or are check boxes.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeystrokeEvent,
    MouseButton, ParentElement as _, Pixels, Point, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px, size,
};

use crate::combo_box::ComboBox;
use crate::form::{field_style, outline_ring};
use crate::table::{CELL_INSET, CellState, Table, TableColumn, TableEvent, TableLook};
use crate::text_field::TextField;
use crate::text_metrics::{clip_string, java_string_width};
use crate::tree::CellPainter;
use crate::{ActiveTheme as _, FontMetrics, checkbox};

/// A text field's margin and border at its sides in a cell (`DarculaTextFieldUI.getDefaultMargins`, `DarculaTextBorder`).
const EDITOR_INSET: f32 = 3. + 3.;
/// `CellEditor.border.width`.
const EDITOR_BORDER: f32 = 2.;
/// The grid's line after each cell.
pub const GRID: f32 = 1.;

/// What a column's cells are.
pub enum CellKind {
    Text,
    /// A text chosen or typed in a combo box.
    Combo(Vec<SharedString>),
    CheckBox,
}

/// The rows of an [`EditableTable`] (`EditableModel`).
pub trait EditableModel {
    fn row_count(&self) -> usize;
    fn kind(&self, column: usize) -> CellKind;
    /// `getValueAt` and `setValueAt` of a text.
    fn text(&self, row: usize, column: usize) -> String;
    fn set_text(&mut self, row: usize, column: usize, text: String);
    /// The same of a check box.
    fn is_checked(&self, _row: usize, _column: usize) -> bool {
        false
    }
    fn set_checked(&mut self, _row: usize, _column: usize, _checked: bool) {}
    fn add_row(&mut self) {}
    fn remove_row(&mut self, _row: usize) {}
    fn exchange_rows(&mut self, _row: usize, _other: usize) {}
}

/// What edits a cell.
enum CellEditor {
    Text(Entity<TextField>),
    Combo(Entity<ComboBox>),
}

impl CellEditor {
    fn field(&self, cx: &App) -> Option<Entity<TextField>> {
        match self {
            Self::Text(field) => Some(field.clone()),
            Self::Combo(combo) => combo.read(cx).editor().cloned(),
        }
    }
}

struct Editing {
    row: usize,
    column: usize,
    editor: CellEditor,
    /// `terminateEditOnFocusLost`.
    _focus_lost: Option<Subscription>,
}

/// Told of a cell's new text, given its row, its column and the text it had.
type Edited = Rc<dyn Fn(usize, usize, &str, &mut App)>;

pub struct EditableTable {
    model: Rc<RefCell<dyn EditableModel>>,
    table: Entity<Table>,
    row_height: f32,
    columns: usize,
    editing: Rc<RefCell<Option<Editing>>>,
    edited: Option<Edited>,
    enabled: bool,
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

/// `DefaultTableCellRenderer`'s label.
fn text_cell(text: String, height: f32, color: gpui::Hsla, has_focus: bool) -> CellPainter {
    Rc::new(move |_, cx| {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let baseline = metrics.label_baseline(0, height as i32);
        let (text, size) = (text.clone(), theme.ui_font_size);
        let border =
            has_focus.then(|| div().absolute().inset_0().border_1().border_color(crate::current_theme::table::focused_cell_border(theme)));
        let label = crate::size_aware(move |area, window: &mut Window, cx: &mut App| {
            let shown = clip_string(&text, f32::from(area.width) - 2. * CELL_INSET, &font, size, window);
            crate::form::text_at(shown, CELL_INSET, baseline, size, color, cx).into_any_element()
        });
        div().relative().size_full().children(border).child(label).into_any_element()
    })
}

impl EditableTable {
    /// A table of `columns` over the rows of `model`, each `row_height` high with the grid's line.
    pub fn new(columns: Vec<TableColumn>, model: Rc<RefCell<dyn EditableModel>>, row_height: f32, cx: &mut Context<Self>) -> Self {
        let (count, rows, this) = (columns.len(), model.borrow().row_count(), cx.weak_entity());
        let editing: Rc<RefCell<Option<Editing>>> = Default::default();
        let (shown, edited) = (model.clone(), editing.clone());
        let (measured, measured_editing) = (model.clone(), editing.clone());
        let copied = model.clone();
        let cell_height = row_height - GRID;
        let table = cx.new(|cx| {
            let renderer = move |row: usize, column: usize, state: CellState, window: &mut Window, cx: &mut App| {
                let model = shown.borrow();
                if row >= model.row_count() {
                    return crate::tree::paint_nothing();
                }
                if let Some(editing) = edited.borrow().as_ref().filter(|editing| (editing.row, editing.column) == (row, column)) {
                    let area = size(state.width, cell_height);
                    return crate::tree::paint_once(render_editor(&editing.editor, area, window, cx));
                }
                if !matches!(model.kind(column), CellKind::CheckBox) {
                    return text_cell(model.text(row, column), cell_height, state.foreground, state.has_focus);
                }
                let (checked, this, width) = (model.is_checked(row, column), this.clone(), state.width);
                Rc::new(move |_: &mut Window, _: &mut App| {
                    let this = this.clone();
                    // `BooleanTableCellRenderer`, and an editor as large as the cell: a check box without a
                    // border, its icon in the middle.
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
                        .into_any_element()
                })
            };
            let mut table = Table::new(columns, renderer, cx);
            // `DefaultTableCellRenderer` paints the selection the same without the focus.
            table.set_look(TableLook { row_height: Some(row_height), grid: true, selection_focused: true, ..Default::default() });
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
                let theme = cx.theme();
                let font = crate::fonts::ui_font(&theme.ui_font_family);
                f32::from(java_string_width(&model.text(row, column), &font, theme.ui_font_size, window)) + 2. * CELL_INSET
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
            if let TableEvent::CellPressed(row, column) = *event {
                let this = cx.entity();
                cx.defer(move |cx| {
                    cx.with_window(this.entity_id(), |window, cx| {
                        this.update(cx, |this, cx| this.pressed(row, column, window, cx));
                    });
                });
            }
            cx.notify();
        })
        .detach();
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if this.update(cx, |this, cx| this.key(event, window, cx)).unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        Self { model, table, row_height, columns: count, editing, edited: None, enabled: true, _keys: keys }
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
        self.stop(false, cx);
        let rows = self.model.borrow().row_count();
        self.table.update(cx, |table, cx| {
            table.set_row_count(rows, cx);
            table.select(None, cx);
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

    /// A press starts to edit the cell (`setClickCountToStart(1)`), or goes to its box.
    fn pressed(&mut self, row: usize, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let is_edited = self.editing.borrow().as_ref().is_some_and(|editing| (editing.row, editing.column) == (row, column));
        if is_edited || !self.enabled {
            return;
        }
        // `BasicTableUI.mouseDragged` selects nothing while a cell is edited.
        self.table.update(cx, |table, _| table.stop_selecting());
        self.stop(true, cx);
        if self.is_edited(column) {
            self.edit(row, column, Some(window.mouse_position()), window, cx);
        } else {
            window.focus(&self.table.focus_handle(cx), cx);
        }
    }

    fn toggle(&mut self, row: usize, column: usize, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        let checked = self.model.borrow().is_checked(row, column);
        self.model.borrow_mut().set_checked(row, column, !checked);
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// `editCellAt`.
    fn edit(&mut self, row: usize, column: usize, pressed: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        let (text, kind) = {
            let model = self.model.borrow();
            if row >= model.row_count() {
                return;
            }
            (model.text(row, column), model.kind(column))
        };
        let editor = match kind {
            CellKind::CheckBox => return,
            CellKind::Combo(items) => {
                let width = self.table.read(cx).column_width(column) - GRID;
                let area = size(width, self.row_height - GRID);
                CellEditor::Combo(cx.new(|cx| {
                    let mut combo = ComboBox::editable(items, &text, cx);
                    combo.set_cell_editor(area);
                    combo.set_default_renderer();
                    combo
                }))
            }
            CellKind::Text => CellEditor::Text(cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(&text, cx);
                field.claim_keys(&["up", "down"]);
                field
            })),
        };
        let mut focus_lost = None;
        if let Some(field) = editor.field(cx) {
            field.update(cx, |field, cx| {
                field.move_to_end(cx);
                if let Some(position) = pressed {
                    field.press_when_shown(position);
                }
            });
            TextField::focus(&field, window, cx);
            focus_lost = Some(cx.on_blur(&field.focus_handle(cx), window, |this, window, cx| {
                // Another window's focus is a temporary loss.
                if window.is_window_active() {
                    this.stop(true, cx);
                }
            }));
        }
        self.editing.replace(Some(Editing { row, column, editor, _focus_lost: focus_lost }));
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// `stopCellEditing`, or `cancelCellEditing`.
    pub fn stop(&mut self, commits: bool, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else { return };
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
        let Some(field) = editing.editor.field(cx).filter(|_| commits) else { return };
        let text = field.read(cx).text().to_owned();
        let old = self.model.borrow().text(editing.row, editing.column);
        self.model.borrow_mut().set_text(editing.row, editing.column, text);
        if let Some(edited) = self.edited.clone() {
            edited(editing.row, editing.column, &old, cx);
        }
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
        let field = self.editing.borrow().as_ref().and_then(|editing| editing.editor.field(cx));
        let is_editor = field.is_some_and(|field| field.read(cx).is_focused(window));
        let (keystroke, rows) = (&event.keystroke, self.model.borrow().row_count());
        let modifiers = keystroke.modifiers;
        if !(is_table || is_editor) || !self.enabled || rows == 0 || modifiers.platform || modifiers.control || modifiers.alt {
            return false;
        }
        if let Some(CellEditor::Combo(combo)) = self.editing.borrow().as_ref().map(|editing| &editing.editor)
            && (combo.read(cx).is_open() || matches!(keystroke.key.as_str(), "up" | "down"))
        {
            return false;
        }
        let selected = (self.table.read(cx).selected().unwrap_or(0), self.table.read(cx).selected_column());
        let (row, column) = editing.unwrap_or((selected.0, selected.1.unwrap_or_else(|| self.table.read(cx).column_at_place(0))));
        let last = self.columns - 1;
        // The keys go through the columns as they are shown.
        let place = self.table.read(cx).column_place(column);
        let next = match keystroke.key.as_str() {
            // The editor's: it ends (`JTextField.notifyAction`). A table leaves the key to the dialog.
            "enter" if editing.is_some() && !modifiers.shift => (row, place),
            "enter" if modifiers.shift => cell_above(row, place, (rows, self.columns)),
            "tab" => cell_after(row, place, (rows, self.columns), if modifiers.shift { -1 } else { 1 }),
            "up" => (row.saturating_sub(1), place),
            "down" => ((row + 1).min(rows - 1), place),
            "left" if is_table => (row, place.saturating_sub(1)),
            "right" if is_table => (row, (place + 1).min(last)),
            "home" if is_table => (row, 0),
            "end" if is_table => (row, last),
            "escape" if editing.is_some() => {
                self.stop(false, cx);
                window.focus(&self.table.focus_handle(cx), cx);
                return true;
            }
            "f2" if is_table && self.is_edited(column) => {
                self.edit(row, column, None, window, cx);
                return true;
            }
            "backspace" | "delete" | "enter" => return false,
            _ => {
                let Some(typed) = keystroke.key_char.clone().filter(|_| is_table && selected.1.is_some()) else { return false };
                if self.is_edited(column) {
                    self.edit(row, column, None, window, cx);
                    let field = self.editing.borrow().as_ref().and_then(|editing| editing.editor.field(cx));
                    if let Some(field) = field {
                        field.update(cx, |field, cx| field.type_text(&typed, cx));
                    }
                } else if typed == " " {
                    self.toggle(row, column, cx);
                }
                return true;
            }
        };
        self.stop(true, cx);
        let next = (next.0, self.table.read(cx).column_at_place(next.1));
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
        let (selected, column) = (self.table.read(cx).selected(), self.table.read(cx).selected_column());
        let Some(row) = selected else { return };
        self.model.borrow_mut().remove_row(row);
        let rows = self.model.borrow().row_count();
        self.table.update(cx, |table, cx| {
            table.set_row_count(rows, cx);
            table.select(rows.checked_sub(1).map(|last| row.min(last)), cx);
            table.set_selected_column(column);
        });
        window.focus(&self.table.focus_handle(cx), cx);
        cx.notify();
    }

    /// The Up and Down buttons: the row goes `by` rows on, and its cell goes on being edited.
    pub fn move_selected(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let edited = self.editing.borrow().as_ref().map(|editing| editing.column);
        self.stop(true, cx);
        let Some(row) = self.table.read(cx).selected() else { return };
        let Some(other) = row.checked_add_signed(by).filter(|other| *other < self.model.borrow().row_count()) else { return };
        self.model.borrow_mut().exchange_rows(row, other);
        self.table.update(cx, |table, cx| table.select(Some(other), cx));
        window.focus(&self.table.focus_handle(cx), cx);
        if let Some(column) = edited {
            self.edit(other, column, None, window, cx);
        }
        cx.notify();
    }
}

/// A cell's editor, which keeps the presses on it from the table.
fn render_editor(editor: &CellEditor, area: gpui::Size<f32>, window: &mut Window, cx: &mut App) -> AnyElement {
    let content = match editor {
        CellEditor::Combo(combo) => combo.clone().into_any_element(),
        CellEditor::Text(field) => render_field(field, area, window, cx),
    };
    div().size_full().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(content).into_any_element()
}

fn render_field(field: &Entity<TextField>, area: gpui::Size<f32>, window: &mut Window, cx: &mut App) -> AnyElement {
    let ring = outline_ring(None, field.read(cx).has_focus(window), cx);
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
    let text = div().absolute().left(px(EDITOR_INSET)).top_0().w(px(area.width - 2. * EDITOR_INSET)).h(px(area.height));
    div()
        .relative()
        .w(px(area.width))
        .h(px(area.height))
        .bg(cx.theme().color_or("TextField.background", 0x191A1C))
        .children(border)
        .child(text.child(field.clone()))
        .into_any_element()
}

impl Focusable for EditableTable {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
    }
}

impl Render for EditableTable {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.table.clone()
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
