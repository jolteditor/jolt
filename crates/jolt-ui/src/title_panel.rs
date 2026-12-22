// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/ui/src/com/intellij/ui/TitlePanel.java
// - platform/platform-impl/src/com/intellij/ui/popup/AbstractPopup.java (the caption)

//! A popup's title (`TitlePanel` as `setPopupTitle` sets it up in the New UI): the title in bold,
//! centered between the header's side insets as a `JLabel` centers it, under its top inset.

use gpui::{App, Div, FontWeight, ParentElement, SharedString, Styled, Window, div, px};

use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics};

/// `Popup.Header.insets`.
const TOP: i32 = 12;
const BOTTOM: i32 = 10;
const SIDE: i32 = 10;
/// The label's gap after an icon, which `JLabel` keeps even for an empty one.
const ICON_GAP: i32 = 4;

pub struct TitlePanel {
    title: SharedString,
    /// Popups built by `ComponentPopupBuilder` give the title `EmptyIcon.ICON_0`, which takes no
    /// room but adds the label's icon gap; list popups give it none.
    empty_icon: bool,
    active: bool,
}

impl TitlePanel {
    pub fn new(title: impl Into<SharedString>, empty_icon: bool) -> Self {
        Self { title: title.into(), empty_icon, active: true }
    }

    /// `setActive`: whether the popup's window is the active one.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    fn bold(cx: &App) -> (gpui::Font, FontMetrics) {
        let theme = cx.theme();
        let font = gpui::Font { weight: FontWeight::BOLD, ..crate::fonts::ui_font(&theme.ui_font_family) };
        (font, FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::BOLD, cx))
    }

    /// The header's height: the label's insets around a line of the bold font.
    pub fn height(cx: &App) -> f32 {
        (TOP + Self::bold(cx).1.height + BOTTOM) as f32
    }

    fn label_width(&self, window: &Window, cx: &App) -> i32 {
        let (font, _) = Self::bold(cx);
        let text = f32::from(java_string_width(&self.title, &font, cx.theme().ui_font_size, window)) as i32;
        text + if self.empty_icon { ICON_GAP } else { 0 }
    }

    /// The width the title asks of its popup.
    pub fn preferred_width(&self, window: &Window, cx: &App) -> f32 {
        (2 * SIDE + self.label_width(window, cx)) as f32
    }

    /// The header, `width` wide.
    pub fn render(self, width: f32, window: &Window, cx: &App) -> Div {
        let (_, metrics) = Self::bold(cx);
        let height = TOP + metrics.height + BOTTOM;
        // `SwingUtilities.layoutCompoundLabel`: the icon and text, as one, centered in the view,
        // each half taken as an integer.
        let view = width as i32 - 2 * SIDE;
        let gap = if self.empty_icon { ICON_GAP } else { 0 };
        let x = SIDE + gap + view / 2 - self.label_width(window, cx) / 2;
        // `JBUI.CurrentTheme.Popup.headerForeground`.
        let color = if self.active {
            cx.theme().color_chain(&["Popup.Header.activeForeground", "Label.foreground"], 0xD1D3D9)
        } else {
            cx.theme().color_chain(&["Popup.Header.inactiveForeground", "Label.disabledForeground"], 0x5A5D63)
        };
        div().h(px(height as f32)).w(px(width)).relative().child(
            div()
                .absolute()
                .left(px(x as f32))
                .top(metrics.top_for_baseline(metrics.label_baseline(TOP, metrics.height)))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .font_weight(FontWeight::BOLD)
                .text_color(color)
                .child(self.title),
        )
    }
}
