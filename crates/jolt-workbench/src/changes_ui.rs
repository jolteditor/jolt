// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesTreeCellRenderer.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/CommitLegendPanel.kt

//! Parts of the changes trees and the panels around them: a node's inclusion check box before its
//! text (`ChangesTreeCellRenderer`), and the legend of what an operation takes
//! (`CommitLegendComponent`).

use gpui::{AnyElement, App, InteractiveElement as _, IntoElement, ParentElement, Styled, Window, div, px};
use jolt_git::FileStatus;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::current_theme::window as window_theme;
use jolt_ui::{ActiveTheme, icon};

use crate::commit_view::status_color;

/// The inclusion check box's width in a row (`ThreeStateCheckBox`).
pub(crate) const CHECKBOX_WIDTH: f32 = 24.;

/// `CommitLegendComponent`'s separator.
const SEPARATOR: &str = "   ";

/// A changes tree cell with its inclusion check box: checked when the node's files are all
/// included, empty when none are, the third state between. The box takes the press
/// (`CheckboxTreeHelper`), so the row keeps its selection, and toggles on release.
pub(crate) fn inclusion_cell(
    included: Option<bool>,
    cell: ColoredCell,
    row_height: f32,
    on_toggle: impl Fn(&mut App) + 'static,
) -> AnyElement {
    let checkbox_icon = match included {
        Some(true) => "dark/checkBoxSelected.svg",
        Some(false) => "dark/checkBox.svg",
        None => "dark/checkBoxIndeterminateSelected.svg",
    };
    div()
        .relative()
        .size_full()
        .child(
            div()
                .absolute()
                .left_0()
                .top(px((row_height - jolt_ui::checkbox::ICON_SIZE) / 2.))
                .size(px(jolt_ui::checkbox::ICON_SIZE))
                .child(icon(checkbox_icon).size(px(jolt_ui::checkbox::ICON_SIZE)))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_up(gpui::MouseButton::Left, move |_, _, cx| on_toggle(cx)),
        )
        .child(div().absolute().top_0().bottom_0().left(px(CHECKBOX_WIDTH)).right_0().child(cell))
        .into_any_element()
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
