// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/FileNestingInProjectViewDialog.java
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/FileNestingInProjectViewUi.kt
// - platform/projectView/shared/src/actions/ConfigureFilesNestingAction.kt

use super::*;
use gpui::{ParentElement, SharedString, Styled, div, px, size};
use jolt_ui::{
    checkbox::CheckBox,
    dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper},
    editable_table::{CellKind, EditableModel, EditableTable, GRID},
    form_layout::{self, Cell, Row},
    table::TableColumn,
    toolbar_decorator::{DecoratorButton, ToolbarDecorator},
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

const ENABLE: &str = "\u{1B}Show files with the same names as nested";
const PARENT_WIDTH: f32 = 125.; // FileNestingInProjectViewDialog.createTable

/// `CombinedNestingRule`: a parent's suffix, and its children's with semicolons between.
#[derive(Default)]
struct NestingRules(Vec<[String; 2]>);

impl EditableModel for NestingRules {
    fn row_count(&self) -> usize {
        self.0.len()
    }

    fn kind(&self, _: usize) -> CellKind {
        CellKind::Text
    }

    fn text(&self, row: usize, column: usize) -> String {
        self.0[row][column].clone()
    }

    fn set_text(&mut self, row: usize, column: usize, text: String) {
        self.0[row][column] = if column == 0 { text.trim().to_owned() } else { text };
    }

    fn add_row(&mut self) {
        self.0.push(Default::default());
    }

    fn remove_row(&mut self, row: usize) {
        self.0.remove(row);
    }
}

/// `doValidate`.
fn problem(rows: &[[String; 2]]) -> Option<String> {
    rows.iter().enumerate().find_map(|(index, [parent, children])| {
        let row = index + 1;
        if parent.is_empty() {
            Some(format!("Parent file suffix must not be empty (see row {row})"))
        } else if children.is_empty() {
            Some(format!("Child file suffix must not be empty (see row {row})"))
        } else {
            let is_same = children.split(';').any(|child| child.trim() == parent);
            is_same.then(|| format!("Parent and child file suffixes must not be equal ('{parent}', see row {row})"))
        }
    })
}

/// `apply`.
fn rules(rows: &[[String; 2]]) -> presentation::Rules {
    let children = |[parent, children]: &[String; 2]| {
        let suffixes = children.split(';').map(str::trim).filter(|suffix| !suffix.is_empty());
        suffixes.map(|child| (parent.clone(), child.to_owned())).collect::<Vec<_>>()
    };
    rows.iter().flat_map(children).collect::<BTreeSet<_>>().into_iter().collect()
}

struct NestingDialog {
    enabled: bool,
    rows: Rc<RefCell<NestingRules>>,
    table: Entity<EditableTable>,
    /// OK has been pressed, from when on what is wrong shows as it changes (`startTrackingValidation`).
    is_validated: bool,
}

impl NestingDialog {
    fn new(enabled: bool, cx: &mut Context<Self>) -> Self {
        let mut combined = BTreeMap::<String, Vec<String>>::new();
        if let Some(settings) = cx.try_global::<jolt_settings::TreePresentation>() {
            for (parent, child) in &settings.rules {
                combined.entry(parent.clone()).or_default().push(child.clone());
            }
        }
        let rows = combined.into_iter().map(|(parent, children)| [parent, children.join("; ")]).collect();
        let rows = Rc::new(RefCell::new(NestingRules(rows)));
        let model = rows.clone();
        let table = cx.new(|cx| {
            let columns = vec![TableColumn::new("Parent File Suffix", PARENT_WIDTH), TableColumn::new("Child File Suffix", 0.)];
            // `new JTextField().getPreferredSize().height + table.getRowMargin()`.
            let mut table = EditableTable::new(columns, model, jolt_ui::form::field_height(cx) + GRID, cx);
            table.table().update(cx, |table, _| table.fixed_first_column(PARENT_WIDTH));
            table.set_multiple_selection(cx);
            table.set_enabled(enabled, cx);
            table
        });
        cx.observe(&table, |_, _, cx| cx.notify()).detach();
        Self { enabled, rows, table, is_validated: false }
    }

    fn problem(&self) -> Option<SharedString> {
        if self.enabled { problem(&self.rows.borrow().0).map(SharedString::from) } else { None }
    }

    /// The problem that shows, and keeps OK disabled (`updateErrorInfo`).
    fn error(&self) -> Option<SharedString> {
        self.problem().filter(|_| self.is_validated)
    }

    fn heading(&self, check: CheckBox, window: &Window, cx: &App) -> (gpui::AnyElement, f32, f32) {
        form_layout::layout_dialog(
            vec![
                Row::new(vec![Cell::checkbox(check, CheckBox::width(ENABLE, window, cx))]),
                Row::new(vec![Cell::label_enabled("Nesting rules:", self.enabled, window, cx)]),
            ],
            window,
            cx,
        )
    }
}

impl Render for NestingDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toggle = cx.weak_entity();
        let check = CheckBox::new("nesting", ENABLE, self.enabled).on_toggle(move |enabled, _, cx| {
            toggle
                .update(cx, |this, cx| {
                    this.enabled = enabled;
                    this.table.update(cx, |table, cx| table.set_enabled(enabled, cx));
                    cx.notify()
                })
                .ok();
        });
        let (heading, _, height) = self.heading(check, window, cx);
        let selected = self.table.read(cx).table().read(cx).selected();
        let (add, remove) = (self.table.clone(), self.table.clone());
        let panel = ToolbarDecorator::new("nesting-rules", &self.table, cx)
            .button(DecoratorButton::Add, self.enabled, move |_, window, cx| add.update(cx, |table, cx| table.add(window, cx)))
            .button(DecoratorButton::Remove, self.enabled && selected.is_some(), move |_, window, cx| {
                remove.update(cx, |table, cx| table.remove_selected(window, cx));
            });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_none().h(px(height)).child(heading))
            .child(div().flex_1().min_h_0().pl(px(jolt_ui::checkbox::INSETS.1)).pb(px(form_layout::COMPONENT_GAP)).child(panel))
    }
}

impl ProjectView {
    pub(super) fn open_nesting(&self, window: &mut Window, cx: &mut Context<Self>) {
        let content = cx.new(|cx| NestingDialog::new(!self.model.disable_nesting, cx));
        let dialog = content.read(cx);
        let (_, width, height) = dialog.heading(CheckBox::new("nesting", ENABLE, dialog.enabled), window, cx);
        let table = ToolbarDecorator::preferred_size(dialog.table.read(cx).table().read(cx).preferred_size(cx));
        let reset = content.clone();
        let (error, valid) = (content.clone(), content.clone());
        let view = cx.weak_entity();
        let options = DialogOptions {
            help: Some("project.view.file.nesting.dialog"),
            focus: Some(dialog.table.focus_handle(cx)),
            left_buttons: vec![DialogButton::new("\u{1B}Reset to Default")],
            buttons: vec![
                DialogButton::new("Cancel"),
                DialogButton::default("OK").enabled_when(move |cx| valid.read(cx).error().is_none()),
            ],
            error: Some(Rc::new(move |cx| error.read(cx).error())),
            before_close: Some(Rc::new(move |result, _, cx| {
                if result == DialogResult::Left(0) {
                    // ProjectViewFileNestingService loads defaults from extension providers.
                    reset.update(cx, |this, cx| {
                        this.rows.borrow_mut().0.clear();
                        this.table.update(cx, |table, cx| table.rows_changed(cx));
                    });
                    return false;
                }
                if result != DialogResult::Button(1) {
                    return true;
                }
                reset.update(cx, |this, cx| {
                    this.table.update(cx, |table, cx| table.stop(true, cx));
                    this.is_validated = true;
                    cx.notify();
                    this.problem().is_none()
                })
            })),
            ..DialogOptions::new(
                "File Nesting",
                content.clone(),
                size(width.max(table.width), height + table.height + form_layout::COMPONENT_GAP),
            )
        };
        DialogWrapper::open(
            options,
            window,
            move |result, cx| {
                if result != DialogResult::Button(1) {
                    return;
                }
                let enabled = content.read(cx).enabled;
                let rules = rules(&content.read(cx).rows.borrow().0);
                view.update(cx, |this, cx| {
                    this.model.disable_nesting = !enabled;
                    this.save_presentation();
                    if enabled {
                        let mut settings = cx.try_global::<jolt_settings::TreePresentation>().cloned().unwrap_or_default();
                        settings.rules = rules;
                        cx.set_global(settings);
                        jolt_settings::save(cx);
                    } else {
                        this.rebuild(cx);
                        cx.notify();
                    }
                })
                .ok();
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rules_of_rows() {
        let rows =
            |rows: &[(&str, &str)]| rows.iter().map(|(parent, children)| [parent.to_string(), children.to_string()]).collect::<Vec<_>>();
        assert_eq!(rules(&rows(&[(".js", ".min.js; .map; .map")])), vec![(".js".into(), ".map".into()), (".js".into(), ".min.js".into())]);
        assert!(problem(&rows(&[(".js", ".map;.min.js")])).is_none());
        for row in [("", ".js"), (".js", ""), (".js", ".map; .js")] {
            assert!(problem(&rows(&[row])).is_some());
        }
    }
}
