// Copyright 2000-2021 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/git4idea/backend/src/rebase/interactive/dialog/GitRebaseCommandsDialog.kt.

//! The list of a rebase as git reads it.

use std::rc::Rc;

use gpui::{App, AppContext as _, Focusable as _, Render, Size, Window};
use jolt_ui::ActiveTheme as _;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogWrapper};
use jolt_ui::scrollbar;
use jolt_ui::table::{CELL_INSET, CellState, Table, TableColumn, TableLook, framed_cell};
use jolt_ui::text_metrics::java_string_width;
use jolt_util::machine_path::MachinePath;

use super::cells;
use crate::main_menu::git_message;
use crate::rebase_todo::TodoModel;

const SIZE: Size<f32> = Size { width: 600., height: 400. };
/// `UIUtil.DEFAULT_HGAP`.
const COLUMN_GAP: f32 = 10.;

struct Commands {
    table: gpui::Entity<Table>,
}

impl Render for Commands {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        scrollbar::pane_border(self.table.clone(), window, cx)
    }
}

/// `GitRebaseCommandsDialog`.
pub(super) fn show(model: &TodoModel, root: &MachinePath, window: &mut Window, cx: &mut App) {
    let rows: Rc<Vec<[String; 3]>> = Rc::new(
        model
            .entries()
            .into_iter()
            .enumerate()
            .map(|(row, entry)| {
                let subject = model.message(row).map(|_| cells::subject(model, row)).unwrap_or_default();
                [entry.action.command().to_owned(), entry.commit, subject]
            })
            .collect(),
    );
    let columns = ["action", "hash", "subject"].map(|name| {
        let name = git_message(&format!("rebase.interactive.dialog.git.commands.column.{name}"), cx);
        TableColumn::new(name, 75.)
    });
    let count = rows.len();
    let table = cx.new(|cx| {
        let shown = rows.clone();
        let renderer = move |row: usize, column: usize, state: CellState, _: &mut Window, cx: &mut App| {
            let text = Fragment::new(shown[row][column].clone(), state.foreground);
            let cell = ColoredCell::new(Table::row_height(cx)).append(text);
            framed_cell(jolt_ui::tree::paint_element(cell), state.has_focus)
        };
        let mut table = Table::new(columns.to_vec(), renderer, cx);
        table.set_look(TableLook { grid: true, ..Default::default() });
        table.set_cell_width(move |row, column, window, cx| {
            // A `JLabel`'s, `DefaultTableCellRenderer`.
            let theme = cx.theme();
            let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
            f32::from(java_string_width(&rows[row][column], &font, theme.ui_font_size, window)) + 2. * CELL_INSET
        });
        table.set_multiple_selection();
        table.set_row_count(count, cx);
        // `adjustColumnWidth`.
        for column in [0, 1] {
            table.fit_column(column, COLUMN_GAP, window, cx);
        }
        table
    });
    let focus = table.focus_handle(cx);
    let options = DialogOptions {
        buttons: vec![DialogButton::default("OK")],
        focus: Some(focus),
        content_min_size: Some(Size::default()),
        place: Some(jolt_settings::window_state::dialog_place(root, "Git.Interactive.Rebase.Editor.Like.Entries.Dialog", window, cx)),
        ..DialogOptions::new(git_message("rebase.interactive.dialog.git.commands", cx), cx.new(|_| Commands { table }), SIZE)
    };
    DialogWrapper::open(options, window, |_, _| {}, cx);
}
