// Copyright 2000-2019 JetBrains s.r.o. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/openapi/ui/MultiLineLabelUI.java.

//! A label whose text has several lines, one under the other as far apart as the font is high.

use gpui::{
    App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString, Size, Styled as _, Window, div,
    px, size,
};

use crate::ActiveTheme as _;
use crate::text_metrics::{FontMetrics, java_string_width};

#[derive(Clone, IntoElement)]
pub struct MultiLineLabel {
    lines: Vec<SharedString>,
}

fn metrics(cx: &App) -> FontMetrics {
    let theme = cx.theme();
    FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx)
}

impl MultiLineLabel {
    pub fn new(text: &str) -> Self {
        Self { lines: text.lines().map(|line| SharedString::from(line.to_owned())).collect() }
    }

    /// `computeMultiLineDimension`.
    pub fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let width = |line: &SharedString| f32::from(java_string_width(line, &font, theme.ui_font_size, window));
        size(self.lines.iter().map(width).fold(0., f32::max), (metrics(cx).height as usize * self.lines.len()) as f32)
    }
}

impl RenderOnce for MultiLineLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let own = self.preferred_size(window, cx);
        let (metrics, color) = (metrics(cx), cx.theme().color_or("Label.foreground", 0xD1D3D9));
        let lines = self.lines.into_iter().enumerate().map(move |(index, line)| {
            div()
                .absolute()
                .left_0()
                .top(metrics.top_for_baseline(index as i32 * metrics.height + metrics.ascent))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(color)
                .child(line)
        });
        div().flex_none().relative().w(px(own.width)).h(px(own.height)).children(lines).debug_selector(|| "multi-line-label".into())
    }
}
