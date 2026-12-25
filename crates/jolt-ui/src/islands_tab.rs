// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsTabPainter.kt.

//! `IslandsTabPainter.paintTab`: the rounded rectangle under a tab in the Islands themes, for the
//! editor tabs and the content tabs of tool window headers alike.

use gpui::{Div, Hsla, Pixels, Styled, div, prelude::*, px};

use crate::Theme;
use crate::color_util::alpha_blending;
use crate::current_theme::editor_tabs;
use crate::hover::Hover;

/// `COLOR_TAB_ALPHA`: how much of a file's color a tab that isn't both selected and active takes.
const COLOR_TAB_ALPHA: f32 = 0.4;

/// The pill's vertical place in a tab label `height` tall, at the top of its container: at most
/// `pill_height` tall with at least `pill_min_v_offset` left above and below, its top rounded down.
/// Returns its top and height. `side` is for tabs placed at a side (`JBTabsPosition.isSide`).
pub fn pill_rows(height: Pixels, side: bool, theme: &Theme) -> (Pixels, Pixels) {
    let v_offset = (height - editor_tabs::pill_height(theme)).max(editor_tabs::pill_min_v_offset(theme, side));
    ((v_offset / 2.).floor(), height - v_offset)
}

/// `IslandsTabPainter.getEditorTabComposedBgColor`: what a tab's background looks like, opaque, which the end of its name fades to.
pub fn composed_background(active: bool, hovered: bool, selected: bool, color: Option<Hsla>, theme: &Theme) -> Hsla {
    let fill = editor_tabs::pill_colors(theme, active, hovered, selected).0.unwrap_or(gpui::transparent_black());
    let fill = match color {
        Some(color) if selected => {
            if active {
                color
            } else {
                color.alpha(COLOR_TAB_ALPHA)
            }
        }
        Some(color) => alpha_blending(fill, color),
        None => fill,
    };
    alpha_blending(fill, editor_tabs::background(theme))
}

/// The pill of a tab label `height` tall, filled and outlined for the tab's state, to put first in
/// the label (absolutely, `getHOffsetUnscaled` in from its sides). With `hover`, that of the label's group, it takes the hovered
/// colors.
///
/// `color` is the file's color (`TabInfo.tabColor`): it tints an unselected tab's fill, and fills
/// a smaller rectangle inside a selected tab's outline.
pub fn pill(height: Pixels, side: bool, active: bool, selected: bool, color: Option<Hsla>, hover: impl Into<Hover>, theme: &Theme) -> Div {
    let (top, pill_height) = pill_rows(height, side, theme);
    let h_offset = editor_tabs::pill_h_offset(theme, side);
    let (fill, border) = editor_tabs::pill_colors(theme, active, false, selected);
    let (hover_fill, hover_border) = editor_tabs::pill_colors(theme, active, true, selected);
    // `getColors(tabColor, ...)`.
    let tinted = |fill: Option<Hsla>| match color {
        Some(_) if selected => Some(editor_tabs::background(theme)),
        Some(color) => Some(alpha_blending(fill.unwrap_or(gpui::transparent_black()), color.alpha(COLOR_TAB_ALPHA))),
        None => fill,
    };
    let (fill, hover_fill) = (tinted(fill), tinted(hover_fill));
    // The outline, drawn over the fill's edge, takes a pixel of the room inside.
    let inner = color.filter(|_| selected).map(|color| {
        let offset = px(if theme.is_compact() { 2. } else { 3. });
        // The arcs are diameters (`RectanglePainter2D`): `innerArc = arc - offset - 2`.
        let radius = (editor_tabs::pill_radius(theme) - (offset + px(2.)) / 2.).max(px(0.));
        div()
            .absolute()
            .inset(offset - px(1.))
            .rounded(radius)
            // `getColoredTabBackground`.
            .bg(if active { color } else { color.alpha(COLOR_TAB_ALPHA) })
    });
    let pill = div()
        .absolute()
        .left(h_offset)
        .right(h_offset)
        .top(top)
        .h(pill_height)
        .rounded(editor_tabs::pill_radius(theme))
        .border_1()
        .border_color(border.unwrap_or(gpui::transparent_black()))
        .when_some(fill, |d, fill| d.bg(fill));
    let pill = hover.into().style(pill, move |s| {
        let s = s.border_color(hover_border.unwrap_or(gpui::transparent_black()));
        match hover_fill {
            Some(fill) => s.bg(fill),
            None => s,
        }
    });
    pill.children(inner)
}
