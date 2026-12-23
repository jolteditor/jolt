// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/TitledSeparator.java
// - platform/platform-api/src/com/intellij/ui/border/IdeaTitledBorder.java

//! A group's title (`TitledSeparator`): the label, then a line from 6 pixels after it to the right
//! edge, centered on the label below a 2 pixel inset; 7 pixels above and 5 below.

use gpui::{App, Div, FontWeight, ParentElement, SharedString, Styled, Window, div, px};

use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics};

pub const TOP_INSET: f32 = 7.;
pub const BOTTOM_INSET: f32 = 5.;
/// The line's gap after the label.
pub const SEPARATOR_LEFT_INSET: f32 = 6.;
/// The separator's inset above, which shifts the line's centering on the label.
const SEPARATOR_TOP_INSET: i32 = 2;
/// A horizontal `JSeparator`'s preferred height; its line is its second row.
const SEPARATOR_HEIGHT: i32 = 3;

/// `UIUtil.DEFAULT_VGAP`.
const DEFAULT_VGAP: f32 = 4.;
/// `IdeBorderFactory.TITLED_BORDER_INDENT` and `TITLED_BORDER_BOTTOM_INSET`.
const BORDER_INDENT: f32 = 20.;
const BORDER_BOTTOM: f32 = 10.;

pub struct TitledSeparator {
    title: SharedString,
}

impl TitledSeparator {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self { title: title.into() }
    }

    fn metrics(cx: &App) -> FontMetrics {
        let theme = cx.theme();
        FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx)
    }

    pub fn height(cx: &App) -> f32 {
        TOP_INSET + Self::metrics(cx).height as f32 + BOTTOM_INSET
    }

    /// Where the line is below the label's top: the separator centered in the label's row under
    /// its top inset (`GridBagLayout`), then its line a row in.
    pub fn line_offset(cx: &App) -> f32 {
        let label = Self::metrics(cx).height;
        (SEPARATOR_TOP_INSET + (label - SEPARATOR_TOP_INSET - SEPARATOR_HEIGHT) / 2 + 1) as f32
    }

    /// The separator, `width` wide.
    pub fn render(self, width: f32, window: &Window, cx: &App) -> Div {
        self.render_with_line(Self::line_offset(cx), width, window, cx)
    }

    /// The insets of a border with this title (`IdeaTitledBorder.getBorderInsets`), from the top, left and bottom.
    pub fn border_insets(cx: &App) -> (f32, f32, f32) {
        let label = Self::metrics(cx).height as f32;
        (label + DEFAULT_VGAP + BOTTOM_INSET + TOP_INSET, BORDER_INDENT, BORDER_BOTTOM)
    }

    /// The title at the top of a border `width` wide, the line where `IdeaTitledBorder.paintBorder` has it.
    pub fn render_border(self, width: f32, window: &Window, cx: &App) -> Div {
        self.render_with_line((Self::metrics(cx).height / 2) as f32, width, window, cx)
    }

    fn render_with_line(self, line_offset: f32, width: f32, window: &Window, cx: &App) -> Div {
        let theme = cx.theme();
        let metrics = Self::metrics(cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let label_width = f32::from(java_string_width(&self.title, &font, theme.ui_font_size, window));
        let line_x = label_width + SEPARATOR_LEFT_INSET;
        div()
            .relative()
            .w(px(width))
            .h(px(Self::height(cx)))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(metrics.top_for_baseline(metrics.label_baseline(TOP_INSET as i32, metrics.height)))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                    .child(self.title),
            )
            .child(
                div()
                    .absolute()
                    .left(px(line_x))
                    .top(px(TOP_INSET + line_offset))
                    .w(px((width - line_x).max(0.)))
                    .h(px(1.))
                    .bg(theme.color_or("Group.separatorColor", 0x33353B)),
            )
    }
}
