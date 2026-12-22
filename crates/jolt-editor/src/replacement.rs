// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/impl/RegExReplacementBuilder.java
// - platform/usageView-impl/src/com/intellij/usages/impl/UsagePreviewPanel.kt (createPreviewBalloon, createPreviewHtml, TextView)

//! What a regular expression's match is replaced by, and the balloon that shows it at the match.

use gpui::{AnyElement, App, Bounds, IntoElement, ParentElement, Pixels, SharedString, Styled, Window, div, px};
use jolt_ui::ActiveTheme;
use jolt_ui::FontMetrics;
use jolt_ui::balloon::{self, BalloonStyle, Position};

/// A stretch of the replacement whose case is changed; without an end while it is open.
struct CaseConversionRegion {
    start: usize,
    end: Option<usize>,
    upper: bool,
}

/// `RegExReplacementBuilder`, over UTF-16 units as Java's strings are.
struct Builder<'a> {
    regex: &'a regex::Regex,
    /// None while only validating: what is wrong with a template doesn't depend on the match.
    captures: Option<&'a regex::Captures<'a>>,
    template: Vec<u16>,
    cursor: usize,
    replacement: Vec<u16>,
    regions: Vec<CaseConversionRegion>,
}

/// `RegExReplacementBuilder.createReplacement`: `template` with its groups (`$1`, `${name}`),
/// special characters (`\n`, `\t`, `\xNNNN`) and case conversions (`\l`, `\u`, `\L`, `\U`, `\E`);
/// an error for a malformed one.
pub(crate) fn create_replacement(regex: &regex::Regex, captures: &regex::Captures, template: &str) -> Result<String, String> {
    build(regex, Some(captures), template)
}

/// `RegExReplacementBuilder.validate`: the error a template has with any match.
pub(crate) fn validate(regex: &regex::Regex, template: &str) -> Result<(), String> {
    build(regex, None, template).map(|_| ())
}

fn build(regex: &regex::Regex, captures: Option<&regex::Captures>, template: &str) -> Result<String, String> {
    Builder { regex, captures, template: template.encode_utf16().collect(), cursor: 0, replacement: Vec::new(), regions: Vec::new() }
        .create()
        // `FindManagerBase.createMalformedReplacementException`.
        .map_err(|message| format!("Malformed replacement string: {message}"))
}

impl Builder<'_> {
    fn next(&mut self) -> Option<char> {
        let unit = *self.template.get(self.cursor)?;
        self.cursor += 1;
        // A surrogate is none of the characters looked for.
        Some(char::from_u32(unit as u32).unwrap_or('\u{FFFD}'))
    }

    fn create(mut self) -> Result<String, String> {
        while let Some(&unit) = self.template.get(self.cursor) {
            self.cursor += 1;
            match unit {
                0x5C => self.escaped_char()?,
                0x24 => self.group_value()?,
                _ => self.replacement.push(unit),
            }
        }
        Ok(self.result())
    }

    fn escaped_char(&mut self) -> Result<(), String> {
        let at = self.cursor;
        match self.next().ok_or("character to be escaped is missing")? {
            'n' => self.replacement.push(0x0A),
            'r' => self.replacement.push(0x0D),
            'b' => self.replacement.push(0x08),
            't' => self.replacement.push(0x09),
            'f' => self.replacement.push(0x0C),
            'x' => {
                let digits = self.template.get(self.cursor..self.cursor + 4).map(String::from_utf16_lossy);
                if let Some(code) = digits.and_then(|digits| u16::from_str_radix(&digits, 16).ok()) {
                    self.cursor += 4;
                    self.replacement.push(code);
                }
            }
            'l' => self.convert_character(false),
            'u' => self.convert_character(true),
            'L' => self.convert_region(false),
            'U' => self.convert_region(true),
            'E' => self.reset_conversion(),
            _ => self.replacement.push(self.template[at]),
        }
        Ok(())
    }

    fn group_value(&mut self) -> Result<(), String> {
        let next = self.next().ok_or("Illegal group reference: group index is missing")?;
        let group = if next == '{' {
            let start = self.cursor;
            while self.template.get(self.cursor).is_some_and(|&unit| u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_alphanumeric())) {
                self.cursor += 1;
            }
            let name = String::from_utf16_lossy(&self.template[start..self.cursor]);
            if name.is_empty() {
                return Err("named capturing group has 0 length name".into());
            }
            if self.next() != Some('}') {
                return Err("named capturing group is missing trailing '}'".into());
            }
            if name.starts_with(|c: char| c.is_ascii_digit()) {
                return Err(format!("capturing group name {{{name}}} starts with digit character"));
            }
            if !self.regex.capture_names().flatten().any(|group| group == name) {
                return Err(format!("No group with name <{name}>"));
            }
            self.captures.and_then(|captures| captures.name(&name))
        } else {
            // The first number is always a group; the largest group there is goes on with it.
            let mut number = next.to_digit(10).ok_or("Illegal group reference")? as usize;
            let count = self.regex.captures_len() - 1;
            while let Some(&unit) = self.template.get(self.cursor) {
                let Some(digit) = char::from_u32(unit as u32).and_then(|c| c.to_digit(10)) else { break };
                let longer = number * 10 + digit as usize;
                if count < longer {
                    break;
                }
                number = longer;
                self.cursor += 1;
            }
            if number > count {
                return Err(format!("No group {number}"));
            }
            self.captures.and_then(|captures| captures.get(number))
        };
        if let Some(group) = group {
            self.replacement.extend(group.as_str().encode_utf16());
        }
        Ok(())
    }

    fn result(mut self) -> String {
        let length = self.replacement.len();
        if let Some(last) = self.regions.last_mut() {
            last.end = Some(last.end.unwrap_or(length).min(length));
        }
        let mut result = String::new();
        let mut current = 0;
        for region in &self.regions {
            let end = region.end.unwrap_or(length);
            result.push_str(&String::from_utf16_lossy(&self.replacement[current..region.start]));
            let text = String::from_utf16_lossy(&self.replacement[region.start..end]);
            result.push_str(&if region.upper { text.to_uppercase() } else { text.to_lowercase() });
            current = end;
        }
        result.push_str(&String::from_utf16_lossy(&self.replacement[current..]));
        result
    }

    fn convert_character(&mut self, upper: bool) {
        let start = self.replacement.len();
        if self.regions.last().is_none_or(|last| last.end.is_some_and(|end| end <= start)) {
            self.regions.push(CaseConversionRegion { start, end: Some(start + 1), upper });
        }
    }

    fn convert_region(&mut self, upper: bool) {
        let start = self.replacement.len();
        if let Some(last) = self.regions.last_mut() {
            if last.start == start {
                (last.end, last.upper) = (None, upper);
                return;
            }
            if last.end.is_none() {
                if last.upper == upper {
                    return;
                }
                last.end = Some(start);
            }
        }
        self.regions.push(CaseConversionRegion { start, end: None, upper });
    }

    fn reset_conversion(&mut self) {
        let end = self.replacement.len();
        if let Some(last) = self.regions.last_mut() {
            if last.start >= end {
                self.regions.pop();
            } else if last.end.is_none() {
                last.end = Some(end);
            }
        }
    }
}

/// FindBundle `find.replace.invalid.replacement.string.title`.
pub const ERROR_TITLE: &str = "Replace Error";

/// `Messages.showErrorDialog` with a malformed replacement's message.
pub fn show_error(title: &'static str, message: String, window: &mut Window, cx: &mut App) {
    let options = jolt_ui::alert_dialog::AlertOptions {
        title: title.into(),
        message: message.into(),
        options: vec!["OK".into()],
        default: 0,
        icon: jolt_ui::alert_dialog::AlertIcon::Error,
        do_not_ask: None,
        help: false,
    };
    jolt_ui::alert_dialog::AlertDialog::show(options, window, |_, _| {}, cx);
}

/// A replacement shown at its match (`UsagePreviewPanel.showBalloon`, `LivePreview.showBalloon`).
#[derive(Clone, Debug, PartialEq)]
pub struct ReplacementPreview {
    /// The match, in characters.
    pub start: usize,
    pub end: usize,
    pub text: String,
    /// The side of the match it shows on, when there is room.
    pub position: Position,
    /// How far inside its window the balloon's layered pane is: a window's own border.
    pub pane_inset: f32,
}

/// `createPreviewHtml`: the longest replacement shown.
const PREVIEW_LENGTH: usize = 500;
/// `FlowLayout`'s gaps around `TextView`'s label.
const FLOW_GAP: f32 = 5.;
/// `LafCssProvider`: `pre { margin: 5px 0 }`. Swing's CSS takes a `px` as 1.3 pixels, and a
/// paragraph's insets are whole numbers.
const PRE_MARGIN: i32 = (5. * 1.3) as i32;

/// The balloon for a replacement, its tip at `target` in the window.
pub(crate) fn render(preview: &ReplacementPreview, target: (f32, f32), window: &mut Window, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    // `IdeTooltipManager.GRAPHITE_COLOR`, and `TextView`'s label color.
    let graphite = gpui::rgba(0x646464E6).into();
    let foreground: gpui::Hsla = gpui::rgb(if theme.is_dark() { 0xC8C8C8 } else { 0xF0F0F0 }).into();
    let style = BalloonStyle {
        fill: graphite,
        border: graphite,
        arc: theme.int("ToolTip.arc", 4) as f32,
        callout_shift: 0.,
        ..BalloonStyle::tooltip(theme)
    };
    let size = theme.ui_font_size;
    let (lines, family, margin): (Vec<String>, SharedString, i32) = if preview.text.is_empty() {
        // FindBundle `live.preview.empty.string`.
        (vec!["<empty string>".into()], theme.ui_font_family.clone(), 0)
    } else {
        let text = jolt_ui::strings::shorten_text_with_ellipsis(&preview.text, PREVIEW_LENGTH, 0).replace('\t', "    ");
        (text.split('\n').map(str::to_owned).collect(), theme.editor_font_family.clone(), PRE_MARGIN)
    };
    let font = if margin == 0 {
        jolt_ui::fonts::ui_font(&family)
    } else {
        // Swing's HTML views have no ligatures.
        gpui::Font { features: gpui::FontFeatures::disable_ligatures(), ..gpui::font(family.clone()) }
    };
    let metrics = FontMetrics::new(&family, size, gpui::FontWeight::NORMAL, cx);
    let width = lines.iter().map(|line| f32::from(jolt_ui::text_metrics::java_string_width(line, &font, size, window)));
    let width = width.fold(0., f32::max).round();
    let height = (2 * margin + metrics.height * lines.len() as i32) as f32;
    let rows = lines.into_iter().enumerate().map(|(row, line)| {
        div()
            .absolute()
            .left(px(FLOW_GAP))
            .top(px(FLOW_GAP) + metrics.top_for_baseline(margin + metrics.height * row as i32 + metrics.ascent))
            .line_height(metrics.line_height())
            .whitespace_nowrap()
            .child(line)
    });
    let content = (width + 2. * FLOW_GAP, height + 2. * FLOW_GAP);
    let content_element =
        div().relative().w(px(content.0)).h(px(content.1)).font(font).text_size(size).text_color(foreground).children(rows);
    let viewport = window.viewport_size();
    let inset = preview.pane_inset;
    let pane = (f32::from(viewport.width) - 2. * inset, f32::from(viewport.height) - 2. * inset);
    let mut placement = balloon::place(&style, content, (target.0 - inset, target.1 - inset), preview.position, pane);
    placement.x += inset;
    placement.y += inset;
    placement.target = (placement.target.0 + inset, placement.target.1 + inset);
    balloon::render(&style, &placement, 1., content_element.into_any_element(), window, cx)
}

/// `UsagePreviewPanel.insideVisibleArea` (and `SearchResults`'s): whether a match starting at
/// `point` in the text shows in the view of `size` scrolled to `scroll`, or within a line of it.
pub(crate) fn inside_visible_area(point: (f32, f32), scroll: gpui::Point<Pixels>, size: gpui::Size<Pixels>, line_height: Pixels) -> bool {
    let area = Bounds::new(gpui::point(scroll.x, scroll.y - line_height), gpui::size(size.width, size.height + line_height * 2.));
    area.contains(&gpui::point(px(point.0), px(point.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replace(pattern: &str, text: &str, template: &str) -> Result<String, String> {
        let regex = regex::Regex::new(pattern).unwrap();
        create_replacement(&regex, &regex.captures(text).unwrap(), template)
    }

    #[test]
    fn groups() {
        assert_eq!(replace("(l)et", "let", "$1ong").unwrap(), "long");
        assert_eq!(replace("(?<first>l)(e)t", "let", "${first}-$2-$0").unwrap(), "l-e-let");
        // Two digits only when there are as many groups.
        assert_eq!(replace("(l)et", "let", "$10").unwrap(), "l0");
        // A group that took no part is empty.
        assert_eq!(replace("(x)?let", "let", "[$1]").unwrap(), "[]");
    }

    #[test]
    fn special_characters() {
        assert_eq!(replace("a", "a", r"\n\t\\\$1\x0041\q").unwrap(), "\n\t\\$1Aq");
    }

    #[test]
    fn case_conversions() {
        assert_eq!(replace("(foo)(BAR)", "fooBAR", r"\u$1\l$2").unwrap(), "FoobAR");
        assert_eq!(replace("(foo)(BAR)", "fooBAR", r"\U$1\E-\L$2\E!").unwrap(), "FOO-bar!");
        assert_eq!(replace("(foo)", "foo", r"\U$1").unwrap(), "FOO");
        assert_eq!(replace("(foo)", "foo", r"$1\U").unwrap(), "foo");
    }

    #[test]
    fn malformed() {
        for (template, message) in [
            ("$", "Illegal group reference: group index is missing"),
            ("$x", "Illegal group reference"),
            ("$9", "No group 9"),
            ("x\\", "character to be escaped is missing"),
            ("${}", "named capturing group has 0 length name"),
            ("${a", "named capturing group is missing trailing '}'"),
            ("${1a}", "capturing group name {1a} starts with digit character"),
            ("${ab}", "No group with name <ab>"),
        ] {
            let error = format!("Malformed replacement string: {message}");
            assert_eq!(replace("(l)et", "let", template).unwrap_err(), error);
            assert_eq!(validate(&regex::Regex::new("(l)et").unwrap(), template), Err(error));
        }
    }
}
