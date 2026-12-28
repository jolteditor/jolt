// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/components/JBLabel.java.

//! A label whose text is HTML: with line breaks, bold parts and code in it.

use gpui::{App, IntoElement, RenderOnce, SharedString, Size, Window, size};

use crate::ActiveTheme as _;
use crate::documentation_pane::HtmlLabel;

#[derive(Clone, IntoElement)]
pub struct RichLabel {
    html: SharedString,
    /// The room it has, in which it wraps; none leaves it as wide as its text is.
    width: Option<f32>,
}

impl RichLabel {
    pub fn new(html: impl Into<SharedString>) -> Self {
        Self { html: html.into(), width: None }
    }

    pub fn within(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    fn html(&self, cx: &App) -> HtmlLabel {
        let theme = cx.theme();
        let html = self.html.trim_start_matches("<html>").trim_end_matches("</html>");
        HtmlLabel::new(html, theme.ui_font_size, theme.color_or("Label.foreground", 0xD1D3D9), cx)
    }

    /// The width of its longest line, and the height it has in its room.
    pub fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        let html = self.html(cx);
        // `SwingUtilities.layoutCompoundLabel` leaves out the fraction.
        let width = html.natural_width(window, cx).floor();
        size(width, html.place(self.width.map_or(width, |room| room.min(width)), window, cx).size.height.floor())
    }

    /// The width of its longest word: it wraps in less room than it wants.
    pub fn least_width(&self, window: &Window, cx: &App) -> f32 {
        self.html(cx).least_width(window, cx)
    }
}

impl RenderOnce for RichLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let html = self.html(cx);
        let width = html.natural_width(window, cx).floor();
        html.place(self.width.map_or(width, |room| room.min(width)), window, cx).render(cx)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn wraps_in_less_room_than_it_wants(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window().clone();
        cx.update(|window, cx| {
            let line = RichLabel::new("<html>one <b>two</b> <code>three</code></html>");
            let own = line.preferred_size(window, cx);
            let two = RichLabel::new("<html>one <b>two</b> <code>three</code><br/> four</html>").preferred_size(window, cx);
            assert_eq!(two.height, 2. * own.height);
            assert!(line.least_width(window, cx) < own.width);
            let wrapped = line.clone().within(line.least_width(window, cx).ceil()).preferred_size(window, cx);
            assert!(wrapped.height >= 2. * own.height && wrapped.width == own.width);
        });
    }
}
