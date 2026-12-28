// Copyright 2000-2018 JetBrains s.r.o. Use of this source code is governed by the Apache 2.0 license that can be found in the LICENSE file.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/components/JBComboBoxLabel.java.

//! A text with a combo box's arrow at the right (`JBComboBoxLabel`), without insets or a border: what a cell shows that opens a list.
//! It takes the room it is given; a text that is too long is cut off.

use gpui::{
    App, Div, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString, Size, Styled as _, Window, div, px,
    size,
};

use crate::current_theme::window;
use crate::form::text_at;
use crate::text_metrics::{clip_string, java_string_width};
use crate::{ActiveTheme as _, FontMetrics};

/// `PlatformIcons.COMBOBOX_ARROW_ICON`, and `AllIcons.General.ArrowDown` of `setSelectionIcon`, which is the same.
const ARROW: &str = "expui/general/chevronDown.svg";
const ARROW_SIZE: f32 = 16.;

#[derive(IntoElement)]
pub struct ComboBoxLabel {
    text: SharedString,
    is_enabled: bool,
    color: Option<Hsla>,
}

impl ComboBoxLabel {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into(), is_enabled: true, color: None }
    }

    /// `setEnabled`.
    pub fn enabled(self, is_enabled: bool) -> Self {
        Self { is_enabled, ..self }
    }

    /// `setForeground`, which the arrow doesn't take.
    pub fn color(self, color: Hsla) -> Self {
        Self { color: Some(color), ..self }
    }

    /// `getPreferredSize`.
    pub fn size(text: &str, window: &Window, cx: &App) -> Size<f32> {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let width = f32::from(java_string_width(text, &font, theme.ui_font_size, window));
        size(width + ARROW_SIZE, ARROW_SIZE.max(metrics.height as f32))
    }

    pub(crate) fn element(self, cx: &App) -> Div {
        let theme = cx.theme();
        let color = match self.color {
            _ if !self.is_enabled => window::disabled_foreground(theme),
            Some(color) => color,
            None => window::foreground(theme),
        };
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let (font, font_size) = (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        let (text, is_enabled) = (self.text, self.is_enabled);
        let content = crate::size_aware(move |area, window: &mut Window, cx: &mut App| {
            let (width, height) = (f32::from(area.width), f32::from(area.height));
            let shown = clip_string(&text, width - ARROW_SIZE, &font, font_size, window);
            let arrow = div().absolute().left(px(width - ARROW_SIZE)).top(px(((height - ARROW_SIZE) / 2.).floor()));
            div()
                .relative()
                .size_full()
                .child(text_at(shown, 0., metrics.label_baseline(0, height as i32), font_size, color, cx))
                .child(arrow.child(crate::icon(ARROW).disabled(!is_enabled)))
                .into_any_element()
        });
        div().relative().size_full().child(content)
    }
}

impl RenderOnce for ComboBoxLabel {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        self.element(cx).debug_selector(|| "combo-box-label".into())
    }
}
