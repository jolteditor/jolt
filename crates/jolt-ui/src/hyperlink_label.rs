// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/HyperlinkLabel.java
// - platform/platform-api/src/com/intellij/ui/HighlightableComponent.java

//! A link that is a component of highlighted text (`HyperlinkLabel`), as banners show: the text
//! has two pixels on each side, and its underline is two pixels below the baseline.

use gpui::{
    App, ClickEvent, ElementId, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::text_metrics::java_string_width;
use crate::{ActiveTheme as _, FontMetrics};

/// `getTextOffset` without an icon, and as much after the text (`getPreferredSize`).
const TEXT_OFFSET: f32 = 2.;
/// From the baseline to the underline (`paintComponent`).
const UNDERLINE_OFFSET: i32 = 2;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct HyperlinkLabel {
    id: ElementId,
    text: SharedString,
    on_click: Option<ClickHandler>,
}

impl HyperlinkLabel {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self { id: id.into(), text: text.into(), on_click: None }
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// Its preferred width.
    pub fn width(text: &str, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        f32::from(java_string_width(text, &font, theme.ui_font_size, window)) + 2. * TEXT_OFFSET
    }
}

impl RenderOnce for HyperlinkLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let width = Self::width(&self.text, window, cx);
        let theme = cx.theme();
        // `CustomTextAttributes`.
        let color = theme.color_or("Link.activeForeground", 0x548AF7);
        let hovered = theme.color_chain(&["Link.hoverForeground", "Link.activeForeground"], 0x548AF7);
        let pressed = theme.color_chain(&["Link.pressedForeground", "Link.activeForeground"], 0x548AF7);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let baseline = metrics.label_baseline(0, metrics.height);
        let group = SharedString::from(format!("hyperlink-{:?}", self.id));
        // Only the text is the link (`isOnLink`).
        let link = div()
            .id(self.id)
            .group(group.clone())
            .absolute()
            .left(px(TEXT_OFFSET))
            .top_0()
            .w(px(width - 2. * TEXT_OFFSET))
            .h_full()
            .cursor_pointer()
            .text_color(color)
            .hover(|style| style.text_color(hovered))
            .active(|style| style.text_color(pressed))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(metrics.top_for_baseline(baseline))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .font(crate::fonts::ui_font(&theme.ui_font_family))
                    .text_size(theme.ui_font_size)
                    .child(self.text),
            )
            .child(
                div()
                    .id("underline")
                    .absolute()
                    .left_0()
                    .top(px((baseline + UNDERLINE_OFFSET) as f32))
                    .w_full()
                    .h(px(1.))
                    .opacity(0.)
                    .bg(hovered)
                    .group_hover(group.clone(), |style| style.opacity(1.))
                    .group_active(group, |style| style.bg(pressed)),
            );
        let link = match self.on_click {
            Some(handler) => link.on_click(handler),
            None => link,
        };
        div().relative().flex_none().w(px(width)).h(px(metrics.height as f32)).child(link)
    }
}
