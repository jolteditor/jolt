// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ui/components/PillButton.kt.

//! A button with round ends and an outline (`PillButton`), as the main toolbar has for an update. It doesn't take the focus.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, Bounds, ElementId, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::{ActiveTheme as _, FontMetrics, Theme, darcula, fonts, java2d, text_metrics};

/// `TEXT_GAPS`.
const GAP_TOP: f32 = 4.;
const GAP_BOTTOM: f32 = 3.;
const GAP_SIDE: f32 = 16.;
/// `BORDER_SIZE`.
const BORDER: f32 = 1.5;

/// A color of `PillButton.BLUE`: its key, and its defaults in light and dark themes.
type Named = (&'static str, u32, u32);
const FOREGROUND: Named = ("PillButton.blueForeground", 0x2F5EB9, 0x71A1FE);
const BORDER_COLOR: Named = ("PillButton.blueBorderColor", 0x538AF9, 0x538AF9);
const HOVER_FOREGROUND: Named = ("PillButton.blueHoverForeground", 0x2F5EB9, 0x71A1FE);
const HOVER_BACKGROUND: Named = ("PillButton.blueHoverBackground", 0xE3EBFE, 0x233558);
const HOVER_BORDER_COLOR: Named = ("PillButton.blueHoverBorderColor", 0x538AF9, 0x538AF9);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Colors {
    text: Hsla,
    fill: Option<Hsla>,
    border: Hsla,
}

/// `ColorState`; `on_dark` is for a light theme's dark main toolbar, which takes the dark defaults (`createDarkBlue`).
fn colors(theme: &Theme, enabled: bool, hovered: bool, on_dark: bool) -> Colors {
    let named = |(key, light, dark): Named| match on_dark {
        true => crate::hsla(jolt_theme::Color::from_rgb(dark)),
        false => theme.color_or(key, if theme.is_dark() { dark } else { light }),
    };
    if !enabled {
        return Colors {
            text: theme.color_chain(&["Label.disabledForeground", "Label.disabledText"], 0x999999),
            fill: None,
            border: theme.color_chain(&["Button.disabledBorderColor", "Button.darcula.disabledOutlineColor"], 0xCFCFCF),
        };
    }
    if hovered {
        return Colors { text: named(HOVER_FOREGROUND), fill: Some(named(HOVER_BACKGROUND)), border: named(HOVER_BORDER_COLOR) };
    }
    let fill = if on_dark { None } else { theme.color_opt("PillButton.blueBackground") };
    Colors { text: named(FOREGROUND), fill, border: named(BORDER_COLOR) }
}

#[derive(IntoElement)]
pub struct PillButton {
    id: ElementId,
    text: SharedString,
    prototypes: Vec<SharedString>,
    enabled: bool,
    on_dark: bool,
    on_click: Option<ClickHandler>,
}

type ClickHandler = Box<dyn Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static>;

impl PillButton {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self { id: id.into(), text: text.into(), prototypes: Vec::new(), enabled: true, on_dark: false, on_click: None }
    }

    /// `prototypeTexts`: other texts that it keeps room for, so that its width stays as it changes between them.
    pub fn prototypes(mut self, texts: impl IntoIterator<Item = SharedString>) -> Self {
        self.prototypes = texts.into_iter().collect();
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn on_dark(mut self, on_dark: bool) -> Self {
        self.on_dark = on_dark;
        self
    }

    /// `handler` gets the button's bounds in the window.
    pub fn on_click(mut self, handler: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// `getPreferredSize`'s width with these texts.
    pub fn width<'a>(texts: impl IntoIterator<Item = &'a SharedString>, window: &Window, cx: &App) -> f32 {
        let widths = texts.into_iter().map(|text| text_width(text, window, cx));
        widths.fold(0., f32::max) + 2. * GAP_SIDE
    }
}

/// Its font metrics take the hints it paints with (`setupComponentAntialiasing`, `setupFractionalMetrics`).
fn text_width(text: &str, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    text_metrics::painter_string_width(text, &fonts::painter_font(&theme.ui_font_family), theme.ui_font_size, window).into()
}

impl RenderOnce for PillButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let hover = window.use_keyed_state(self.id.clone(), cx, |_, _| false);
        if !self.enabled {
            // A disabled component doesn't hear that the pointer leaves.
            hover.update(cx, |hovered, _| *hovered = false);
        }
        let colors = colors(cx.theme(), self.enabled, *hover.read(cx), self.on_dark);
        let width = Self::width(self.prototypes.iter().chain([&self.text]), window, cx);
        let text_x = GAP_SIDE.max(((width - text_width(&self.text, window, cx)) / 2.).trunc());
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let height = metrics.height as f32 + GAP_TOP + GAP_BOTTOM;
        let outline = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let area = bounds.map(f32::from);
                let (x, y, width, height) = (area.origin.x, area.origin.y, area.size.width, area.size.height);
                match colors.fill {
                    Some(fill) if fill == colors.border => {
                        let shape = java2d::round_rectangle(x, y, width, height, height, height);
                        return java2d::fill_even_odd(&shape, fill, bounds, window, cx);
                    }
                    Some(fill) => {
                        let inside = darcula::inside_component_border(x, y, width, height, height);
                        java2d::fill_even_odd(&inside, fill, bounds, window, cx);
                    }
                    None => {}
                }
                // `DarculaNewUIUtil.drawRoundedRectangle`.
                let inner = height - 2. * BORDER;
                let mut ring = java2d::round_rectangle(x, y, width, height, height, height);
                ring.extend(java2d::round_rectangle(x + BORDER, y + BORDER, width - 2. * BORDER, inner, inner, inner));
                java2d::fill_even_odd(&ring, colors.border, bounds, window, cx);
            },
        );
        let (button, bounds) = crate::action_button::capture_bounds(div());
        button
            .id(self.id)
            .flex_none()
            .w(px(width))
            .h(px(height))
            .child(outline.absolute().size_full())
            .child(
                div()
                    .absolute()
                    .left(px(text_x))
                    .top(px(GAP_TOP) + metrics.top_for_baseline(metrics.ascent))
                    .line_height(metrics.line_height())
                    .font(fonts::painter_font(&theme.ui_font_family))
                    .text_size(theme.ui_font_size)
                    .text_color(colors.text)
                    .whitespace_nowrap()
                    .child(self.text),
            )
            // It is no part of the toolbar that moves the window, and leaves the focus where it is.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .when(self.enabled, |button| {
                button
                    .on_hover(move |hovered, _, cx| {
                        hover.update(cx, |hover, cx| {
                            *hover = *hovered;
                            cx.notify();
                        })
                    })
                    .when_some(self.on_click, |button, handler| button.on_click(move |_, window, cx| handler(bounds.get(), window, cx)))
            })
    }
}
