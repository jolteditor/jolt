// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/openapi/editor/richcopy/TextWithMarkupProcessor.java
// - platform/lang-impl/src/com/intellij/openapi/editor/richcopy/SyntaxInfoBuilder.java
// - platform/lang-impl/src/com/intellij/openapi/editor/richcopy/model/SyntaxInfo.java
// - platform/lang-impl/src/com/intellij/openapi/editor/richcopy/view/HtmlSyntaxInfoReader.java
// - platform/lang-impl/src/com/intellij/openapi/editor/richcopy/view/RtfTransferableData.java

//! Copied text with its colors, as HTML and RTF.

use std::fmt::Write as _;
use std::ops::Range;

use jolt_theme::Color;
use jolt_ui::clipboard::Rich;

use crate::Document;

/// `editor.richcopy.max.size.megabytes`.
const MAX_LENGTH: usize = 10 << 20;
/// The characters highlighted at a time, so that no more than needed of a giant file are.
const PART: usize = 1 << 20;
/// Line breaks in RTF: TextEdit's own way on macOS.
const RTF_LINE_BREAK: &str = if cfg!(target_os = "macos") { "\\\n" } else { "\\line\n" };

/// How characters of the document look in the color scheme: what it leaves out is as the text's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Look {
    pub foreground: Option<Color>,
    pub background: Option<Color>,
    pub bold: bool,
    pub italic: bool,
}

/// What all of the text has.
pub(crate) struct Defaults {
    pub foreground: Color,
    pub background: Color,
    pub font: String,
    pub monospaced: bool,
    pub font_size: f32,
    pub tab_size: usize,
}

/// `OutputInfo`: a change of how the text looks from here on, or text.
#[derive(Clone, Debug, PartialEq)]
enum Output {
    Foreground(usize),
    Background(usize),
    Font,
    Style { bold: bool, italic: bool },
    Text(String),
}

/// `SyntaxInfo`, with `Context` that builds it. Colors are known by their number, from one.
struct SyntaxInfo<'a> {
    defaults: &'a Defaults,
    colors: Vec<Color>,
    outputs: Vec<Output>,
    /// The characters in `outputs`, at least as many as the result will have.
    length: usize,
    foreground: Option<Color>,
    background: Option<Color>,
    style: Option<(bool, bool)>,
    has_font: bool,
    /// The text not written yet, which starts in a line whose indentation goes for this many characters more.
    pending: String,
    strip: usize,
    strip_now: usize,
}

const FOREGROUND: usize = 1;

impl<'a> SyntaxInfo<'a> {
    fn new(defaults: &'a Defaults, strip: usize) -> Self {
        let mut info = Self {
            defaults,
            colors: Vec::new(),
            outputs: Vec::new(),
            length: 0,
            foreground: None,
            background: None,
            style: None,
            has_font: false,
            pending: String::new(),
            strip,
            strip_now: 0,
        };
        info.color(defaults.foreground);
        info.color(defaults.background);
        info
    }

    fn color(&mut self, color: Color) -> usize {
        1 + self.colors.iter().position(|known| *known == color).unwrap_or_else(|| {
            self.colors.push(color);
            self.colors.len() - 1
        })
    }

    fn background_id(&self) -> usize {
        1 + self.colors.iter().position(|known| *known == self.defaults.background).unwrap_or(0)
    }

    /// `Context.iterate`: a token's look, which white space only takes the background of, then its text.
    fn token(&mut self, text: &str, look: Look) {
        let background = look.background.unwrap_or(self.defaults.background);
        if self.background.unwrap_or(self.defaults.background) != background {
            self.flush();
            self.background = Some(background);
            let id = self.color(background);
            self.outputs.push(Output::Background(id));
        }
        if !text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r')) {
            let foreground = look.foreground.or(self.foreground.map(|_| self.defaults.foreground));
            if foreground != self.foreground
                && let Some(foreground) = foreground
            {
                self.flush();
                self.foreground = Some(foreground);
                let id = self.color(foreground);
                self.outputs.push(Output::Foreground(id));
            }
            if !self.has_font {
                self.flush();
                self.has_font = true;
                self.outputs.push(Output::Font);
            }
            let style = (look.bold, look.italic);
            if self.style != Some(style) {
                self.flush();
                self.style = Some(style);
                self.outputs.push(Output::Style { bold: style.0, italic: style.1 });
            }
        }
        self.pending += text;
    }

    /// `addTextIfPossible`: the text up to here, a line at a time.
    fn flush(&mut self) {
        let mut line = String::new();
        let pending = std::mem::take(&mut self.pending);
        let mut characters = pending.chars().peekable();
        while let Some(c) = characters.next() {
            match c {
                '\r' if characters.peek() == Some(&'\n') => {}
                '\r' | '\n' => {
                    self.strip_now = self.strip;
                    line.push('\n');
                    self.length += line.len();
                    self.outputs.push(Output::Text(std::mem::take(&mut line)));
                }
                ' ' | '\t' if self.strip_now > 0 => self.strip_now -= 1,
                _ => {
                    self.strip_now = 0;
                    line.push(c);
                }
            }
        }
        if !line.is_empty() {
            self.length += line.len();
            self.outputs.push(Output::Text(line));
        }
    }

    /// The next caret's text starts, on a line of its own.
    fn next_caret(&mut self) {
        self.flush();
        self.strip_now = 0;
        self.outputs.push(Output::Text("\n".into()));
    }

    fn html(&self) -> String {
        let hex = |id: usize| {
            let color = self.colors[id - 1];
            format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b)
        };
        let mut html = String::from("<html><head><meta http-equiv=\"content-type\" content=\"text/html; charset=UTF-8\"></head><body>");
        let background = self.background_id();
        // A size in points in HTML isn't the one in macOS's own applications.
        let size = self.defaults.font_size * if cfg!(target_os = "macos") { 0.75 } else { 1. };
        write!(html, "<div style=\"background-color:{};color:{}\"><pre style=\"", hex(background), hex(FOREGROUND)).ok();
        if self.has_font {
            let generic = if self.defaults.monospaced { ",monospace" } else { "" };
            write!(html, "font-family:'{}'{generic};", self.defaults.font).ok();
        }
        // `String.format` rounds halves up.
        write!(html, "font-size:{:.1}pt;\">", (size * 10. + 0.5).floor() / 10.).ok();
        let (mut foreground, mut back, mut bold, mut italic, mut column) = (FOREGROUND, background, false, false, 0);
        for output in &self.outputs {
            match output {
                Output::Foreground(id) => foreground = *id,
                Output::Background(id) => back = *id,
                Output::Style { bold: b, italic: i } => (bold, italic) = (*b, *i),
                Output::Font => {}
                Output::Text(text) => {
                    let formatted = foreground != FOREGROUND || back != background || bold || italic;
                    if formatted {
                        html += "<span style=\"";
                        if foreground != FOREGROUND {
                            write!(html, "color:{};", hex(foreground)).ok();
                        }
                        if back != background {
                            write!(html, "background-color:{};", hex(back)).ok();
                        }
                        html += if bold { "font-weight:bold;" } else { "" };
                        html += if italic { "font-style:italic;" } else { "" };
                        html += "\">";
                    }
                    self.escape(text, &mut column, &mut html);
                    if formatted {
                        html += "</span>";
                    }
                }
            }
            if html.len() > MAX_LENGTH {
                html += "... truncated ...";
                break;
            }
        }
        html + "</pre></div></body></html>"
    }

    fn escape(&self, text: &str, column: &mut usize, html: &mut String) {
        for c in text.chars() {
            match c {
                '<' => *html += "&lt;",
                '>' => *html += "&gt;",
                '&' => *html += "&amp;",
                ' ' => *html += "&#32;",
                '\n' => {
                    *html += "<br>";
                    *column = 0;
                    continue;
                }
                '\t' => {
                    let next = (*column / self.defaults.tab_size + 1) * self.defaults.tab_size;
                    *html += &"&#32;".repeat(next - *column);
                    // IntelliJ counts the tab itself too, once past its stop.
                    *column = next;
                }
                c => html.push(c),
            }
            *column += 1;
        }
    }

    fn rtf(&self) -> String {
        let mut rtf = String::from("{\\rtf1\\ansi\\deff0{\\colortbl;");
        for color in &self.colors {
            let [red, green, blue] = jolt_ui::color_util::generic_rgb(*color);
            write!(rtf, "\\red{red}\\green{green}\\blue{blue};").ok();
        }
        rtf += "}\n{\\fonttbl";
        if self.has_font {
            let family = if self.defaults.monospaced { "\\fmodern" } else { "" };
            write!(rtf, "{{\\f1{family} {};}}", self.defaults.font).ok();
        }
        let background = self.background_id();
        let size = format!("\\fs{}", (self.defaults.font_size * 2. + 0.5).floor());
        write!(rtf, "}}\n\n\\s0\\box\\cbpat{background}\\cb{background}\\cf{FOREGROUND}{size}\n").ok();
        let (mut foreground, mut font, mut style) = (None, false, None);
        let write_style = |rtf: &mut String, (bold, italic): (bool, bool)| {
            *rtf += if italic { "\\i" } else { "\\i0" };
            *rtf += if bold { "\\b\n" } else { "\\b0\n" };
        };
        for output in &self.outputs {
            match output {
                Output::Foreground(id) => {
                    writeln!(rtf, "\\cf{id}").ok();
                    foreground = Some(*id);
                }
                Output::Background(id) => {
                    if *id == background {
                        // `\chcbpat` with the default background doesn't work in Word.
                        rtf += "\\plain";
                        rtf += &size;
                        if font {
                            rtf += "\\f1\n";
                        }
                        if let Some(id) = foreground {
                            writeln!(rtf, "\\cf{id}").ok();
                        }
                        if let Some(style) = style {
                            write_style(&mut rtf, style);
                        }
                    } else {
                        write!(rtf, "\\chcbpat{id}").ok();
                    }
                    writeln!(rtf, "\\cb{id}").ok();
                }
                Output::Font => {
                    rtf += "\\f1\n";
                    font = true;
                }
                Output::Style { bold, italic } => {
                    write_style(&mut rtf, (*bold, *italic));
                    style = Some((*bold, *italic));
                }
                Output::Text(text) => {
                    rtf.push('\n');
                    for unit in text.encode_utf16() {
                        match u8::try_from(unit).ok().filter(u8::is_ascii).map(char::from) {
                            None => {
                                write!(rtf, "\\u{unit:04}?").ok();
                            }
                            Some('\t') => rtf += "\\tab\n",
                            Some('\n') => rtf += RTF_LINE_BREAK,
                            Some(c) => {
                                if matches!(c, '\\' | '{' | '}') {
                                    rtf.push('\\');
                                }
                                rtf.push(c);
                            }
                        }
                    }
                }
            }
            if rtf.len() > MAX_LENGTH {
                rtf += "... truncated ...";
                break;
            }
        }
        rtf + "\\par}"
    }
}

/// `calcIndentSymbolsToStrip`: where the text starts with the lines' common indentation left out,
/// and how many characters that is.
fn strip_indent(document: &Document, range: &Range<usize>) -> (usize, usize) {
    let (first, last) = (document.position_of(range.start).0, document.position_of(range.end).0);
    let mut common = usize::MAX;
    for line in first..=last {
        let start = document.char_index(line, 0);
        let end = start + document.line_len(line);
        let limit = end.min(range.end).min(start.saturating_add(common));
        let indent = (start..limit).find(|at| !matches!(document.char_at(line, *at - start), Some(' ' | '\t'))).unwrap_or(end) - start;
        if start + indent < end {
            common = common.min(indent);
        }
        if common == 0 {
            break;
        }
    }
    let start = document.char_index(first, 0);
    ((start.saturating_add(common)).max(range.start).min(start + document.line_len(first)), common)
}

/// The characters `ranges` as rich text, `looks` being those of the ones that have any, in order.
pub(crate) fn rich(
    document: &Document,
    ranges: &[Range<usize>],
    defaults: &Defaults,
    looks: impl Fn(Range<usize>) -> Vec<(Range<usize>, Look)>,
) -> Rich {
    let (start, strip) = match ranges {
        [range] => strip_indent(document, range),
        _ => (ranges.first().map_or(0, |range| range.start), 0),
    };
    let mut info = SyntaxInfo::new(defaults, strip);
    for (index, range) in ranges.iter().enumerate() {
        if index > 0 {
            info.next_caret();
        }
        let mut at = if index == 0 { start } else { range.start };
        while at < range.end && info.length <= MAX_LENGTH {
            let end = range.end.min(at + PART);
            for (span, look) in looks(at..end) {
                let (from, to) = (span.start.max(at), span.end.min(end));
                if from < to {
                    plain(&mut info, &document.text(at, from));
                    info.token(&document.text(from, to), look);
                    at = to;
                }
            }
            plain(&mut info, &document.text(at, end));
            at = end;
        }
    }
    info.flush();
    Rich { html: info.html(), rtf: info.rtf() }
}

/// Text between highlighted tokens: the white space in it is a token of its own.
fn plain(info: &mut SyntaxInfo, mut text: &str) {
    while let Some(first) = text.chars().next() {
        let space = first.is_whitespace();
        let end = text.find(|c: char| c.is_whitespace() != space).unwrap_or(text.len());
        info.token(&text[..end], Look::default());
        text = &text[end..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Defaults {
        Defaults {
            foreground: Color::from_rgb(0),
            background: Color::from_rgb(0xFFFFFF),
            font: "Mono".into(),
            monospaced: true,
            font_size: 13.,
            tab_size: 4,
        }
    }

    fn copied(text: &str, ranges: &[Range<usize>], looks: &[(Range<usize>, Look)]) -> Rich {
        rich(&Document::from_text(text), ranges, &defaults(), |_| looks.to_vec())
    }

    fn body(rich: &Rich) -> &str {
        let start = rich.html.find("pt;\">").unwrap() + 5;
        rich.html[start..].strip_suffix("</pre></div></body></html>").unwrap()
    }

    #[test]
    fn leaves_out_the_common_indentation() {
        let text = "    if a {\n        b\n    }\n";
        assert_eq!(body(&copied(text, &[4..26], &[])), "if&#32;a&#32;{<br>&#32;&#32;&#32;&#32;b<br>}");
        assert_eq!(body(&copied(text, &[0..11], &[])), "if&#32;a&#32;{<br>");
        assert_eq!(body(&copied(text, &[4..6, 19..20], &[])), "if<br>b");
    }

    #[test]
    fn colors_go_over_the_white_space_between_tokens() {
        let blue = Look { foreground: Some(Color::from_rgb(0x33B3)), bold: true, ..Default::default() };
        let rich = copied("fn pub x<y>", &[0..11], &[(0..2, blue), (3..6, blue)]);
        assert_eq!(body(&rich), "<span style=\"color:#0033b3;font-weight:bold;\">fn&#32;pub&#32;</span>x&lt;y&gt;");
    }

    #[test]
    fn rtf_escapes_what_is_not_ascii() {
        let rtf = copied("a\t{é\n", &[0..5], &[]).rtf;
        assert!(rtf.contains("\\f1\n\\i0\\b0\n\na\\tab\n\\{\\u0233?"), "{rtf}");
        assert!(rtf.ends_with("\\par}"));
    }
}
