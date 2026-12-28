// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesTreeCellRenderer.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/CommitLegendPanel.kt

//! Parts of the changes trees and the panels around them: a node's inclusion check box before its
//! text (`ChangesTreeCellRenderer`), and the legend of what an operation takes
//! (`CommitLegendComponent`).

use gpui::{AnyElement, App, InteractiveElement as _, IntoElement, StatefulInteractiveElement as _, Window};
use jolt_git::FileStatus;
use jolt_ui::ActiveTheme;
pub(crate) use jolt_ui::checkbox_tree::CHECKBOX_WIDTH;
use jolt_ui::checkbox_tree::checkbox_cell;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::current_theme::window as window_theme;

use crate::file_statuses::status_color;

/// `CommitLegendComponent`'s separator.
const SEPARATOR: &str = "   ";

/// A changes tree cell with its inclusion check box: checked when the node's files are all
/// included, empty when none are, the third state between. A click toggles it, whose press selects the row like any other
/// (`ChangesTree.installCheckBoxClickHandler`). A double click toggles it twice and, unless `folds`, does nothing else
/// (`ChangesTreeHandlers.MyDoubleClickListener`).
pub(crate) fn inclusion_cell(
    included: Option<bool>,
    cell: ColoredCell,
    row_height: f32,
    folds: bool,
    on_toggle: impl Fn(&mut App) + 'static,
) -> AnyElement {
    checkbox_cell(included, true, cell, row_height, |checkbox| {
        checkbox
            .id("inclusion")
            .on_mouse_down(gpui::MouseButton::Left, move |event, _, cx| {
                if event.click_count > 1 && !folds {
                    cx.stop_propagation();
                }
            })
            .on_click(move |_, _, cx| on_toggle(cx))
            .into_any_element()
    })
}

/// What an operation takes, by kind of change (`ChangeInfoCalculator`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LegendCounts {
    pub added: usize,
    pub modified: usize,
    pub deleted: usize,
    pub unversioned: usize,
}

/// `CommitLegendComponent`: "1 added   2 modified   3 deleted", each in its status color, or
/// compact ("+1   *2   -3") when the full text is wider than `available`. Nothing when there is
/// nothing to count.
pub(crate) fn legend_fragments(counts: LegendCounts, available: Option<f32>, window: &Window, cx: &App) -> Vec<Fragment> {
    let theme = cx.theme();
    let added = match (counts.added, counts.unversioned) {
        (0, 0) => String::new(),
        (new, 0) | (0, new) => format_int(new),
        (new, unversioned) => format!("{}+{}", format_int(new), format_int(unversioned)),
    };
    let number = |count: usize| if count > 0 { format_int(count) } else { String::new() };
    let chunks = [
        (added, "added", "+", FileStatus::Added),
        (number(counts.modified), "modified", "*", FileStatus::Modified),
        (number(counts.deleted), "deleted", "-", FileStatus::Deleted),
    ];
    let chunks: Vec<_> = chunks.into_iter().filter(|(value, ..)| !value.is_empty()).collect();
    let full: Vec<String> = chunks.iter().map(|(value, label, ..)| format!("{value} {label}")).collect();
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let full_width = f32::from(jolt_ui::text_metrics::java_string_width(&full.join(SEPARATOR), &font, theme.ui_font_size, window));
    let compact = available.is_some_and(|available| full_width > available);
    let foreground = window_theme::foreground(theme);
    let mut texts = Vec::new();
    for (i, (value, label, compact_label, status)) in chunks.into_iter().enumerate() {
        if i > 0 {
            texts.push(Fragment::new(SEPARATOR, foreground));
        }
        let text = if compact { format!("{compact_label}{value}") } else { format!("{value} {label}") };
        texts.push(Fragment::new(text, status_color(Some(status), theme)));
    }
    texts
}

pub(crate) use jolt_ui::strings::format_int;
