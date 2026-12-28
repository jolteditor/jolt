// Copyright 2000-2019 JetBrains s.r.o. Use of this source code is governed by the Apache 2.0 license that can be found in the LICENSE file.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/plugins/CountComponent.java.

//! A number in a pill (`CountComponent`), such as how many updates there are.

use gpui::{App, FontWeight, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _, Window, div, px};

use crate::ActiveTheme as _;
use crate::form::text_at;
use crate::text_metrics::{FontMetrics, TextSource, centered, java_string_width};

/// `getOvalHeight`, which is its corners' size too.
const HEIGHT: f32 = 14.;
/// `getOvalWidth`, for one digit and for more.
const WIDTHS: (f32, f32) = (16., 20.);

#[derive(IntoElement)]
pub struct Count(SharedString);

impl Count {
    pub fn new(count: usize) -> Self {
        Self(count.to_string().into())
    }

    fn pill(&self) -> f32 {
        if self.0.len() == 1 { WIDTHS.0 } else { WIDTHS.1 }
    }

    /// How far to the right the pill is (`getTextOffset`): these digits are narrower at their left.
    fn offset(&self) -> f32 {
        if matches!(self.0.as_ref(), "1" | "3" | "4") { 1. } else { 0. }
    }

    /// `UIUtil.FontSize.SMALL`, but for Windows.
    fn font_size(cx: &App) -> Pixels {
        let size = cx.theme().ui_font_size;
        if cfg!(target_os = "windows") { size } else { crate::fonts::small_font_size(size) }
    }

    fn text_width(&self, window: &impl TextSource, cx: &App) -> f32 {
        java_string_width(&self.0, &crate::fonts::ui_font(&cx.theme().ui_font_family), Self::font_size(cx), window).into()
    }

    pub fn size(&self, window: &impl TextSource, cx: &App) -> gpui::Size<f32> {
        let metrics = FontMetrics::new(&cx.theme().ui_font_family, Self::font_size(cx), FontWeight::NORMAL, cx);
        gpui::size(self.text_width(window, cx).max(self.offset() + self.pill()), (metrics.height as f32).max(HEIGHT))
    }
}

impl RenderOnce for Count {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (size, text_width) = (self.size(window, cx), self.text_width(window, cx));
        let theme = cx.theme();
        let color = |key, light: u32, dark: u32| theme.color_or(key, if theme.is_dark() { dark } else { light });
        let foreground = color("Counter.foreground", 0xFFFFFF, 0x3E434D);
        let background = theme.color_opt("Counter.background").unwrap_or_else(|| gpui::rgba(0x9AA7B0CC).into());
        let font_size = Self::font_size(cx);
        let metrics = FontMetrics::new(&theme.ui_font_family, font_size, FontWeight::NORMAL, cx);
        let baseline = metrics.label_baseline(0, size.height as i32);
        let text = text_at(self.0.clone(), centered(size.width, text_width), baseline, font_size, foreground, cx);
        let left = self.offset() + ((size.width - self.pill()) as i32 / 2) as f32;
        let top = ((size.height - HEIGHT) as i32 / 2) as f32;
        // What is outside of it isn't drawn.
        div()
            .relative()
            .flex_none()
            .overflow_hidden()
            .w(px(size.width))
            .h(px(size.height))
            .child(div().absolute().left(px(left)).top(px(top)).w(px(self.pill())).h(px(HEIGHT)).rounded(px(HEIGHT / 2.)).bg(background))
            .child(text)
    }
}
