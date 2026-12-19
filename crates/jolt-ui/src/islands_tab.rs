// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsTabPainter.kt.

//! `IslandsTabPainter.paintTab`: the rounded rectangle under a tab in the Islands themes, for the
//! editor tabs and the content tabs of tool window headers alike.

use gpui::{Div, Pixels, SharedString, Styled, div, prelude::*};

use crate::Theme;
use crate::current_theme::editor_tabs;

/// The pill's vertical place in a tab label `height` tall, at the top of its container: at most
/// `pill_height` tall with at least `pill_min_v_offset` left above and below, its top rounded down.
/// Returns its top and height. `side` is for tabs placed at a side (`JBTabsPosition.isSide`).
pub fn pill_rows(height: Pixels, side: bool, theme: &Theme) -> (Pixels, Pixels) {
    let v_offset = (height - editor_tabs::pill_height(theme)).max(editor_tabs::pill_min_v_offset(theme, side));
    ((v_offset / 2.).floor(), height - v_offset)
}

/// The pill of a tab label `height` tall, filled and outlined for the tab's state, to put first in
/// the label (absolutely, `getHOffsetUnscaled` in from its sides). With the mouse over `group`, the
/// label's group, it takes the hovered colors.
pub fn pill(height: Pixels, side: bool, active: bool, selected: bool, group: SharedString, theme: &Theme) -> Div {
    let (top, pill_height) = pill_rows(height, side, theme);
    let h_offset = editor_tabs::pill_h_offset(theme, side);
    let (fill, border) = editor_tabs::pill_colors(theme, active, false, selected);
    let (hover_fill, hover_border) = editor_tabs::pill_colors(theme, active, true, selected);
    div()
        .absolute()
        .left(h_offset)
        .right(h_offset)
        .top(top)
        .h(pill_height)
        .rounded(editor_tabs::pill_radius(theme))
        .border_1()
        .border_color(border.unwrap_or(gpui::transparent_black()))
        .when_some(fill, |d, fill| d.bg(fill))
        .group_hover(group, move |s| {
            let s = s.border_color(hover_border.unwrap_or(gpui::transparent_black()));
            match hover_fill {
                Some(fill) => s.bg(fill),
                None => s,
            }
        })
}
