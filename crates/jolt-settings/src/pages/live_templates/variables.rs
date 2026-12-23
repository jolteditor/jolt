// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/EditVariableDialog.java
// - platform/platform-api/src/com/intellij/util/ui/ComboBoxCellEditor.java

//! "Edit Template Variables": the variables of a template, their order, what each starts with and whether it is stopped at.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable, InteractiveElement as _, IntoElement, KeystrokeEvent, MouseButton,
    ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement as _, Styled, Subscription, Window, div, px, size,
};
use jolt_editor::live_templates::{TemplateVariable, is_variable_name, macro_names};
use jolt_ui::checkbox;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::form::{field_style, outline_ring};
use jolt_ui::table::{CELL_INSET, Table, TableColumn, TableEvent, TableLook};
use jolt_ui::text_field::TextField;
use jolt_ui::text_metrics::clip_string;
use jolt_ui::toolbar_decorator::{DecoratorButton, ToolbarDecorator};
use jolt_ui::{ActiveTheme, FontMetrics};

use crate::text::message;

const BUNDLE: &str = "messages.CodeInsightBundle";
const COLUMNS: [(&str, f32); 4] = [("name", 100.), ("expression", 300.), ("default.value", 100.), ("skip.if.defined", 100.)];
const NAME: usize = 0;
const EXPRESSION: usize = 1;
const SKIP: usize = 3;
/// `setPreferredScrollableViewportSize(JBUI.size(600, -1))` and `setVisibleRowCount(8)`.
const VIEWPORT_WIDTH: f32 = 600.;
const VISIBLE_ROWS: usize = 8;
/// A row is as tall as its check box, whose cell's border has two pixels above and below.
const ROW_HEIGHT: f32 = checkbox::ICON_SIZE + 4.;
/// A text field's margin and border at its sides in a cell (`DarculaTextFieldUI.getDefaultMargins`, `DarculaTextBorder`).
const EDITOR_INSET: f32 = 3. + 3.;
/// `CellEditor.border.width`.
const EDITOR_BORDER: f32 = 2.;
/// The grid's line after each cell.
const GRID: f32 = 1.;

type Renamed = Rc<dyn Fn(&str, &str, &mut App)>;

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
}

struct VariablesDialog {
    variables: Rc<RefCell<Vec<TemplateVariable>>>,
    table: Entity<Table>,
    macros: Vec<SharedString>,
    editing: Rc<RefCell<Option<Editing>>>,
    renamed: Renamed,
    _keys: Subscription,
}

fn value(variable: &TemplateVariable, column: usize) -> &str {
    match column {
        NAME => &variable.name,
        EXPRESSION => &variable.expression,
        _ => &variable.default,
    }
}

/// The cell `offset` cells after another, going round (`BasicTableUI`'s `selectNextColumnCell` and the like).
fn cell_after(row: usize, column: usize, rows: usize, offset: isize) -> (usize, usize) {
    let cells = (rows * COLUMNS.len()) as isize;
    let next = ((row * COLUMNS.len() + column) as isize + offset).rem_euclid(cells.max(1)) as usize;
    (next / COLUMNS.len(), next % COLUMNS.len())
}

/// The cell below another, or the top one of the next column (`selectNextRowCell`).
fn cell_below(row: usize, column: usize, rows: usize) -> (usize, usize) {
    if row + 1 < rows { (row + 1, column) } else { (0, (column + 1) % COLUMNS.len()) }
}

fn text_cell(text: String, color: gpui::Hsla) -> jolt_ui::tree::CellPainter {
    Rc::new(move |_, cx| {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let baseline = metrics.label_baseline(0, (ROW_HEIGHT - GRID) as i32);
        let (text, size) = (text.clone(), theme.ui_font_size);
        jolt_ui::size_aware(move |area, window: &mut Window, cx: &mut App| {
            let shown = clip_string(&text, f32::from(area.width) - GRID - 2. * CELL_INSET, &font, size, window);
            jolt_ui::form::text_at(shown, CELL_INSET, baseline, size, color, cx).into_any_element()
        })
        .into_any_element()
    })
}

impl VariablesDialog {
    fn new(variables: Vec<TemplateVariable>, contexts: &[&str], renamed: Renamed, cx: &mut Context<Self>) -> Self {
        let columns = COLUMNS.map(|(name, width)| {
            TableColumn::new(message(BUNDLE, &format!("templates.dialog.edit.variables.table.column.{name}"), cx), width)
        });
        let (count, this) = (variables.len(), cx.weak_entity());
        let variables = Rc::new(RefCell::new(variables));
        let editing: Rc<RefCell<Option<Editing>>> = Default::default();
        let (shown, edited) = (variables.clone(), editing.clone());
        let table = cx.new(|cx| {
            let renderer = move |row: usize, column: usize, state: jolt_ui::table::CellState, window: &mut Window, cx: &mut App| {
                let variables = shown.borrow();
                let Some(variable) = variables.get(row) else { return jolt_ui::tree::paint_nothing() };
                if let Some(editing) = edited.borrow().as_ref().filter(|editing| (editing.row, editing.column) == (row, column)) {
                    return jolt_ui::tree::paint_once(render_editor(&editing.editor, COLUMNS[column].1 - GRID, window, cx));
                }
                if column != SKIP {
                    return text_cell(value(variable, column).to_owned(), state.foreground);
                }
                let (checked, this) = (!variable.always_stops, this.clone());
                Rc::new(move |_: &mut Window, _: &mut App| {
                    let this = this.clone();
                    // `BooleanTableCellRenderer`, and an editor as large as the cell: a check box without a
                    // border, its icon in the middle.
                    let icon = jolt_ui::icon(checkbox::icon_path(false, checked, true, false)).size(px(checkbox::ICON_SIZE));
                    let middle = |side: f32| px(((side - GRID - checkbox::ICON_SIZE) / 2.).floor());
                    div()
                        .id(("skip-variable", row))
                        .relative()
                        .size_full()
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| this.toggle(row, cx)).ok();
                        })
                        .child(div().absolute().left(middle(COLUMNS[SKIP].1)).top(middle(ROW_HEIGHT)).child(icon))
                        .into_any_element()
                })
            };
            let mut table = Table::new(columns.to_vec(), renderer, cx);
            table.set_look(TableLook { row_height: Some(ROW_HEIGHT), grid: true, ..Default::default() });
            table.set_row_count(count, cx);
            table.set_visible_row_count(VISIBLE_ROWS);
            table.set_viewport_width(VIEWPORT_WIDTH);
            table.select((count > 0).then_some(0), cx);
            table
        });
        cx.subscribe(&table, |_, _, event: &TableEvent, cx| {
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
        let macros = macro_names(contexts).into_iter().map(SharedString::from).collect();
        Self { variables, table, macros, editing, renamed, _keys: keys }
    }

    /// A press starts to edit the cell, or goes to its box.
    fn pressed(&mut self, row: usize, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let is_edited = self.editing.borrow().as_ref().is_some_and(|editing| (editing.row, editing.column) == (row, column));
        if is_edited {
            return;
        }
        self.stop(true, cx);
        if column == SKIP {
            window.focus(&self.table.focus_handle(cx), cx);
        } else {
            self.edit(row, column, Some(window.mouse_position()), window, cx);
        }
    }

    fn toggle(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(variable) = self.variables.borrow_mut().get_mut(row) {
            variable.always_stops = !variable.always_stops;
        }
        self.table.update(cx, |_, cx| cx.notify());
    }

    /// `editCellAt`.
    fn edit(&mut self, row: usize, column: usize, pressed: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.variables.borrow().get(row).map(|variable| value(variable, column).to_owned()) else { return };
        let editor = if column == EXPRESSION {
            let items = self.macros.clone();
            CellEditor::Combo(cx.new(|cx| {
                let mut combo = ComboBox::editable(items, &text, cx);
                combo.set_cell_editor(size(COLUMNS[EXPRESSION].1 - GRID, ROW_HEIGHT - GRID));
                combo.set_default_renderer();
                combo
            }))
        } else {
            CellEditor::Text(cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(&text, cx);
                field.claim_keys(&["up", "down"]);
                field
            }))
        };
        if let Some(field) = editor.field(cx) {
            field.update(cx, |field, cx| {
                field.move_to_end(cx);
                if let Some(position) = pressed {
                    field.press_when_shown(position);
                }
            });
            TextField::focus(&field, window, cx);
        }
        self.editing.replace(Some(Editing { row, column, editor }));
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// `stopCellEditing`, or `cancelCellEditing`.
    fn stop(&mut self, commits: bool, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else { return };
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
        let Some(field) = editing.editor.field(cx).filter(|_| commits) else { return };
        let text = field.read(cx).text().to_owned();
        let mut renamed = None;
        if let Some(variable) = self.variables.borrow_mut().get_mut(editing.row) {
            match editing.column {
                NAME if !is_variable_name(&text) => {}
                NAME => renamed = Some(std::mem::replace(&mut variable.name, text.clone())),
                EXPRESSION => variable.expression = text.clone(),
                _ => variable.default = text.clone(),
            }
        }
        if let Some(old) = renamed.filter(|old| *old != text) {
            (self.renamed)(&old, &text, cx);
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
        let (keystroke, rows) = (&event.keystroke, self.variables.borrow().len());
        let modifiers = keystroke.modifiers;
        if !(is_table || is_editor) || rows == 0 || modifiers.platform || modifiers.control || modifiers.alt {
            return false;
        }
        if let Some(CellEditor::Combo(combo)) = self.editing.borrow().as_ref().map(|editing| &editing.editor)
            && (combo.read(cx).is_open() || matches!(keystroke.key.as_str(), "up" | "down"))
        {
            return false;
        }
        let selected = (self.table.read(cx).selected().unwrap_or(0), self.table.read(cx).selected_column());
        let (row, column) = editing.unwrap_or((selected.0, selected.1.unwrap_or(0)));
        let next = match keystroke.key.as_str() {
            "enter" => cell_below(row, column, rows),
            "tab" => cell_after(row, column, rows, if modifiers.shift { -1 } else { 1 }),
            "up" => (row.saturating_sub(1), column),
            "down" => ((row + 1).min(rows - 1), column),
            "left" if is_table => (row, column.saturating_sub(1)),
            "right" if is_table => (row, (column + 1).min(COLUMNS.len() - 1)),
            "escape" if editing.is_some() => {
                self.stop(false, cx);
                window.focus(&self.table.focus_handle(cx), cx);
                return true;
            }
            "f2" if is_table && column != SKIP => {
                self.edit(row, column, None, window, cx);
                return true;
            }
            _ => {
                let Some(typed) = keystroke.key_char.clone().filter(|_| is_table && selected.1.is_some()) else { return false };
                if column != SKIP {
                    self.edit(row, column, None, window, cx);
                    let field = self.editing.borrow().as_ref().and_then(|editing| editing.editor.field(cx));
                    if let Some(field) = field {
                        field.update(cx, |field, cx| field.type_text(&typed, cx));
                    }
                } else if typed == " " {
                    self.toggle(row, cx);
                }
                return true;
            }
        };
        self.stop(true, cx);
        self.select(next, window, cx);
        true
    }

    /// `TableUtil.moveSelectedItemsUp` and `moveSelectedItemsDown`.
    fn move_row(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(true, cx);
        let Some(row) = self.table.read(cx).selected() else { return };
        let Some(other) = row.checked_add_signed(by).filter(|other| *other < self.variables.borrow().len()) else { return };
        self.variables.borrow_mut().swap(row, other);
        self.table.update(cx, |table, cx| table.select(Some(other), cx));
        window.focus(&self.table.focus_handle(cx), cx);
        cx.notify();
    }
}

/// A cell's editor, which keeps the presses on it from the table.
fn render_editor(editor: &CellEditor, width: f32, window: &mut Window, cx: &mut App) -> AnyElement {
    let content = render_editor_content(editor, width, window, cx);
    div().size_full().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(content).into_any_element()
}

fn render_editor_content(editor: &CellEditor, width: f32, window: &mut Window, cx: &mut App) -> AnyElement {
    let field = match editor {
        CellEditor::Combo(combo) => return combo.clone().into_any_element(),
        CellEditor::Text(field) => field.clone(),
    };
    let ring = outline_ring(None, field.read(cx).has_focus(window), cx);
    let style = field_style(cx);
    let height = ROW_HEIGHT - GRID;
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    // `FieldView.adjustAllocation`: the line in the middle of the field less its border, half a pixel up.
    let line = EDITOR_BORDER as i32 + (height as i32 - 2 * EDITOR_BORDER as i32 - metrics.height) / 2;
    field.update(cx, |field, _| {
        field.set_style(style);
        field.set_baseline(Some(line + metrics.ascent));
    });
    let border = ring.map(|color| div().absolute().inset_0().border(px(EDITOR_BORDER)).border_color(color));
    div()
        .relative()
        .w(px(width))
        .h(px(height))
        .bg(cx.theme().color_or("TextField.background", 0x191A1C))
        .children(border)
        .child(div().absolute().left(px(EDITOR_INSET)).top_0().w(px(width - 2. * EDITOR_INSET)).h(px(height)).child(field))
        .into_any_element()
}

impl Render for VariablesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (selected, count) = (self.table.read(cx).selected(), self.variables.borrow().len());
        ToolbarDecorator::new("template-variables", self.table.clone())
            .button(
                DecoratorButton::Up,
                selected.is_some_and(|row| row > 0),
                cx.listener(|this, _, window, cx| this.move_row(-1, window, cx)),
            )
            .button(
                DecoratorButton::Down,
                selected.is_some_and(|row| row + 1 < count),
                cx.listener(|this, _, window, cx| this.move_row(1, window, cx)),
            )
    }
}

/// Shows the dialog. `renamed` is told of each new name at once, `done` of the variables once they are accepted.
pub(super) fn show(
    variables: Vec<TemplateVariable>,
    contexts: &[&str],
    renamed: impl Fn(&str, &str, &mut App) + 'static,
    done: impl FnOnce(Vec<TemplateVariable>, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let content = cx.new(|cx| VariablesDialog::new(variables, contexts, Rc::new(renamed), cx));
    let table = content.read(cx).table.clone();
    let closing = content.clone();
    let options = DialogOptions {
        title: message(BUNDLE, "templates.dialog.edit.variables.title", cx),
        content: content.clone().into(),
        content_size: ToolbarDecorator::preferred_size(table.read(cx).preferred_size(cx)),
        content_min_size: Some(ToolbarDecorator::minimum_size(Table::scroll_pane_minimum_size())),
        content_border: true,
        help: true,
        do_not_ask: None,
        south_additional: None,
        pack: None,
        focus: Some(table.focus_handle(cx)),
        left_buttons: Vec::new(),
        buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK")],
        error: None,
        before_close: Some(Rc::new(move |result, _, cx| {
            if result == DialogResult::Button(1) {
                closing.update(cx, |this, cx| this.stop(true, cx));
            }
            true
        })),
    };
    let on_close = move |result, cx: &mut App| {
        if result == DialogResult::Button(1) {
            let variables = content.read(cx).variables.borrow().clone();
            done(variables, cx);
        }
    };
    DialogWrapper::open(options, window, on_close, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_selection_goes_round() {
        assert_eq!(cell_after(0, 3, 2, 1), (1, 0));
        assert_eq!(cell_after(1, 3, 2, 1), (0, 0));
        assert_eq!(cell_after(0, 0, 2, -1), (1, 3));
        assert_eq!(cell_below(0, 1, 2), (1, 1));
        assert_eq!(cell_below(1, 1, 2), (0, 2));
        assert_eq!(cell_below(1, 3, 2), (0, 0));
    }
}
