// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/codeInsight/template/impl/EditVariableDialog.java.

//! "Edit Template Variables": the variables of a template, their order, what each starts with and whether it is stopped at.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, Focusable, IntoElement, Render, SharedString, Window};
use jolt_editor::live_templates::{TemplateVariable, is_variable_name, macro_names};
use jolt_ui::checkbox;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::editable_table::{CellCombo, CellKind, EditableModel, EditableTable};
use jolt_ui::table::{Table, TableColumn};
use jolt_ui::toolbar_decorator::{DecoratorButton, ToolbarDecorator};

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
type Renamed = Rc<dyn Fn(&str, &str, &mut App)>;

struct Variables(Vec<TemplateVariable>, Vec<SharedString>);

impl EditableModel for Variables {
    fn row_count(&self) -> usize {
        self.0.len()
    }

    fn kind(&self, column: usize) -> CellKind {
        match column {
            EXPRESSION => CellKind::Combo(CellCombo::new(self.1.clone()).editable().without_border()),
            SKIP => CellKind::CheckBox,
            _ => CellKind::Text,
        }
    }

    fn text(&self, row: usize, column: usize) -> String {
        let variable = &self.0[row];
        match column {
            NAME => variable.name.clone(),
            EXPRESSION => variable.expression.clone(),
            _ => variable.default.clone(),
        }
    }

    fn set_text(&mut self, row: usize, column: usize, text: String) {
        let Some(variable) = self.0.get_mut(row) else { return };
        match column {
            NAME if !is_variable_name(&text) => {}
            NAME => variable.name = text,
            EXPRESSION => variable.expression = text,
            _ => variable.default = text,
        }
    }

    fn is_checked(&self, row: usize, _: usize) -> bool {
        !self.0[row].always_stops
    }

    fn set_checked(&mut self, row: usize, _: usize, checked: bool) {
        self.0[row].always_stops = !checked;
    }

    fn exchange_rows(&mut self, row: usize, other: usize) {
        self.0.swap(row, other);
    }
}

struct VariablesDialog {
    variables: Rc<RefCell<Variables>>,
    table: Entity<EditableTable>,
}

impl VariablesDialog {
    fn new(variables: Vec<TemplateVariable>, contexts: &[&str], renamed: Renamed, cx: &mut Context<Self>) -> Self {
        let columns = COLUMNS.map(|(name, width)| {
            TableColumn::new(message(BUNDLE, &format!("templates.dialog.edit.variables.table.column.{name}"), cx), width)
        });
        let macros = macro_names(contexts).into_iter().map(SharedString::from).collect();
        let count = variables.len();
        let variables = Rc::new(RefCell::new(Variables(variables, macros)));
        let model = variables.clone();
        let table = cx.new(|cx| {
            let mut editable = EditableTable::new(columns.to_vec(), model.clone(), ROW_HEIGHT, cx);
            editable.on_edited(move |row, column, old, cx| {
                let new = model.borrow().text(row, column);
                if column == NAME && new != old {
                    renamed(old, &new, cx);
                }
            });
            editable.set_row_dragging(cx);
            editable.table().update(cx, |table, cx| {
                table.set_visible_row_count(VISIBLE_ROWS);
                table.set_viewport_width(VIEWPORT_WIDTH);
                table.select((count > 0).then_some(0), cx);
            });
            editable
        });
        cx.observe(&table, |_, _, cx| cx.notify()).detach();
        Self { variables, table }
    }
}

impl Render for VariablesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (selected, count) = (self.table.read(cx).table().read(cx).selected(), self.variables.borrow().0.len());
        let by = |by: isize| {
            let table = self.table.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                table.update(cx, |table, cx| table.move_selected(by, window, cx));
            }
        };
        ToolbarDecorator::new("template-variables", &self.table, cx)
            .button(DecoratorButton::Up, selected.is_some_and(|row| row > 0), by(-1))
            .button(DecoratorButton::Down, selected.is_some_and(|row| row + 1 < count), by(1))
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
    let closing = table.clone();
    let options = DialogOptions {
        content_min_size: Some(ToolbarDecorator::minimum_size(Table::scroll_pane_minimum_size())),
        help: Some("editing.templates.defineTemplates.editTemplVars"),
        focus: Some(table.focus_handle(cx)),
        buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK")],
        before_close: Some(Rc::new(move |result, _, cx| {
            if result == DialogResult::Button(1) {
                closing.update(cx, |table, cx| table.stop(true, cx));
            }
            true
        })),
        place: crate::window_state::project_place("#com.intellij.codeInsight.template.impl.EditVariableDialog", window, cx),
        ..DialogOptions::new(
            message(BUNDLE, "templates.dialog.edit.variables.title", cx),
            content.clone(),
            ToolbarDecorator::preferred_size(table.read(cx).table().read(cx).preferred_size(cx)),
        )
    };
    let on_close = move |result, cx: &mut App| {
        if result == DialogResult::Button(1) {
            let variables = content.read(cx).variables.borrow().0.clone();
            done(variables, cx);
        }
    };
    DialogWrapper::open(options, window, on_close, cx);
}
