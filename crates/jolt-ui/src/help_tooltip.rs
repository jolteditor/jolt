// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ide/HelpTooltip.kt
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java
// - platform/platform-impl/src/com/intellij/ide/IdeTooltipManager.kt

use crate::{
    ActiveTheme, Insets,
    tool_window_balloon::{FADE_CYCLE, FADE_FRAMES},
};
use gpui::{Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px};
use std::time::Duration;

// registry.properties: ide.tooltip.initialDelay and ide.helptooltip.regular.dismissDelay
pub(crate) const DELAY: Duration = Duration::from_millis(1200);
const DISMISS: Duration = Duration::from_millis(10000);

pub(crate) struct Help {
    label: SharedString,
    opacity: f32,
}
impl Help {
    pub(crate) fn new(label: SharedString, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            for frame in 1..=FADE_FRAMES {
                cx.background_executor().timer(FADE_CYCLE / FADE_FRAMES).await;
                if this
                    .update(cx, |tip, cx| {
                        tip.opacity = frame as f32 / FADE_FRAMES as f32;
                        cx.notify()
                    })
                    .is_err()
                {
                    return;
                }
            }
            cx.background_executor().timer(DISMISS - FADE_CYCLE).await;
            let _ = this.update(cx, |tip, cx| {
                tip.opacity = 0.;
                cx.notify()
            });
        })
        .detach();
        Self { label, opacity: 0. }
    }
}
impl Render for Help {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().opacity(self.opacity).child(panel(self.label.clone(), window, cx))
    }
}

/// A help tooltip with a title alone (`HelpTooltip.setTitle`), as it paints once shown.
pub fn panel(label: SharedString, window: &Window, cx: &gpui::App) -> gpui::Div {
    let t = cx.theme();
    // The label's width as Swing measures it (integer glyph advances), which sizes the window.
    let font = crate::fonts::ui_font(&t.ui_font_family);
    let width = crate::text_metrics::java_string_width(&label, &font, t.ui_font_size, window);
    let insets = t.defaults().insets("HelpTooltip.smallTextBorderInsets").unwrap_or(Insets::new(8, 12, 9, 12));
    let bg = t.color_chain(&["ToolTip.background", "Popup.background"], 0x26282C);
    // The window's border is drawn over the content, so it takes a pixel of the insets.
    let (frame, border) = crate::popup_menu::popup_frame(bg, cx);
    frame
        .pt(px(insets.top as f32 - border))
        .pb(px(insets.bottom as f32 - border))
        .pl(px(insets.left as f32 - border))
        .pr(px(insets.right as f32 - border))
        .font(crate::fonts::ui_font(&t.ui_font_family))
        .text_size(t.ui_font_size)
        .text_color(t.color_chain(&["ToolTip.foreground", "Label.foreground"], 0xDFE1E5))
        .whitespace_nowrap()
        .child(div().w(width).child(label))
}

/// The delayed help tooltip shared by toolbar buttons and status widgets.
pub fn with_help<T: gpui::StatefulInteractiveElement>(element: T, text: impl Into<SharedString>) -> T {
    use gpui::AppContext as _;
    let text = text.into();
    element.tooltip_show_delay(DELAY).tooltip(move |_, cx| {
        let label = text.clone();
        cx.new(|cx| Help::new(label, cx)).into()
    })
}
