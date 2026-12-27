// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/util/DiffUtil.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/DiffNotifications.kt
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/TextDiffViewerUtil.java

//! What the sides of a comparison tell of their files' encodings and line separators where these differ.

use gpui::{App, Context, Hsla, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div, px};
use jolt_editor::charset::Charset;
use jolt_editor::document::{Endings, FileFormat};
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::{ActiveTheme as _, Theme};

use super::SimpleDiffViewer;

/// The rigid area before each label.
const LABEL_GAP: f32 = 4.;

/// Whether the sides differ in their encodings, and in their line separators.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Differences {
    encoding: bool,
    separators: bool,
}

impl Differences {
    /// `areEqualCharsets` and `areEqualLineSeparators`: what a side doesn't tell isn't compared.
    fn between(formats: [Option<FileFormat>; 2], separators: [Option<Endings>; 2]) -> Self {
        let encodings = formats.map(|format| format.map(|format| (format.charset, format.bom)));
        Self { encoding: differ(encodings), separators: differ(separators) }
    }

    /// `DiffNotifications.createEqualContents`: the key of what the banner over equal texts says.
    pub fn message(self) -> &'static str {
        match (self.encoding, self.separators) {
            (true, true) => "diff.contents.have.differences.only.in.charset.and.line.separators.message.text",
            (false, true) => "diff.contents.have.differences.only.in.line.separators.message.text",
            (true, false) => "diff.contents.have.differences.only.in.charset.message.text",
            (false, false) => "diff.contents.are.identical.message.text",
        }
    }
}

fn differ<T: PartialEq>(sides: [Option<T>; 2]) -> bool {
    matches!(sides, [Some(left), Some(right)] if left != right)
}

impl SimpleDiffViewer {
    /// Tells what the sides' files are written in now.
    pub(crate) fn set_formats(&mut self, formats: [Option<FileFormat>; 2], cx: &mut Context<Self>) {
        for (title, format) in self.titles.iter_mut().zip(formats) {
            if format.is_some() && title.format != format {
                title.format = format;
                cx.notify();
            }
        }
    }

    pub(super) fn format_differences(&self, cx: &App) -> Differences {
        Differences::between([0, 1].map(|side| self.format(side)), [0, 1].map(|side| self.separators(side, cx)))
    }

    fn format(&self, side: usize) -> Option<FileFormat> {
        self.titles[side].format.filter(|_| self.only.is_none())
    }

    /// `StringUtil.detectSeparators`: none in a text of one line.
    fn separators(&self, side: usize, cx: &App) -> Option<Endings> {
        let format = self.format(side)?;
        (self.editors[side].read(cx).document().line_count() > 1).then_some(format.endings)
    }

    /// The labels at the right end of a side's title (`createCharsetPanel`, `createSeparatorPanel`).
    pub(super) fn format_labels(&self, side: usize, foreground: Hsla, window: &mut Window, cx: &App) -> Vec<impl IntoElement + use<>> {
        let differences = self.format_differences(cx);
        let theme = cx.theme();
        let encoding = self.format(side).filter(|_| differences.encoding).map(|format| {
            let name = SharedString::from(format.charset.name());
            let text = match format.bom {
                true => ActionTexts::message("messages.DiffBundle", "diff.utf.charset.name.bom.suffix", &[&name], cx).unwrap_or(name),
                false => name,
            };
            (text, charset_color(format.charset, theme))
        });
        let separators = self.separators(side, cx).filter(|_| differences.separators);
        let separators = separators.map(|separators| (separators.label().into(), separators_color(separators, theme)));
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let mut labels = Vec::new();
        for (text, color) in encoding.into_iter().chain(separators) {
            let width = jolt_ui::text_metrics::java_string_width(&text, &font, theme.ui_font_size, window);
            labels.push(div().flex_none().ml(px(LABEL_GAP)).w(px(f32::from(width))).text_color(color.unwrap_or(foreground)).child(text));
        }
        labels
    }
}

/// None for the title's own.
fn charset_color(charset: Charset, theme: &Theme) -> Option<Hsla> {
    match charset {
        Charset::UTF_8 => Some(blue(theme)),
        Charset::ISO_8859_1 => Some(red(theme)),
        _ => None,
    }
}

/// The same for line separators.
fn separators_color(separators: Endings, theme: &Theme) -> Option<Hsla> {
    match separators {
        Endings::Crlf => Some(red(theme)),
        Endings::Lf => Some(blue(theme)),
        // `JBColor.MAGENTA`.
        Endings::Cr => Some(by_theme(theme, 0xFF00FF, 0x9776A9)),
        Endings::Mixed => None,
    }
}

/// `JBColor.RED`.
fn red(theme: &Theme) -> Hsla {
    by_theme(theme, 0xFF0000, 0xFF6464)
}

/// `JBColor.BLUE`.
fn blue(theme: &Theme) -> Hsla {
    by_theme(theme, 0x0000FF, 0x589DF6)
}

fn by_theme(theme: &Theme, light: u32, dark: u32) -> Hsla {
    gpui::rgb(if theme.is_dark() { dark } else { light }).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_equal_texts_differ_in() {
        let plain = FileFormat::default();
        let between =
            |left: FileFormat, right: FileFormat| Differences::between([Some(left), Some(right)], [left, right].map(|f| Some(f.endings)));
        assert_eq!(between(plain, plain).message(), "diff.contents.are.identical.message.text");
        let windows = FileFormat { endings: Endings::Crlf, ..plain };
        assert_eq!(between(plain, windows), Differences { encoding: false, separators: true });
        let marked = FileFormat { bom: true, ..plain };
        assert_eq!(between(marked, plain), Differences { encoding: true, separators: false });
        let latin = FileFormat { charset: Charset::ISO_8859_1, ..windows };
        assert_eq!(between(latin, plain), Differences { encoding: true, separators: true });
        // A text of one line has no separators, and the clipboard's no format.
        assert_eq!(Differences::between([Some(plain), Some(windows)], [None, Some(Endings::Crlf)]), Differences::default());
        assert_eq!(Differences::between([None, Some(latin)], [None, Some(Endings::Crlf)]), Differences::default());
    }
}
