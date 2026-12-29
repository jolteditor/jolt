// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/search/SearchUtil.kt (markup)
// - platform/platform-impl/src/com/intellij/openapi/options/advanced/AdvancedSettingsConfigurable.kt (updateMatchText)
// - platform/platform-impl/src/com/intellij/ide/ui/html/LafCssProvider.kt (pre)

//! The text of a label or a check box with the parts that a search found marked, and maybe a line in the editor's font under it,
//! such as the id that the search found.

use std::ops::Range;

use gpui::{App, Div, FontWeight, Hsla, ParentElement as _, SharedString, Size, Styled as _, Window, div, px, size};

use crate::documentation_pane::css;
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme as _, FontMetrics};

/// The margins of a `<pre>` above and below, 5 of the pixels of CSS.
const PRE_MARGIN: f32 = css(5);

/// A line with the parts of it to mark.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marked {
    pub text: SharedString,
    pub ranges: Vec<Range<usize>>,
}

impl Marked {
    pub fn new(text: impl Into<SharedString>, ranges: Vec<Range<usize>>) -> Self {
        Self { text: text.into(), ranges }
    }

    /// The text in pieces, each with whether it is marked.
    fn pieces(&self) -> Vec<(SharedString, bool)> {
        let mut pieces = Vec::new();
        let mut from = 0;
        for range in &self.ranges {
            pieces.extend([(from..range.start, false), (range.clone(), true)]);
            from = range.end;
        }
        pieces.push((from..self.text.len(), false));
        let pieces = pieces.into_iter().filter(|(range, _)| !range.is_empty());
        pieces.map(|(range, is_marked)| (self.text[range].to_owned().into(), is_marked)).collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MarkedLabel {
    line: Marked,
    code: Option<Marked>,
}

impl MarkedLabel {
    pub fn new(line: Marked) -> Self {
        Self { line, code: None }
    }

    /// Shows `code` under the text (`<br><pre>`).
    pub fn code(mut self, code: Marked) -> Self {
        self.code = Some(code);
        self
    }

    pub fn text(&self) -> &SharedString {
        &self.line.text
    }

    /// Whether it has more than one line.
    pub fn has_code(&self) -> bool {
        self.code.is_some()
    }

    /// Its lines with their fonts and where they start under the label's top.
    fn lines(&self, cx: &App) -> Vec<(&Marked, gpui::Font, FontMetrics, f32)> {
        let theme = cx.theme();
        let metrics = |font: &gpui::Font| FontMetrics::new(&font.family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let (font, code_font) = (crate::fonts::ui_font(&theme.ui_font_family), theme.editor_font());
        let (first, second) = (metrics(&font), metrics(&code_font));
        let below = first.height as f32 + PRE_MARGIN;
        let code = self.code.as_ref().map(|code| (code, code_font, second, below));
        std::iter::once((&self.line, font, first, 0.)).chain(code).collect()
    }

    pub fn size(&self, window: &Window, cx: &App) -> Size<f32> {
        let lines = self.lines(cx);
        let widths = lines.iter().map(|(line, font, ..)| {
            let pieces = line.pieces();
            // Each piece is a view of its own, which measures it by itself.
            pieces.iter().map(|(text, _)| f32::from(java_string_width(text, font, cx.theme().ui_font_size, window))).sum::<f32>()
        });
        let bottom = lines.last().map_or(0., |(.., metrics, top)| top + metrics.height as f32);
        size(widths.fold(0., f32::max), if self.has_code() { bottom + PRE_MARGIN } else { bottom })
    }

    /// The label at its size, its text in `color`.
    pub fn render(&self, color: Hsla, window: &Window, cx: &App) -> Div {
        let theme = cx.theme();
        let text_size = theme.ui_font_size;
        // `JBColor(Gray._50, Gray._0)` on `UIUtil.getSearchMatchGradientStartColor`.
        let marked_text = crate::hsla(if theme.is_dark() { jolt_theme::Color::BLACK } else { jolt_theme::Color::rgb(50, 50, 50) });
        let mark = crate::colored_text::search_match_start(cx);
        let size = self.size(window, cx);
        let mut label = div().relative().flex_none().w(px(size.width)).h(px(size.height));
        for (index, (line, font, metrics, top)) in self.lines(cx).into_iter().enumerate() {
            // `JBUI.CurrentTheme.ContextHelp.FOREGROUND`.
            let color = if index == 0 { color } else { theme.color_or("Label.infoForeground", 0x73767C) };
            let mut x = 0.;
            for (text, is_marked) in line.pieces() {
                let width = f32::from(java_string_width(&text, &font, text_size, window));
                if is_marked {
                    let bounds = div().absolute().left(px(x)).top(px(top)).w(px(width)).h(px(metrics.height as f32));
                    label = label.child(bounds.bg(mark));
                }
                label = label.child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(top) + metrics.top_for_baseline(metrics.ascent))
                        .h(metrics.line_height())
                        .line_height(metrics.line_height())
                        .font(font.clone())
                        .text_size(text_size)
                        .text_color(if is_marked { marked_text } else { color })
                        .whitespace_nowrap()
                        .child(text),
                );
                x += width;
            }
        }
        label
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_comes_in_pieces() {
        let pieces = |ranges: Vec<Range<usize>>| {
            let pieces = Marked::new("Keep tabs", ranges).pieces();
            pieces.into_iter().map(|(text, is_marked)| format!("{}{text}", if is_marked { "*" } else { "" })).collect::<Vec<_>>()
        };
        assert_eq!(pieces(vec![]), ["Keep tabs"]);
        assert_eq!(pieces(vec![0..4, 5..8]), ["*Keep", " ", "*tab", "s"]);
        assert_eq!(pieces(vec![0..9]), ["*Keep tabs"]);
    }

    #[gpui::test]
    fn code_goes_under_the_text(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window().clone();
        cx.update(|window, cx| {
            let label = MarkedLabel::new(Marked::new("Keep tabs", vec![0..4]));
            let alone = label.size(window, cx);
            let with_code = label.code(Marked::new("editor.keep.pinned.tabs", vec![])).size(window, cx);
            assert!(with_code.width > alone.width);
            assert!(with_code.height > 2. * alone.height + PRE_MARGIN);
        });
    }
}
