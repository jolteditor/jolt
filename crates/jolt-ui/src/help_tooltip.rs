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
    shortcut: Option<SharedString>,
    opacity: f32,
}
impl Help {
    pub(crate) fn new(label: SharedString, cx: &mut Context<Self>) -> Self {
        Self::with_shortcut(label, None, cx)
    }

    pub(crate) fn with_shortcut(label: SharedString, shortcut: Option<SharedString>, cx: &mut Context<Self>) -> Self {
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
        Self { label, shortcut, opacity: 0. }
    }
}
impl Render for Help {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().opacity(self.opacity).child(panel_with_shortcut(self.label.clone(), self.shortcut.clone(), window, cx))
    }
}

/// A help tooltip with a title alone (`HelpTooltip.setTitle`), as it paints once shown.
pub fn panel(label: SharedString, window: &Window, cx: &gpui::App) -> gpui::Div {
    panel_with_shortcut(label, None, window, cx)
}

/// A help tooltip with a title and its shortcut (`HelpTooltip.setShortcut`): the title's HTML
/// gets two non-breaking spaces and the shortcut in `ToolTip.shortcutForeground`
/// (`getShortcutAsHtml`).
pub fn panel_with_shortcut(label: SharedString, shortcut: Option<SharedString>, window: &Window, cx: &gpui::App) -> gpui::Div {
    let t = cx.theme();
    let text = match &shortcut {
        Some(shortcut) => format!("{label}\u{a0}\u{a0}{shortcut}"),
        None => label.to_string(),
    };
    // The label's width as Swing measures it (integer glyph advances), which sizes the window.
    let font = crate::fonts::ui_font(&t.ui_font_family);
    let width = crate::text_metrics::java_string_width(&text, &font, t.ui_font_size, window);
    let shortcut_color = t.color_or("ToolTip.shortcutForeground", if t.is_dark() { 0x999999 } else { 0x787878 });
    let label: gpui::AnyElement = match shortcut {
        Some(shortcut) => {
            div().flex().child(format!("{label}\u{a0}\u{a0}")).child(div().text_color(shortcut_color).child(shortcut)).into_any_element()
        }
        None => label.into_any_element(),
    };
    let insets = t.defaults().insets("HelpTooltip.smallTextBorderInsets").unwrap_or(Insets::new(8, 12, 9, 12));
    let bg = t.color_chain(&["ToolTip.background", "Popup.background"], 0x26282C);
    // The window's border is drawn over the content, so it takes a pixel of the insets. Its corners
    // are a tooltip's (`PopupCornerType.RoundedTooltip`: `ToolTip.borderCornerRadius`).
    let radius = t.int("ToolTip.borderCornerRadius", 4) as f32;
    let (frame, border) = crate::popup_menu::popup_frame_with_radius(bg, radius, cx);
    frame
        .pt(px(insets.top as f32 - border))
        .pb(px(insets.bottom as f32 - border))
        .pl(px(insets.left as f32 - border))
        .pr(px(insets.right as f32 - border))
        .font(crate::fonts::ui_font(&t.ui_font_family))
        .text_size(t.ui_font_size)
        .text_color(t.color_chain(&["ToolTip.foreground", "Label.foreground"], 0xDFE1E5))
        .whitespace_nowrap()
        // A Swing label: as high as the font (`FontMetrics.getHeight`), its baseline at the ascent.
        .child({
            let metrics = crate::FontMetrics::new(&t.ui_font_family, t.ui_font_size, gpui::FontWeight::NORMAL, cx);
            div().relative().w(width).h(px(metrics.height as f32)).child(
                div().absolute().left_0().top(metrics.top_for_baseline(metrics.ascent)).line_height(metrics.line_height()).child(label),
            )
        })
}

/// [`with_help`] with a shortcut after the title (`HelpTooltip.setShortcut`).
pub fn with_help_shortcut<T: gpui::StatefulInteractiveElement>(
    element: T,
    text: impl Into<SharedString>,
    shortcut: Option<SharedString>,
) -> T {
    use gpui::AppContext as _;
    let text = text.into();
    element.tooltip_show_delay(DELAY).tooltip(move |_, cx| {
        let (label, shortcut) = (text.clone(), shortcut.clone());
        cx.new(|cx| Help::with_shortcut(label, shortcut, cx)).into()
    })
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
