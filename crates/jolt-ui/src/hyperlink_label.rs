// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/HyperlinkLabel.java
// - platform/platform-api/src/com/intellij/ui/HighlightableComponent.java

//! A link that is a component of highlighted text (`HyperlinkLabel`), as banners show: the text
//! has two pixels on each side, and its underline is two pixels below the baseline.

use gpui::{
    App, ClickEvent, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::text_metrics::java_string_width;
use crate::{ActiveTheme as _, FontMetrics};

/// `getTextOffset` without an icon.
const TEXT_OFFSET: f32 = 2.;
/// The room after the text (`getPreferredSize`).
const TEXT_END: f32 = 2.;
/// From the baseline to the underline (`paintComponent`).
const UNDERLINE_OFFSET: i32 = 2;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct HyperlinkLabel {
    id: ElementId,
    text: SharedString,
    font_size: Option<Pixels>,
    text_offset: f32,
    on_click: Option<ClickHandler>,
}

impl HyperlinkLabel {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self { id: id.into(), text: text.into(), font_size: None, text_offset: TEXT_OFFSET, on_click: None }
    }

    /// A font size other than a label's.
    pub fn font_size(mut self, size: Pixels) -> Self {
        self.font_size = Some(size);
        self
    }

    /// Overrides `getTextOffset`.
    pub fn text_offset(mut self, offset: f32) -> Self {
        self.text_offset = offset;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// Its preferred width.
    pub fn width(text: &str, window: &Window, cx: &App) -> f32 {
        TEXT_OFFSET + Self::text_width(text, cx.theme().ui_font_size, window, cx) + TEXT_END
    }

    /// The preferred width of one with [`Self::font_size`] and [`Self::text_offset`].
    pub fn width_with(text: &str, font_size: Pixels, text_offset: f32, window: &Window, cx: &App) -> f32 {
        text_offset + Self::text_width(text, font_size, window, cx) + TEXT_END
    }

    fn text_width(text: &str, font_size: Pixels, window: &Window, cx: &App) -> f32 {
        java_string_width(text, &crate::fonts::ui_font(&cx.theme().ui_font_family), font_size, window).into()
    }
}

impl RenderOnce for HyperlinkLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let font_size = self.font_size.unwrap_or(cx.theme().ui_font_size);
        let text_width = Self::text_width(&self.text, font_size, window, cx);
        let theme = cx.theme();
        // `CustomTextAttributes`.
        let color = theme.color_or("Link.activeForeground", 0x548AF7);
        let hovered = theme.color_chain(&["Link.hoverForeground", "Link.activeForeground"], 0x548AF7);
        let pressed = theme.color_chain(&["Link.pressedForeground", "Link.activeForeground"], 0x548AF7);
        let metrics = FontMetrics::new(&theme.ui_font_family, font_size, gpui::FontWeight::NORMAL, cx);
        let baseline = metrics.label_baseline(0, metrics.height);
        let group = SharedString::from(format!("hyperlink-{:?}", self.id));
        // Only the text is the link (`isOnLink`).
        let link = div()
            .id(self.id.clone())
            .group(group.clone())
            .absolute()
            .left(px(self.text_offset))
            .top_0()
            .w(px(text_width))
            .h_full()
            .cursor_pointer()
            .text_color(color)
            .hover(|style| style.text_color(hovered))
            .active(|style| style.text_color(pressed))
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(metrics.top_for_baseline(baseline))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .font(crate::fonts::ui_font(&theme.ui_font_family))
                    .text_size(font_size)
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
            Some(handler) => {
                let (link, stayed) = crate::press::ends_outside(link, &self.id, window, cx);
                link.on_click(move |event, window, cx| {
                    if stayed.get() && !crate::press::is_close_click(event) {
                        handler(event, window, cx)
                    }
                })
            }
            None => link,
        };
        div().relative().flex_none().w(px(self.text_offset + text_width + TEXT_END)).h(px(metrics.height as f32)).child(link)
    }
}
