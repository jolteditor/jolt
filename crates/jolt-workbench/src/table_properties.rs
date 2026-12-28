// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/ToggleLogColumnsActionGroup.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/ShowDiffPreviewAction.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/ChangeDiffPreviewLocationActions.kt

//! Gives a table of commits, the log's or a file history's, the look that is kept for it, and has the toggles of its columns and of
//! the layout around it.

use gpui::{App, Entity};
use jolt_settings::log_properties::SHOW_FILE_NAMES;
use jolt_settings::{LogColumn, LogProperties};
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::ActionTexts;

use crate::changes_tree::toggle_entry;
use crate::commit_table::CommitTable;
use crate::main_menu::{log_message, message};

pub(crate) const SHOW_DETAILS: &str = "Vcs.Log.ShowDetailsAction";
pub(crate) const SHOW_DIFF_PREVIEW: &str = "Vcs.Log.ShowDiffPreview";
pub(crate) const PREVIEW_LOCATION: &str = "Vcs.Log.Diff.Preview.Location";
pub(crate) const PREVIEW_TO_THE_BOTTOM: &str = "Vcs.Log.MoveDiffPreviewToBottom";
pub(crate) const PREVIEW_TO_THE_RIGHT: &str = "Vcs.Log.MoveDiffPreviewToRight";

/// The layout's part of a view's options (`Vcs.Log.LayoutConfiguration`). The places of the comparison are only there with it.
pub(crate) fn layout_entries(shows_details: bool, shows_preview: bool, cx: &App) -> Vec<ListEntry> {
    let text = |id: &str| ActionTexts::text(id, None, cx).unwrap_or_default();
    let mut entries = vec![
        ListEntry::Header(log_message("group.Vcs.Log.LayoutConfiguration.separator.text", &[], cx)),
        toggle_entry(SHOW_DETAILS, text(SHOW_DETAILS), shows_details, cx),
        toggle_entry(SHOW_DIFF_PREVIEW, text(SHOW_DIFF_PREVIEW), shows_preview, cx),
    ];
    if shows_preview {
        entries.push(ListEntry::Item(ListItem::new(PREVIEW_LOCATION, text(PREVIEW_LOCATION)).submenu(true)));
    }
    entries
}

/// The places of the comparison (`Vcs.Log.Diff.Preview.Location`).
pub(crate) fn location_entries(at_the_bottom: bool, cx: &App) -> Vec<ListEntry> {
    let entry = |id: &'static str, on: bool| toggle_entry(id, ActionTexts::text(id, None, cx).unwrap_or_default(), on, cx);
    vec![entry(PREVIEW_TO_THE_BOTTOM, at_the_bottom), entry(PREVIEW_TO_THE_RIGHT, !at_the_bottom)]
}

/// The toggles of the columns.
pub(crate) fn column_entries(properties: &LogProperties, cx: &App) -> Vec<ListEntry> {
    let entry = |column: LogColumn| {
        let (bundle, name) = column.name();
        toggle_entry(column.id(), message(bundle, name, &[], cx), properties.is_visible(column), cx)
    };
    LogColumn::OPTIONAL.map(entry).into()
}

/// Turns over the column whose toggle has this id, if it is one.
pub(crate) fn toggle_column(properties: &LogProperties, id: &str) -> bool {
    let column = LogColumn::by_id(id);
    if let Some(column) = column {
        properties.show_column(column, !properties.is_visible(column));
    }
    column.is_some()
}

/// Has the table look as kept.
pub(crate) fn apply(properties: &LogProperties, table: &Entity<CommitTable>, cx: &mut App) {
    let widths = LogColumn::ALL.into_iter().filter_map(|column| Some((column, properties.width(column)?))).collect();
    let (columns, path_names) = (properties.columns(), properties.is_on(SHOW_FILE_NAMES));
    table.update(cx, |table, cx| {
        table.set_column_widths(widths);
        table.set_columns(columns, cx);
        table.set_path_names(path_names, cx);
    });
}

/// Keeps the look that the mouse gave the table.
pub(crate) fn keep(properties: &LogProperties, table: &CommitTable) {
    properties.set_order(table.columns());
    properties.turn(SHOW_FILE_NAMES, table.shows_path_names());
    for column in LogColumn::ALL {
        properties.set_width(column, table.column_widths().get(&column).copied());
    }
}
