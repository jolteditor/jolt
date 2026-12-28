// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/diff-impl/src/com/intellij/diff/tools/util/StatusPanel.java.

//! What a comparison found, for the toolbar above it (`com.intellij.diff.tools.util.StatusPanel`): a text that may have an icon and a
//! color, after a turning icon while the comparison is still at work.

use gpui::{App, Entity, Hsla, IntoElement, ParentElement as _, RenderOnce, SharedString, Size, Styled as _, Window, div, px, size};

use crate::form::text_at;
use crate::popup_menu::ActionTexts;
use crate::spinning_icon::{BusyIcon, SpinningIcon};
use crate::text_metrics::{centered, java_string_width};
use crate::{ActiveTheme as _, FontMetrics};

/// `JBUI.Borders.empty(0, 2)`.
const BORDER: f32 = 2.;
/// The sides of each part (`GridBag.setDefaultInsets`).
const INSET: f32 = 2.;
const ICON_SIZE: f32 = 16.;
/// `JLabel.getIconTextGap`.
const ICON_GAP: f32 = 4.;

/// It is as large as it prefers, which is without a height while there is neither a text nor anything at work.
#[derive(IntoElement)]
pub struct DiffStatus {
    text: Option<SharedString>,
    icon: Option<SharedString>,
    color: Option<Hsla>,
    turning: Option<Entity<SpinningIcon>>,
}

impl DiffStatus {
    /// With this text (`getMessage`).
    pub fn new(text: Option<SharedString>) -> Self {
        Self { text, icon: None, color: None, turning: None }
    }

    /// With an icon before the text (`getStatusIcon`).
    pub fn icon(self, icon: impl Into<SharedString>) -> Self {
        Self { icon: Some(icon.into()), ..self }
    }

    /// With the text in another color than a label's (`getStatusForeground`).
    pub fn color(self, color: Hsla) -> Self {
        Self { color: Some(color), ..self }
    }

    /// With the turning icon while `busy` shows it (`setBusy`).
    pub fn busy(self, busy: &BusyIcon) -> Self {
        Self { turning: busy.icon(), ..self }
    }

    /// How wide the label is, and how high.
    fn label_size(&self, window: &Window, cx: &App) -> Option<Size<f32>> {
        let text = self.text.as_ref()?;
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let width = f32::from(java_string_width(text, &crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window));
        let (icon, least) = if self.icon.is_some() { (ICON_SIZE + ICON_GAP, ICON_SIZE) } else { (0., 0.) };
        Some(size(icon + width, least.max(metrics.height as f32)))
    }

    /// `getPreferredSize`.
    pub fn size(&self, window: &Window, cx: &App) -> Size<f32> {
        let label = self.label_size(window, cx);
        let turning = self.turning.as_ref().map(|_| size(ICON_SIZE, ICON_SIZE));
        let parts = [turning, label].into_iter().flatten();
        parts.fold(size(2. * BORDER, 0.), |all, part| size(all.width + part.width + 2. * INSET, all.height.max(part.height)))
    }
}

impl RenderOnce for DiffStatus {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (whole, label) = (self.size(window, cx), self.label_size(window, cx));
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let color = self.color.unwrap_or_else(|| crate::current_theme::window::foreground(theme));
        let text_size = theme.ui_font_size;
        let icon_top = px(centered(whole.height, ICON_SIZE));
        let turning = self.turning.map(|icon| {
            let help = ActionTexts::message("messages.DiffBundle", "diff.progress.spinner.tooltip.text", &[], cx).unwrap_or_default();
            let icon = crate::help_tooltip::tipped("diff-status-at-work", help, icon);
            div().absolute().left(px(BORDER + INSET)).top(icon_top).child(icon)
        });
        let left = BORDER + INSET + if turning.is_some() { ICON_SIZE + 2. * INSET } else { 0. };
        let label = self.text.zip(label).map(|(text, size)| {
            let icon = self.icon.map(|icon| div().absolute().left_0().top(icon_top).child(crate::icon(icon)));
            let text_left = if icon.is_some() { ICON_SIZE + ICON_GAP } else { 0. };
            let baseline = metrics.label_baseline(0, whole.height as i32);
            let text = text_at(text, text_left, baseline, text_size, color, cx);
            div().absolute().left(px(left)).top_0().w(px(size.width)).h_full().children(icon).child(text)
        });
        div().relative().flex_none().w(px(whole.width)).h(px(whole.height)).children(turning).children(label)
    }
}
