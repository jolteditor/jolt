// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaCheckBoxUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaCheckBoxBorder.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaRadioButtonUI.java

//! A check box (`DarculaCheckBoxUI`): the theme's 24 pixel box icon at its top left, then the text
//! 4 pixels after it, so 28 pixels in, on a baseline 17 pixels down; 25 pixels tall with insets
//! (4, 4, 4, 0) around the visible box and text. A radio button (`DarculaRadioButtonUI`) is laid
//! out the same way with the theme's radio icons.

use gpui::{
    App, ElementId, FocusHandle, InteractiveElement, IntoElement, MouseButton, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};

use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics};

/// `CheckBox.iconSize` and `textIconGap`.
pub const ICON_SIZE: f32 = 24.;
pub const TEXT_GAP: f32 = 4.;
pub const HEIGHT: f32 = 25.;
pub const BASELINE: i32 = 17;
/// The insets around the visible box and text (`DarculaCheckBoxBorder`); none at the right when
/// there is text.
pub const INSETS: (f32, f32, f32, f32) = (4., 4., 4., 0.);

/// The box's icon (`LafIconLookup`): checkBox|radio, then [Selected][Focused|Disabled].
pub fn icon_path(radio: bool, checked: bool, enabled: bool, focused: bool) -> String {
    let base = if radio { "radio" } else { "checkBox" };
    let state = match (checked, enabled, focused) {
        (false, false, _) => "Disabled",
        (true, false, _) => "SelectedDisabled",
        (false, true, false) => "",
        (false, true, true) => "Focused",
        (true, true, false) => "Selected",
        (true, true, true) => "SelectedFocused",
    };
    format!("dark/{base}{state}.svg")
}

type ToggleHandler = Box<dyn Fn(bool, &mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct CheckBox {
    /// Shown with the unported mark (`unported`): it doesn't work yet.
    unported: bool,
    id: ElementId,
    label: SharedString,
    checked: bool,
    enabled: bool,
    focused: bool,
    /// The focus handle its owner focuses, if it has one; else the box keeps one of its own.
    focus: Option<FocusHandle>,
    radio: bool,
    /// The text's lines after the first, when it wraps (multi-line `<html>` text).
    more_lines: Vec<SharedString>,
    on_toggle: Option<ToggleHandler>,
}

impl CheckBox {
    /// Marks the control as shown but not working yet (`crate::unported`).
    pub fn unported(mut self) -> Self {
        self.unported = true;
        self
    }

    /// Marks the control as unported when `unported` holds.
    pub fn unported_when(mut self, unported: bool) -> Self {
        self.unported |= unported;
        self
    }

    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool) -> Self {
        Self {
            unported: false,
            id: id.into(),
            label: label.into(),
            checked,
            enabled: true,
            focused: false,
            focus: None,
            radio: false,
            more_lines: Vec::new(),
            on_toggle: None,
        }
    }

    /// A radio button: selecting it reports `true`; a selected one does not report.
    pub fn radio(id: impl Into<ElementId>, label: impl Into<SharedString>, selected: bool) -> Self {
        Self { radio: true, ..Self::new(id, label, selected) }
    }

    /// Text wrapped to lines (`<html>` text): the lines after the first, under it.
    pub fn more_lines(mut self, lines: Vec<SharedString>) -> Self {
        self.more_lines = lines;
        self
    }

    /// The height with `lines` of text: one line's is the icon's, more lines' their text inside
    /// the insets.
    pub fn height(lines: usize, cx: &App) -> f32 {
        if lines <= 1 {
            return HEIGHT;
        }
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        INSETS.0 + lines as f32 * metrics.height as f32 + INSETS.2
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Shows the focused icon whether or not the box has the focus.
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// Takes the focus through `handle`, which its owner can focus (`requestFocus`).
    pub fn focus_handle(mut self, handle: FocusHandle) -> Self {
        self.focus = Some(handle);
        self
    }

    pub fn on_toggle(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Box::new(handler));
        self
    }

    /// The preferred width: the icon, the gap and the text.
    pub fn width(label: &str, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        ICON_SIZE + TEXT_GAP + f32::from(java_string_width(label, &font, theme.ui_font_size, window))
    }
}

impl CheckBox {
    fn render_inner(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // A `JCheckBox` takes the focus as a button does (`crate::button`): Tab reaches it, a press
        // focuses it, Space toggles it; Swing has no focus owner in an inactive window.
        let focus = crate::button::take_focus(&self.id, self.focus.clone(), self.enabled, window, cx);
        let focused = self.focused || (focus.as_ref().is_some_and(|focus| focus.is_focused(window)) && window.is_window_active());
        let width = Self::width(&self.label, window, cx);
        let theme = cx.theme();
        let icon = icon_path(self.radio, self.checked, self.enabled, focused);
        let color =
            if self.enabled { theme.color_or("CheckBox.foreground", 0xD1D3D9) } else { theme.color_or("CheckBox.disabledText", 0x4C4F56) };
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        // `DarculaCheckBoxUI`: multi-line text goes at the icon's top (`verticalTextPosition TOP`),
        // and the two are centered in the box less its insets, which the text fills; one line is
        // shorter than the icon, which then starts at the box's top.
        let lines = 1 + self.more_lines.len();
        let icon_top = if lines > 1 { INSETS.0 } else { 0. };
        let line_height = metrics.height as f32;
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let more = self.more_lines.into_iter().enumerate().map(|(index, line)| {
            div()
                .absolute()
                .left(px(ICON_SIZE + TEXT_GAP))
                .top(metrics.top_for_baseline(BASELINE + ((index + 1) as f32 * line_height) as i32))
                .h(metrics.line_height())
                .line_height(metrics.line_height())
                .font(font.clone())
                .text_size(size)
                .text_color(color)
                .whitespace_nowrap()
                .child(line)
        });
        let mut check = div()
            .id(self.id)
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(Self::height(lines, cx)))
            .child(div().absolute().left_0().top(px(icon_top)).child(crate::icon(icon).size(px(ICON_SIZE))))
            .children(more)
            .child(
                div()
                    .absolute()
                    .left(px(ICON_SIZE + TEXT_GAP))
                    .top(metrics.top_for_baseline(BASELINE))
                    .h(metrics.line_height())
                    .line_height(metrics.line_height())
                    .font(crate::fonts::ui_font(&theme.ui_font_family))
                    .text_size(theme.ui_font_size)
                    .text_color(color)
                    .whitespace_nowrap()
                    .child(self.label),
            );
        check = match focus {
            Some(focus) => crate::button::with_focus(check, focus, None),
            None => check.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
        };
        if self.enabled
            && !(self.radio && self.checked)
            && let Some(handler) = self.on_toggle
        {
            let checked = self.checked;
            check = check.on_click(move |_, window, cx| handler(!checked, window, cx));
        }
        check
    }
}

impl RenderOnce for CheckBox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let unported = self.unported;
        let element = self.render_inner(window, cx).into_any_element();
        crate::unported::wrap(element, unported)
    }
}
