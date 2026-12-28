// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/column/VcsLogColumnUtil.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryUiProperties.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsLogApplicationSettings.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/ToggleLogColumnsActionGroup.java

//! What is kept of the look of a table of commits, the log's or a file history's: its columns, their order and
//! their widths.

use std::path::{Path, PathBuf};

use gpui::{App, Entity};
use jolt_settings::{AppProperties, ProjectProperties};
use jolt_ui::list_popup::ListEntry;
use serde_json::Value;

use crate::changes_tree::toggle_entry;
use crate::commit_table::CommitTable;
use crate::commit_table::cells::LogColumn;
use crate::main_menu::{git_message, log_message};

/// The properties of one kind of table (`VcsLogUiProperties`).
#[derive(Clone)]
pub(crate) struct TableProperties {
    project_root: PathBuf,
    prefix: &'static str,
    default_order: &'static [LogColumn],
    /// Whether all projects have the same columns.
    shares_columns: bool,
}

const COLUMN_ORDER: &str = "COLUMN_ID_ORDER";

/// The columns that can be hidden (`getDynamicColumns`), and the keys of their names.
const OPTIONAL_COLUMNS: [(LogColumn, &str); 4] = [
    (LogColumn::Author, "vcs.log.column.author"),
    (LogColumn::Hash, "vcs.log.column.hash"),
    (LogColumn::Date, "vcs.log.column.date"),
    (LogColumn::Signature, SIGNATURE_NAME),
];
/// The one that is in git's messages, not the log's.
const SIGNATURE_NAME: &str = "column.name.commit.signature";

fn visibility(column: LogColumn) -> String {
    format!("Table.{}.ColumnIdVisibility", column.id())
}

fn width(column: LogColumn) -> String {
    format!("Table.{}.ColumnIdWidth", column.id())
}

impl TableProperties {
    /// Those of the log (`VcsLogUiPropertiesImpl`), whose columns all projects share (`VcsLogApplicationSettings`), but not
    /// their widths.
    pub(crate) fn of_log(project_root: &Path) -> Self {
        const ORDER: &[LogColumn] = &[LogColumn::Commit, LogColumn::Author, LogColumn::Date];
        Self { project_root: project_root.to_owned(), prefix: "Vcs.Log", default_order: ORDER, shares_columns: true }
    }

    /// Those of the histories of files (`FileHistoryUiProperties`).
    pub(crate) fn of_histories(project_root: &Path) -> Self {
        const ORDER: &[LogColumn] = &[LogColumn::Author, LogColumn::Date, LogColumn::Commit];
        Self { project_root: project_root.to_owned(), prefix: "Vcs.Log.History.Properties", default_order: ORDER, shares_columns: false }
    }

    fn get(&self, name: &str) -> Option<Value> {
        ProjectProperties::get(&self.project_root, &format!("{}.{name}", self.prefix))
    }

    fn set(&self, name: &str, value: impl Into<Value>) {
        ProjectProperties::set(&self.project_root, &format!("{}.{name}", self.prefix), value.into());
    }

    pub(crate) fn is_on(&self, name: &str, default: bool) -> bool {
        self.get(name).and_then(|value| value.as_bool()).unwrap_or(default)
    }

    /// Turns the option over.
    pub(crate) fn toggle(&self, name: &str, default: bool) {
        self.set(name, !self.is_on(name, default));
    }

    pub(crate) fn turn(&self, name: &str, on: bool) {
        self.set(name, on);
    }

    fn of_columns(&self, name: &str) -> Option<Value> {
        if self.shares_columns { AppProperties::get(&format!("{}.{name}", self.prefix)) } else { self.get(name) }
    }

    fn set_of_columns(&self, name: &str, value: impl Into<Value>) {
        if self.shares_columns {
            AppProperties::set(&format!("{}.{name}", self.prefix), value.into());
        } else {
            self.set(name, value);
        }
    }

    fn order(&self) -> Vec<LogColumn> {
        let kept = self.of_columns(COLUMN_ORDER).and_then(|value| {
            let order: Vec<LogColumn> = value.as_array()?.iter().filter_map(|id| LogColumn::by_id(id.as_str()?)).collect();
            Some(order).filter(|order| !order.is_empty())
        });
        kept.unwrap_or_else(|| self.default_order.to_vec())
    }

    /// `isColumnVisible`: as chosen, else if it has a place in the order. The commits always show.
    pub(crate) fn is_visible(&self, column: LogColumn) -> bool {
        let chosen = || self.of_columns(&visibility(column)).and_then(|value| value.as_bool());
        column == LogColumn::Commit || chosen().unwrap_or_else(|| self.order().contains(&column))
    }

    /// `getColumnsOrder`: the columns that show, in the order kept, then those that it lacks.
    pub(crate) fn columns(&self) -> Vec<LogColumn> {
        let mut columns: Vec<LogColumn> = Vec::new();
        for column in self.order().into_iter().chain(LogColumn::ALL) {
            if self.is_visible(column) && !columns.contains(&column) {
                columns.push(column);
            }
        }
        columns
    }

    fn set_order(&self, columns: &[LogColumn]) {
        self.set_of_columns(COLUMN_ORDER, columns.iter().map(|column| column.id()).collect::<Vec<_>>());
    }

    /// Hides a column, or shows it as the last one (`addColumn`, `removeColumn`).
    pub(crate) fn toggle_column(&self, column: LogColumn) {
        let shown = !self.is_visible(column);
        let mut columns = self.columns();
        columns.retain(|other| *other != column);
        if shown {
            columns.push(column);
        }
        self.set_of_columns(&visibility(column), shown);
        self.set_order(&columns);
    }

    /// The toggles of the columns (`ToggleLogColumnsActionGroup`).
    pub(crate) fn column_entries(&self, cx: &App) -> impl Iterator<Item = ListEntry> {
        let text = |name| if name == SIGNATURE_NAME { git_message(name, cx).into() } else { log_message(name, &[], cx) };
        OPTIONAL_COLUMNS.into_iter().map(move |(column, name)| toggle_entry(name, text(name), self.is_visible(column), cx))
    }

    /// Turns over the column whose toggle has this id, if it is one.
    pub(crate) fn toggle_column_entry(&self, id: &str) -> bool {
        let column = OPTIONAL_COLUMNS.iter().find(|(_, name)| *name == id);
        column.inspect(|(column, _)| self.toggle_column(*column)).is_some()
    }

    /// Has the table look as kept.
    pub(crate) fn apply(&self, table: &Entity<CommitTable>, cx: &mut App) {
        let width = |column: LogColumn| {
            let width = self.get(&width(column))?.as_f64()?;
            (width >= 0.).then_some((column, width as f32))
        };
        let widths = LogColumn::ALL.into_iter().filter_map(width).collect();
        let (columns, path_names) = (self.columns(), self.is_on("SHOW_ROOT_NAMES", false));
        table.update(cx, |table, cx| {
            table.set_column_widths(widths);
            table.set_columns(columns, cx);
            table.set_path_names(path_names, cx);
        });
    }

    /// Keeps the look that the mouse gave the table.
    pub(crate) fn keep(&self, table: &CommitTable) {
        self.set_order(table.columns());
        self.set("SHOW_ROOT_NAMES", table.shows_path_names());
        for column in LogColumn::ALL {
            self.set(&width(column), table.column_widths().get(&column).copied().unwrap_or(-1.));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_columns() {
        use LogColumn::{Author, Commit, Date, Hash};
        let root = Path::new("/table-properties-of-a-test");
        ProjectProperties::keep_in_memory(root);
        let history = TableProperties::of_histories(root);
        let log = TableProperties { shares_columns: false, ..TableProperties::of_log(root) };
        assert_eq!(history.columns(), [Author, Date, Commit]);
        history.toggle_column(Hash);
        assert_eq!(history.columns(), [Author, Date, Commit, Hash]);
        history.toggle_column(Author);
        assert_eq!(history.columns(), [Date, Commit, Hash]);
        history.set_order(&[Hash, Date, Commit]);
        history.toggle_column(Author);
        assert_eq!(history.columns(), [Hash, Date, Commit, Author], "shown again as the last one");
        // One that shows without a place goes after the others.
        history.set_order(&[Date, Commit]);
        assert_eq!(history.columns(), [Date, Commit, Author, Hash]);
        assert_eq!(log.columns(), [Commit, Author, Date]);
        assert!(log.toggle_column_entry("column.name.commit.signature"));
        assert_eq!(log.columns(), [Commit, Author, Date, LogColumn::Signature]);
    }
}
