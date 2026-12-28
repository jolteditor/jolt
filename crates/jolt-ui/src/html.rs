// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/util/src/com/intellij/openapi/util/text/HtmlChunk.java.

//! The simple HTML of IntelliJ's messages (what `HtmlChunk` builds) as runs of text for
//! [`crate::wrapped_text`]: bold, code, links, gray spans, line breaks and entities.

use gpui::{Font, Hsla, SharedString};

use crate::wrapped_text::Run;

/// The pane's fonts and colors.
pub struct HtmlStyle {
    pub font: Font,
    pub bold: Font,
    pub color: Hsla,
    pub link: Hsla,
}

pub struct HtmlRun {
    pub run: Run,
    /// Whether it is in a `<code>`, which has no look of its own here.
    pub code: bool,
    /// Where it leads.
    pub link: Option<SharedString>,
}

/// CSS's `gray`.
fn gray() -> Hsla {
    gpui::rgb(0x808080).into()
}

/// The color that a tag's style gives its text: `gray`, or one written as [`color_text`] does.
pub(crate) fn text_color(tag: &str) -> Option<Hsla> {
    let declarations = attribute(tag, "style")?.split(';').filter_map(|part| part.split_once(':'));
    let value = declarations.filter(|(name, _)| name.trim() == "color").last()?.1.trim();
    if value == "gray" { Some(gray()) } else { value.strip_prefix('#').and_then(jolt_theme::Color::from_hex).map(crate::hsla) }
}

/// `ColorUtil.toHtmlColor`.
pub fn color_text(color: Hsla) -> String {
    let color = color.to_rgb();
    let [red, green, blue] = [color.r, color.g, color.b].map(|part| (part * 255.).round() as u8);
    format!("#{red:02x}{green:02x}{blue:02x}")
}

/// The value of `name` in a tag.
pub(crate) fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let value = &tag[tag.find(&format!("{name}="))? + name.len() + 1..];
    let quote = value.chars().next().filter(|quote| matches!(quote, '"' | '\''))?;
    value[1..].split(quote).next()
}

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "quot" => '"',
        "#39" | "apos" => '\'',
        "nbsp" => '\u{A0}',
        _ => return None,
    })
}

/// `text` with its entities decoded.
pub(crate) fn decoded(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        result.push_str(&rest[..start]);
        rest = &rest[start..];
        let found = rest.find(';').filter(|end| *end <= 8).and_then(|end| Some((entity(&rest[1..end])?, end)));
        let (decoded, end) = found.unwrap_or(('&', 0));
        result.push(decoded);
        rest = &rest[end + 1..];
    }
    result + rest
}

/// Whether a component shows `text` as HTML (`BasicHTML.isHTMLString`).
pub fn is_html(text: &str) -> bool {
    text.get(..6).is_some_and(|start| start.eq_ignore_ascii_case("<html>"))
}

/// The runs of `html`, `<br>` as a newline. White space collapses; unknown tags are dropped.
pub fn runs(html: &str, style: &HtmlStyle) -> Vec<HtmlRun> {
    let mut runs: Vec<HtmlRun> = Vec::new();
    let (mut bold, mut code, mut italic) = (0, 0, 0);
    // The spans' colors, the innermost last.
    let mut spans: Vec<Option<Hsla>> = Vec::new();
    let mut link: Option<SharedString> = None;
    let mut after_space = true;
    let mut rest = html;
    let mut text = String::new();
    loop {
        let tag = rest.find('<').and_then(|start| Some((start, start + rest[start..].find('>')?)));
        for ch in rest[..tag.map_or(rest.len(), |(start, _)| start)].chars() {
            let space = matches!(ch, ' ' | '\n' | '\t' | '\r');
            if !space {
                text.push(ch);
            } else if !after_space {
                text.push(' ');
            }
            after_space = space;
        }
        let name = tag.map(|(start, end)| {
            let tag = &rest[start + 1..end];
            (tag, tag.trim_end_matches('/').split_whitespace().next().unwrap_or("").to_ascii_lowercase())
        });
        if let Some((_, "br")) = name.as_ref().map(|(tag, name)| (tag, name.as_str())) {
            text.push('\n');
            after_space = true;
        }
        if !text.is_empty() {
            let color = if link.is_some() { style.link } else { spans.iter().rev().find_map(|color| *color).unwrap_or(style.color) };
            let mut font = if bold > 0 { style.bold.clone() } else { style.font.clone() };
            if italic > 0 {
                font.style = gpui::FontStyle::Italic;
            }
            let run = Run::new(decoded(&std::mem::take(&mut text)), font, color);
            runs.push(HtmlRun { run, code: code > 0, link: link.clone() });
        }
        let Some(((tag, name), (_, end))) = name.zip(tag) else { return runs };
        match name.as_str() {
            "b" | "strong" => bold += 1,
            "/b" | "/strong" => bold -= 1,
            "i" | "em" => italic += 1,
            "/i" | "/em" => italic -= 1,
            "code" => code += 1,
            "/code" => code -= 1,
            "span" => spans.push(text_color(tag)),
            "/span" => drop(spans.pop()),
            "a" => link = attribute(tag, "href").map(|href| decoded(href).into()),
            "/a" => link = None,
            _ => {}
        }
        rest = &rest[end + 1..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(html: &str) -> Vec<(String, bool, Option<String>)> {
        let font = gpui::font("a");
        let style = HtmlStyle { font: font.clone(), bold: font.bold(), color: gpui::black(), link: gpui::blue() };
        runs(html, &style)
            .into_iter()
            .map(|HtmlRun { run, link, .. }| (run.text.to_string(), run.color == gray(), link.map(|link| link.to_string())))
            .collect()
    }

    #[test]
    fn a_problems_message() {
        let html = "a &lt; b<br/>\u{A0}c &amp;&nbsp;<span style=\"color: gray\">rustc(</span><a href=\"https://e.org/?a&amp;b\">E1</a>";
        assert_eq!(
            texts(html),
            [
                ("a < b\n".to_owned(), false, None),
                ("\u{A0}c &\u{A0}".to_owned(), false, None),
                ("rustc(".to_owned(), true, None),
                ("E1".to_owned(), false, Some("https://e.org/?a&b".to_owned())),
            ]
        );
    }

    #[test]
    fn a_style_colors_its_text() {
        let color = crate::hsla(jolt_theme::Color::from_rgb(0x6F737A));
        let tag = format!("span style='font-size: 9; color: {}'", color_text(color));
        assert_eq!(text_color(&tag), Some(color));
        assert_eq!(text_color("span style=\"color:gray\""), Some(gray()));
        assert_eq!(text_color("span style=\"background-color: gray\""), None);
    }

    #[test]
    fn white_space_collapses() {
        assert_eq!(texts("a \n b"), [("a b".to_owned(), false, None)]);
        assert_eq!(texts("a & b"), [("a & b".to_owned(), false, None)]);
    }
}
