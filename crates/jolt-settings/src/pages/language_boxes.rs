// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/configurable/StickyLinesConfigurableUI.kt
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/BreadcrumbsConfigurableUI.kt

//! The check boxes for languages on the pages of what an editor shows by its file's language.

use gpui::{App, Context, SharedString, Window};
use jolt_syntax::Language;
use jolt_ui::checkbox::{CheckBox, RadioGroup};
use jolt_ui::strings::natural_compare;

use crate::form::{COLUMNS_GAP, Cell, Row};

/// The languages by their names.
pub(super) fn sorted(languages: impl Iterator<Item = &'static Language>) -> Vec<&'static Language> {
    let mut languages: Vec<_> = languages.collect();
    languages.sort_by(|a, b| natural_compare(a.display_name(), b.display_name()));
    languages
}

/// A check box, or a radio button of `group`, that sets something of its page.
pub(super) fn check<P: 'static>(
    id: &'static str,
    text: SharedString,
    group: Option<&RadioGroup>,
    (checked, enabled): (bool, bool),
    set: impl Fn(&mut P, bool) + 'static,
    window: &Window,
    cx: &mut Context<P>,
) -> Cell {
    let width = CheckBox::width(&text, window, cx);
    let page = cx.weak_entity();
    let check = match group {
        Some(group) => CheckBox::radio(id, text.clone(), checked).in_group(group),
        None => CheckBox::new(id, text.clone(), checked),
    };
    let check = check.enabled(enabled).on_toggle(move |checked, _, cx| {
        page.update(cx, |page, cx| {
            set(page, checked);
            cx.notify();
        })
        .ok();
    });
    Cell::checkbox(check, width).searchable(text)
}

/// The boxes down three columns of one grid (`RowLayout.PARENT_GRID`).
pub(super) fn columns(boxes: Vec<Cell>, window: &mut Window, cx: &mut App) -> Cell {
    let rows = boxes.len().div_ceil(3).max(1);
    let mut columns: Vec<Vec<Cell>> = Vec::new();
    for (index, cell) in boxes.into_iter().enumerate() {
        if index % rows == 0 {
            columns.push(Vec::new());
        }
        columns.last_mut().expect("a column").push(cell);
    }
    for column in &mut columns {
        let widest = column.iter().map(|cell| cell.width).fold(0., f32::max);
        for cell in column {
            cell.right_gap = Some(widest - cell.width + COLUMNS_GAP);
        }
    }
    let mut columns: Vec<_> = columns.into_iter().map(Vec::into_iter).collect();
    let row = || Some(columns.iter_mut().filter_map(Iterator::next).collect::<Vec<_>>()).filter(|cells| !cells.is_empty());
    Cell::panel(std::iter::from_fn(row).map(Row::new).collect(), None, window, cx)
}
