// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/FileNestingInProjectViewDialog.java
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/FileNestingInProjectViewUi.kt
// - platform/projectView/shared/src/actions/ConfigureFilesNestingAction.kt

use super::*;
use gpui::{ParentElement, SharedString, Styled, div, prelude::FluentBuilder, px, size};
use jolt_ui::{
    checkbox::CheckBox,
    dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper},
    form_layout::{self, Cell, Row},
    table::{CELL_INSET, Table, TableColumn, TableEvent},
    text_field::TextField,
    toolbar_decorator::{DecoratorButton, ToolbarDecorator},
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

const ENABLE: &str = "Show files with the same names as nested";
const PARENT_WIDTH: f32 = 125.; // FileNestingInProjectViewDialog.createTable
type Fields = [Entity<TextField>; 2];

fn parse(rows: impl Iterator<Item = (String, String)>) -> Result<presentation::Rules, SharedString> {
    let mut result = BTreeSet::new();
    for (index, (parent, children)) in rows.enumerate() {
        let row = index + 1;
        let parent = parent.trim();
        if parent.is_empty() {
            return Err(format!("Parent file suffix must not be empty (see row {row})").into());
        }
        let mut items = children.split(';').map(str::trim).filter(|s| !s.is_empty()).peekable();
        if items.peek().is_none() {
            return Err(format!("Child file suffix must not be empty (see row {row})").into());
        }
        for child in items {
            if parent == child {
                return Err(format!("Parent and child file suffixes must not be equal ('{parent}', see row {row})").into());
            }
            result.insert((parent.to_string(), child.to_string()));
        }
    }
    Ok(result.into_iter().collect())
}

struct NestingDialog {
    enabled: bool,
    rows: Rc<RefCell<Vec<Fields>>>,
    table: Entity<Table>,
}

impl NestingDialog {
    fn new(enabled: bool, cx: &mut Context<Self>) -> Self {
        let rows = Rc::new(RefCell::new(Vec::<Fields>::new()));
        let fields = rows.clone();
        let table = cx.new(|cx| {
            let mut table = Table::new(
                vec![TableColumn::new("Parent File Suffix", PARENT_WIDTH), TableColumn::new("Child File Suffix", 0.)],
                // Every cell is its editor, a text field (IntelliJ's show `DefaultTableCellRenderer`'s
                // label until edited), so no cell shows the expanded item hint, as an editing cell
                // doesn't (`TableExpandableItemsHandler.getCellRendererAndBounds`).
                move |row, col, _, window, cx| {
                    let input = fields.borrow()[row][col].clone();
                    let background = input.read(cx).is_focused(window).then(|| jolt_ui::current_theme::table::background(cx.theme()));
                    std::rc::Rc::new(move |_, _| {
                        div()
                            .size_full()
                            .px(px(CELL_INSET))
                            .when_some(background, |d, background| d.bg(background))
                            .child(input.clone())
                            .into_any_element()
                    })
                },
                cx,
            );
            table.fixed_first_column(PARENT_WIDTH);
            table.editable();
            table
        });
        cx.subscribe(&table, |_, _, _: &TableEvent, cx| cx.notify()).detach();
        let result = Self { enabled, rows, table };
        let mut combined = BTreeMap::<String, Vec<String>>::new();
        if let Some(settings) = cx.try_global::<jolt_settings::TreePresentation>() {
            for (parent, child) in &settings.rules {
                combined.entry(parent.clone()).or_default().push(child.clone());
            }
        }
        for (parent, children) in combined {
            result.push([parent, children.join("; ")], cx);
        }
        result.sync(None, cx);
        result
    }

    fn push(&self, pair: [String; 2], cx: &mut Context<Self>) {
        let fields = pair.map(|value| {
            let field = cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(&value, cx);
                field.set_enabled(self.enabled, cx);
                field
            });
            cx.subscribe(&field, |_, _, _, cx| cx.notify()).detach();
            field
        });
        self.rows.borrow_mut().push(fields);
    }

    fn sync(&self, selection: Option<usize>, cx: &mut Context<Self>) {
        let len = self.rows.borrow().len();
        self.table.update(cx, |table, cx| {
            table.set_row_count(len, cx);
            table.select(selection.map(|i| i.min(len.saturating_sub(1))), cx);
        });
        cx.notify();
    }

    fn values(&self, cx: &App) -> Result<presentation::Rules, SharedString> {
        parse(self.rows.borrow().iter().map(|[p, c]| (p.read(cx).text().into(), c.read(cx).text().into())))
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
                    for field in this.rows.borrow().iter().flatten() {
                        field.update(cx, |f, cx| f.set_enabled(enabled, cx));
                    }
                    cx.notify()
                })
                .ok();
        });
        let (heading, _, height) = self.heading(check, window, cx);
        let selected = self.table.read(cx).selected();
        let panel = ToolbarDecorator::new("nesting-rules", self.table.clone())
            .button(
                DecoratorButton::Add,
                self.enabled,
                cx.listener(|this, _, window, cx| {
                    let row = this.rows.borrow().len();
                    this.push(Default::default(), cx);
                    this.sync(Some(row), cx);
                    TextField::focus(&this.rows.borrow()[row][0], window, cx);
                }),
            )
            .button(
                DecoratorButton::Remove,
                self.enabled && selected.is_some(),
                cx.listener(move |this, _, _, cx| {
                    if let Some(index) = selected {
                        this.rows.borrow_mut().remove(index);
                        this.sync(Some(index), cx);
                    }
                }),
            );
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
        let table = ToolbarDecorator::preferred_size(dialog.table.read(cx).preferred_size(cx));
        let reset = content.clone();
        let error = content.clone();
        let view = cx.weak_entity();
        let options = DialogOptions {
            title: "File Nesting".into(),
            content: content.clone().into(),
            content_size: size(width.max(table.width), height + table.height + form_layout::COMPONENT_GAP),
            content_min_size: None,
            content_border: true,
            help: true,
            do_not_ask: None,
            south_additional: None,
            pack: None,
            focus: Some(dialog.table.focus_handle(cx)),
            left_buttons: vec![DialogButton::new("Reset to Default")],
            buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK")],
            error: Some(Rc::new(move |cx| {
                let d = error.read(cx);
                if d.enabled { d.values(cx).err() } else { None }
            })),
            before_close: Some(Rc::new(move |result, _, cx| {
                if result == DialogResult::Left(0) {
                    // ProjectViewFileNestingService loads defaults from extension providers.
                    reset.update(cx, |this, cx| {
                        this.rows.borrow_mut().clear();
                        this.sync(None, cx)
                    });
                    return false;
                }
                result != DialogResult::Button(1) || !reset.read(cx).enabled || reset.read(cx).values(cx).is_ok()
            })),
        };
        DialogWrapper::open(
            options,
            window,
            move |result, cx| {
                if result != DialogResult::Button(1) {
                    return;
                }
                let enabled = content.read(cx).enabled;
                let rules = content.read(cx).values(cx);
                view.update(cx, |this, cx| {
                    this.model.disable_nesting = !enabled;
                    this.save_presentation();
                    if enabled && let Ok(rules) = rules {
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
    fn parse_rules() {
        assert_eq!(
            parse([(" .js ".into(), ".min.js; .map; .map".into())].into_iter()).unwrap(),
            vec![(".js".into(), ".map".into()), (".js".into(), ".min.js".into())]
        );
        for (p, c) in [("", ".js"), (".js", "; "), (".js", ".map;.js")] {
            assert!(parse([(p.into(), c.into())].into_iter()).is_err());
        }
    }
}
