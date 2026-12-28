// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/ui/src/com/intellij/ui/TitlePanel.java
// - platform/platform-impl/src/com/intellij/ui/popup/AbstractPopup.java (the caption)
// - platform/platform-api/src/com/intellij/openapi/ui/popup/util/MinimizeButton.java
// - platform/platform-api/src/com/intellij/ui/InplaceButton.java

//! A popup's title (`TitlePanel` as `setPopupTitle` sets it up in the New UI): the title in bold,
//! centered between the header's side insets as a `JLabel` centers it, under its top inset, and the
//! button at its right, if it has one (`CaptionPanel.setButtonComponent`).

use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, Edges, FontWeight, InteractiveElement as _, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};

use crate::text_metrics::{java_string_width, java_text_width};
use crate::{ActiveTheme, FontMetrics};

/// The label's border: `Popup.Header.insets`.
fn insets(cx: &App) -> Edges<i32> {
    let insets = cx.theme().insets("Popup.Header.insets", crate::Insets::new(12, 10, 10, 10));
    let int = |inset: gpui::Pixels| f32::from(inset) as i32;
    Edges { top: int(insets.top), right: int(insets.right), bottom: int(insets.bottom), left: int(insets.left) }
}
/// The label's gap after an icon, which `JLabel` keeps even for an empty one.
const ICON_GAP: i32 = 4;
/// The button's panel: its border, and before the 16 pixel icon a label of one space.
const BUTTON_BORDER: i32 = 4;
const BUTTON_ICON: i32 = 16;

pub struct TitlePanel {
    title: SharedString,
    /// Popups built by `ComponentPopupBuilder` give the title `EmptyIcon.ICON_0`, which takes no
    /// room but adds the label's icon gap; list popups give it none.
    empty_icon: bool,
    active: bool,
    html: bool,
    button: Option<AnyElement>,
}

impl TitlePanel {
    pub fn new(title: impl Into<SharedString>, empty_icon: bool) -> Self {
        Self { title: title.into(), empty_icon, active: true, html: false, button: None }
    }

    /// `setActive`: whether the popup's window is the active one.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Whether IntelliJ writes the title as HTML, whose view is as wide as the text rounded up.
    pub fn html(mut self, html: bool) -> Self {
        self.html = html;
        self
    }

    /// `setButtonComponent` with an `InplaceButton`: `button`, as wide as its 16
    /// pixel icon and as high as it is given.
    pub fn button(mut self, button: impl IntoElement) -> Self {
        self.button = Some(button.into_any_element());
        self
    }

    /// The button that closes the popup by `hide` (`setCancelButton` with a `MinimizeButton`).
    pub fn hide_button(self, id: &'static str, hide: Rc<dyn Fn(&mut Window, &mut App)>, window: &mut Window, cx: &mut App) -> Self {
        let tooltip = crate::popup_menu::ActionTexts::message("messages.IdeBundle", "tooltip.hide", &[], cx).unwrap_or_default();
        let button = Self::icon_button(id, "expui/general/hide.svg", hide, cx);
        self.button(crate::help_tooltip::HelpTooltip::new(tooltip).install_on(button, id, window, cx))
    }

    /// An `InplaceButton` for [`button`](Self::button).
    pub(crate) fn icon_button(id: &'static str, icon: &'static str, press: Rc<dyn Fn(&mut Window, &mut App)>, cx: &App) -> Stateful<Div> {
        // `CenteredIcon.paintIcon`.
        let above = (Self::height(cx) as i32 - 2 * BUTTON_BORDER - BUTTON_ICON) / 2;
        div()
            .id(id)
            .w(px(BUTTON_ICON as f32))
            .h_full()
            .pt(px(above as f32))
            // It takes the press, so that it doesn't move the popup.
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |event, window, cx| {
                if !crate::press::is_close_click(event) {
                    press(window, cx);
                }
            })
            .child(crate::icon(icon))
    }

    /// The width a button takes at the title's right.
    pub fn button_width(window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let space = java_string_width(" ", &crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window);
        (2 * BUTTON_BORDER + BUTTON_ICON) as f32 + f32::from(space)
    }

    fn bold(cx: &App) -> (gpui::Font, FontMetrics) {
        let theme = cx.theme();
        let font = gpui::Font { weight: FontWeight::BOLD, ..crate::fonts::ui_font(&theme.ui_font_family) };
        (font, FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::BOLD, cx))
    }

    /// The header's height: the label's insets around a line of the bold font.
    pub fn height(cx: &App) -> f32 {
        let insets = insets(cx);
        (insets.top + Self::bold(cx).1.height + insets.bottom) as f32
    }

    fn label_width(&self, window: &Window, cx: &App) -> i32 {
        let (font, _) = Self::bold(cx);
        let size = cx.theme().ui_font_size;
        let text = if self.html {
            java_text_width(&self.title, &font, size, window).ceil() as i32
        } else {
            f32::from(java_string_width(&self.title, &font, size, window)) as i32
        };
        text + if self.empty_icon { ICON_GAP } else { 0 }
    }

    /// The width the title asks of its popup.
    pub fn preferred_width(&self, window: &Window, cx: &App) -> f32 {
        let insets = insets(cx);
        (insets.left + self.label_width(window, cx) + insets.right) as f32
            + if self.button.is_some() { Self::button_width(window, cx) } else { 0. }
    }

    /// The header, `width` wide.
    pub fn render(self, width: f32, window: &Window, cx: &App) -> Div {
        let (font, metrics) = Self::bold(cx);
        let insets = insets(cx);
        let height = insets.top + metrics.height + insets.bottom;
        // `SwingUtilities.layoutCompoundLabel`: the icon and text, as one, centered in the view,
        // each half taken as an integer.
        let button_width = if self.button.is_some() { Self::button_width(window, cx) } else { 0. };
        let view = (width - button_width) as i32 - insets.left - insets.right;
        let gap = if self.empty_icon { ICON_GAP } else { 0 };
        let x = insets.left + gap + view / 2 - self.label_width(window, cx) / 2;
        // `JBUI.CurrentTheme.Popup.headerForeground`.
        let color = if self.active {
            cx.theme().color_chain(&["Popup.Header.activeForeground", "Label.foreground"], 0xD1D3D9)
        } else {
            crate::current_theme::popup::inactive_header_foreground(cx.theme())
        };
        // `CaptionPanel.paintComponent`: `JBUI.CurrentTheme.Popup.headerBackground`.
        let background = if self.active {
            cx.theme().color_or("Popup.Header.activeBackground", 0xE6E6E6)
        } else {
            cx.theme().color_or("Popup.Header.inactiveBackground", 0xEDEDED)
        };
        div()
            .flex_none()
            .h(px(height as f32))
            .w(px(width))
            .bg(background)
            .relative()
            .child(
                div()
                    .absolute()
                    .left(px(x as f32))
                    .top(metrics.top_for_baseline(metrics.label_baseline(insets.top, metrics.height)))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .font(font)
                    .text_size(cx.theme().ui_font_size)
                    .text_color(color)
                    .child(self.title),
            )
            .children(self.button.map(|button| {
                // As high as the title but for its panel's border; its icon is in the middle (`CenteredIcon`).
                let right = (insets.right + BUTTON_BORDER) as f32;
                div().absolute().right(px(right)).top(px(BUTTON_BORDER as f32)).h(px((height - 2 * BUTTON_BORDER) as f32)).child(button)
            }))
    }
}
