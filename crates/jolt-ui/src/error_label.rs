// Copyright 2000-2009 JetBrains s.r.o. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/ErrorLabel.java.

//! A label whose text can be wrong, which a wavy line below it and a tooltip say (`ErrorLabel`).

use gpui::{App, Bounds, Hsla, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString, Styled as _, Window, canvas, div, px};

use crate::mnemonic::LetterLabel;
use crate::text_metrics::{centered, integer_string_width, java_string_width};
use crate::{ActiveTheme as _, FontMetrics};

const ICON_SIZE: f32 = 16.;
/// `JLabel.getIconTextGap`.
const ICON_GAP: f32 = 4.;

#[derive(IntoElement)]
pub struct ErrorLabel {
    id: SharedString,
    text: SharedString,
    icon: Option<SharedString>,
    error: Option<(SharedString, Hsla)>,
    /// The room it is in the middle of (`setHorizontalAlignment`), if it isn't at the left of its own.
    centered_in: Option<f32>,
}

impl ErrorLabel {
    /// The letter of a mnemonic in the text takes the focus to the field after the label (`setLabelFor`).
    pub fn new(id: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self { id: id.into(), text: text.into(), icon: None, error: None, centered_in: None }
    }

    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Its size without an icon.
    pub fn size(text: &str, window: &Window, cx: &App) -> (f32, f32) {
        let theme = cx.theme();
        let (text, _) = crate::mnemonic::split(text.to_owned().into());
        let width = java_string_width(&text, &crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        (width.into(), metrics.height as f32)
    }

    /// What is wrong with the text, in a tooltip, and the color of the line below it (`setErrorText`).
    pub fn error(mut self, message: impl Into<SharedString>, color: Hsla) -> Self {
        self.error = Some((message.into(), color));
        self
    }

    /// In the middle of a room `width` wide. Its line starts a bit too far to the left there with an icon.
    pub fn centered_in(mut self, width: f32) -> Self {
        self.centered_in = Some(width);
        self
    }

    /// `JBColor.RED`, which errors are usually shown in.
    pub fn red(cx: &App) -> Hsla {
        gpui::Hsla::from(gpui::rgb(if cx.theme().is_dark() { 0xFF6464 } else { 0xFF0000 }))
    }
}

impl RenderOnce for ErrorLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (label_text, mnemonic) = crate::mnemonic::split(self.text);
        let theme = cx.theme();
        let (family, size) = (theme.ui_font_family.clone(), theme.ui_font_size);
        let color = theme.color_or("Label.foreground", 0xD1D3D9);
        let metrics = FontMetrics::new(&family, size, gpui::FontWeight::NORMAL, cx);
        let font = crate::fonts::ui_font(&family);
        let text_width = f32::from(java_string_width(&label_text, &font, size, window));
        // What the graphics measure, by whole pixels.
        let drawn_width = f32::from(integer_string_width(&label_text, &font, size, window));
        let icon_room = if self.icon.is_some() { ICON_SIZE + ICON_GAP } else { 0. };
        let content = icon_room + text_width;
        let width = self.centered_in.unwrap_or(content);
        let height = metrics.height.max(if self.icon.is_some() { ICON_SIZE as i32 } else { 0 });
        let left = if self.centered_in.is_some() { centered(width, content) } else { 0. };
        let text = crate::form::text_at(label_text.clone(), left + icon_room, metrics.label_baseline(0, height), size, color, cx);
        let label = div()
            .relative()
            .flex_none()
            .overflow_hidden()
            .w(px(width))
            .h(px(height as f32))
            .children(self.icon.map(|icon| {
                let top = centered(height as f32, ICON_SIZE);
                div().absolute().left(px(left)).top(px(top)).child(crate::icon(icon))
            }))
            .child(text);
        let label = match mnemonic {
            Some(index) => {
                let place = Some((left + icon_room, metrics.label_baseline(0, height) as f32));
                LetterLabel { label, text: label_text, index, place, color, is_enabled: true }.into_any_element()
            }
            None => label.into_any_element(),
        };
        let Some((message, color)) = self.error else { return label };
        // `paintComponent`: the text in the middle of what is right of the icon, and not of what the label has them in.
        let start = icon_room + if self.centered_in.is_some() { ((width - icon_room - drawn_width) as i32 >> 1) as f32 } else { 0. };
        let baseline = height / 2 + metrics.height / 2 - metrics.descent;
        let line = wave(start, baseline, text_width as i32);
        let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            let (x, y) = (f32::from(bounds.left()), f32::from(bounds.top()));
            let points: Vec<_> = line.iter().map(|at| (x + at.0, y + at.1)).collect();
            crate::java2d::draw_polyline(&points, color, bounds, window);
        };
        let line = canvas(|_, _, _| {}, paint).absolute().top_0().left_0().size_full();
        let label = div().relative().flex_none().w(px(width)).h(px(height as f32)).child(label).child(line);
        crate::help_tooltip::tipped(self.id, message, label).into_any_element()
    }
}

/// `ErrorLabel.drawWave`: the points of the line under a text `width` wide.
fn wave(x: f32, baseline: i32, width: i32) -> Vec<(f32, f32)> {
    let bottom = (baseline + 3) as f32;
    let lines = (width >> 1) + 1;
    (0..(lines + 1) / 2).flat_map(|wave| [(x + 4. * wave as f32, bottom), (x + 4. * wave as f32 + 2., bottom - 2.)]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wave_goes_up_and_down_under_the_text() {
        assert_eq!(wave(1., 10, 5), [(1., 13.), (3., 11.), (5., 13.), (7., 11.)]);
        assert_eq!(wave(0., 10, 2), [(0., 13.), (2., 11.)]);
    }
}
