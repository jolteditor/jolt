// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/components/Badge.kt.

//! A word in a pill, such as "Beta".

use gpui::{App, FontWeight, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div, px};

use crate::text_metrics::{FontMetrics, java_string_width};
use crate::{ActiveTheme as _, form::text_at};

const HEIGHT: f32 = 16.;
const PADDING: f32 = 6.;

#[derive(IntoElement)]
pub struct Badge(SharedString);

impl Badge {
    /// `Badge.beta`, `ColorType.PURPLE_SECONDARY`, with IdeBundle's `badge.text.beta`.
    pub fn beta(text: impl Into<SharedString>) -> Self {
        Self(text.into())
    }

    /// `getIconWidth`.
    pub fn width(&self, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let (font, size) = (crate::fonts::ui_font(&theme.ui_font_family), crate::fonts::small_font_size(theme.ui_font_size));
        f32::from(java_string_width(&self.0, &font, size, window)) + 2. * PADDING
    }
}

impl RenderOnce for Badge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let width = self.width(window, cx);
        let theme = cx.theme();
        let (foreground, background) = if theme.is_dark() { (0xE2DBFC, 0x574092) } else { (0x6C4EBB, 0x8060DB) };
        let size = crate::fonts::small_font_size(theme.ui_font_size);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        let baseline = (HEIGHT as i32 + metrics.ascent - metrics.descent) / 2;
        let foreground = theme.color_or("Badge.purpleSecondaryForeground", foreground);
        div()
            .flex_none()
            .relative()
            .w(px(width))
            .h(px(HEIGHT))
            .rounded(px(HEIGHT / 2.))
            .bg(theme.color_or("Badge.purpleSecondaryBackground", background))
            .child(text_at(self.0, PADDING, baseline, size, foreground, cx))
    }
}
