//! Syntax highlighting: the document's syntax tree, made while drawing or in the background, and
//! the color scheme's attributes for what it captures.

use std::ops::Range;
use std::time::Duration;

use gpui::{FontStyle, FontWeight};
use jolt_theme::{EffectType, FontStyle as SchemeFontStyle, TextAttributes};
use jolt_ui::documentation_pane::CodeSpan;

use super::*;

/// How long drawing may wait for the syntax tree. After an edit it takes far less; a file that
/// needs longer shows its colors once the background has parsed it.
pub(super) const PARSE_BUDGET: Duration = Duration::from_millis(5);

/// The last painted highlights, by the text's version and the characters asked for.
pub(super) type Cache = Rc<std::cell::RefCell<Option<Cached>>>;
pub(super) struct Cached {
    version: Option<(u64, bool)>,
    names: Rc<Vec<jolt_syntax::Span>>,
    ranges: Vec<Range<usize>>,
    spans: Rc<Vec<jolt_syntax::Span>>,
}

/// Characters of the shown document and their attributes.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Styled {
    range: Range<usize>,
    color: Option<Hsla>,
    font_style: SchemeFontStyle,
    /// The color of a line under them.
    underline: Option<Hsla>,
}

/// The columns of a line of `len` characters from `first` on that `styles` underline, with the color.
pub(super) fn underlined(styles: &[Styled], first: usize, len: usize) -> impl Iterator<Item = (usize, usize, Hsla)> {
    let styles = &styles[styles.partition_point(|style| style.range.end <= first)..];
    let styles = styles.iter().take_while(move |style| style.range.start < first + len);
    styles.filter_map(move |style| Some((style.range.start.max(first) - first, style.range.end.min(first + len) - first, style.underline?)))
}

#[cfg(test)]
impl Styled {
    fn plain(range: Range<usize>, color: Hsla) -> Self {
        Self { range, color: Some(color), font_style: SchemeFontStyle::Plain, underline: None }
    }
}

/// The attributes of a key no bundled scheme has: bold and italic as the Markdown plugin's
/// `colorSchemes/MarkdownDefault.xml` sets them, and Jolt's own choice of bold headings.
fn default_attributes(key: &str) -> Option<&'static TextAttributes> {
    const fn styled(font_style: SchemeFontStyle) -> TextAttributes {
        TextAttributes {
            foreground: None,
            background: None,
            effect_color: None,
            error_stripe: None,
            effect_type: EffectType::Boxed,
            font_style,
        }
    }
    static BOLD: TextAttributes = styled(SchemeFontStyle::Bold);
    static ITALIC: TextAttributes = styled(SchemeFontStyle::Italic);
    match key {
        "MARKDOWN_BOLD" | "MARKDOWN_HEADER_LEVEL_1" => Some(&BOLD),
        "MARKDOWN_ITALIC" => Some(&ITALIC),
        _ => None,
    }
}

/// How text looks when copied with the colors of `scheme`.
pub(super) fn looks(spans: Vec<jolt_syntax::Span>, scheme: &jolt_theme::EditorColorsScheme) -> Vec<(Range<usize>, crate::rich_copy::Look)> {
    let look = |span: jolt_syntax::Span| {
        let attributes = span.keys.iter().find_map(|key| scheme.attributes(key).or_else(|| default_attributes(key)))?;
        let look = crate::rich_copy::Look {
            foreground: attributes.foreground,
            background: attributes.background,
            bold: matches!(attributes.font_style, SchemeFontStyle::Bold | SchemeFontStyle::BoldItalic),
            italic: matches!(attributes.font_style, SchemeFontStyle::Italic | SchemeFontStyle::BoldItalic),
        };
        Some((span.range, look))
    };
    spans.into_iter().filter_map(look).collect()
}

/// The colors of some code shown outside an editor, in a language that a text names.
pub fn code_spans(language: Option<&str>, code: &str, cx: &App) -> Vec<CodeSpan> {
    let Some(language) = language.and_then(jolt_syntax::Language::named) else { return Vec::new() };
    let (syntax, rope) = (jolt_syntax::Syntax::new(language), ropey::Rope::from_str(code));
    if !syntax.parse(&rope, None) {
        return Vec::new();
    }
    let theme = cx.theme();
    let plain = jolt_ui::current_theme::editor::foreground(theme);
    let look = |span: jolt_syntax::Span| {
        let attributes = span.keys.iter().find_map(|key| theme.scheme_attributes(key).or_else(|| default_attributes(key)))?;
        Some(CodeSpan {
            range: span.range,
            // Text in the editor's own color is as if not highlighted.
            color: attributes.foreground.map(hsla).filter(|color| *color != plain),
            bold: matches!(attributes.font_style, SchemeFontStyle::Bold | SchemeFontStyle::BoldItalic),
            italic: matches!(attributes.font_style, SchemeFontStyle::Italic | SchemeFontStyle::BoldItalic),
        })
    };
    let shown = |span: &CodeSpan| span.color.is_some() || span.bold || span.italic;
    syntax.highlights(&rope, 0..rope.len_bytes()).into_iter().filter_map(look).filter(shown).collect()
}

/// `styles` with the text in `ranges` in `color`: a highlighter's foreground goes over the
/// syntax's, whose font style stays (`IterationState.reinit` merges their attributes). Both are in
/// the text's order.
pub(super) fn recolored(styles: Vec<Styled>, ranges: impl Iterator<Item = Range<usize>>, color: Hsla) -> Vec<Styled> {
    restyled(styles, ranges, Some(color), SchemeFontStyle::Plain)
}

/// The same with a font style, which goes over the syntax's unless it is plain, and maybe without a color.
pub(super) fn restyled(
    styles: Vec<Styled>,
    ranges: impl Iterator<Item = Range<usize>>,
    color: Option<Hsla>,
    font_style: SchemeFontStyle,
) -> Vec<Styled> {
    let plain = |range| Styled { range, color, font_style, underline: None };
    let mut styles = std::collections::VecDeque::from(styles);
    let mut result = Vec::with_capacity(styles.len());
    for range in ranges.filter(|range| !range.is_empty()) {
        let mut done = range.start;
        while let Some(style) = styles.pop_front_if(|style| style.range.start < range.end) {
            let (start, end) = (style.range.start.max(range.start), style.range.end.min(range.end));
            if style.range.start < range.start {
                result.push(Styled { range: style.range.start..style.range.end.min(range.start), ..style.clone() });
            }
            if start < end {
                if done < start {
                    result.push(plain(done..start));
                }
                let font_style = if font_style == SchemeFontStyle::Plain { style.font_style } else { font_style };
                result.push(Styled { range: start..end, color: color.or(style.color), font_style, ..style.clone() });
                done = end;
            }
            if style.range.end > range.end {
                styles.push_front(Styled { range: range.end..style.range.end, ..style });
                break;
            }
        }
        if done < range.end {
            result.push(plain(done..range.end));
        }
    }
    result.extend(styles);
    result
}

impl Editor {
    /// Takes the language of the file at `path`, for a text that isn't read from it.
    pub fn set_language(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        Arc::make_mut(&mut self.document).set_language(path);
        self.parsing = None;
        self.wrap_by_name(cx);
        cx.notify();
    }

    pub(super) fn ensure_parsed(&mut self, cx: &mut Context<Self>) {
        if !self.document.needs_parsing() || self.parsing.is_some() || self.document.parse(Some(PARSE_BUDGET)) {
            return;
        }
        let document = self.document.clone();
        let parsed = cx.background_spawn(async move { document.parse(None) });
        self.parsing = Some(cx.spawn(async move |editor, cx| {
            // A text that can't be parsed keeps its task, so it isn't tried again.
            if parsed.await {
                editor
                    .update(cx, |editor, cx| {
                        editor.parsing = None;
                        cx.notify();
                    })
                    .ok();
            }
        }));
    }
}

impl Frame {
    /// The attributes of the lines `lines`, in the text's order.
    pub(super) fn syntax_styles(&self, lines: Range<usize>, width: Pixels, cx: &App) -> Vec<Styled> {
        let source = self.projection.as_ref().map_or(&self.document, |projection| &projection.source);
        let version = source.syntax().map(jolt_syntax::Syntax::version);
        if version.is_none() && self.names.is_empty() && !source.is_template() {
            return Vec::new();
        }
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for line in lines {
            let start = self.document.char_index(line, 0);
            let len = self.document.line_len(line);
            let (from, to) = shown_columns(len, self.scroll.x, width, &self.metrics);
            let shown = start + from.min(len)..start + to.min(len);
            let range = self.projection.as_ref().map_or(shown.clone(), |projection| projection.source_range(shown));
            match ranges.last_mut() {
                // Whole lines are asked for together, with the line breaks between them.
                Some(last) if from == 0 && range.start <= last.end + 2 => last.end = last.end.max(range.end),
                _ => ranges.push(range),
            }
        }
        let mut cache = self.highlights.borrow_mut();
        let spans = match &*cache {
            Some(cached)
                if cached.version == version
                    && !source.is_template()
                    && Rc::ptr_eq(&cached.names, &self.names)
                    && cached.ranges == ranges =>
            {
                cached.spans.clone()
            }
            _ => {
                let spans = Rc::new(
                    ranges
                        .iter()
                        .flat_map(|range| semantic::merged(source.highlights(range.clone()), &self.names, range.clone()))
                        .collect::<Vec<_>>(),
                );
                *cache = Some(Cached { version, names: self.names.clone(), ranges, spans: spans.clone() });
                spans
            }
        };
        let theme = cx.theme();
        let mut styles = Vec::new();
        for span in spans.iter() {
            let Some(attributes) = span.keys.iter().find_map(|key| theme.scheme_attributes(key).or_else(|| default_attributes(key))) else {
                continue;
            };
            let color = attributes.foreground.map(hsla);
            let underline = (attributes.effect_type == EffectType::LineUnderscore).then_some(attributes.effect_color).flatten().map(hsla);
            let shown = match &self.projection {
                Some(projection) => projection.shown_ranges(span.range.clone()),
                None => vec![span.range.clone()],
            };
            styles.extend(shown.into_iter().map(|range| Styled { range, color, font_style: attributes.font_style, underline }));
        }
        styles
    }

    /// Leaves the signs of wraps out of the text. Gives where those that show are, and their color.
    pub(super) fn wrap_signs(&self, styles: Vec<Styled>, lines: Range<usize>, cx: &App) -> (Vec<Styled>, Vec<Position>, Hsla) {
        let color = cx.theme().scheme_color("SOFT_WRAP_SIGN_COLOR").unwrap_or(self.colors.text);
        let Some(projection) = self.projection.as_ref().filter(|_| !lines.is_empty()) else { return (styles, Vec::new(), color) };
        let last = lines.end - 1;
        let shown = self.document.char_index(lines.start, 0)..self.document.char_index(last, self.document.line_len(last));
        let caret = |at: usize| projection.logical(self.document_position(at)).line == projection.logical(self.caret).line;
        let all = cx.try_global::<crate::GeneralSettings>().is_some_and(|settings| settings.all_wrap_signs);
        let signs: Vec<_> = projection.wrap_signs(shown).collect();
        let seen = signs.iter().filter(|sign| all || caret(sign.start));
        let places = seen.flat_map(|sign| [sign.start, sign.end - 1]).map(|at| self.document_position(at)).collect();
        (recolored(styles, signs.into_iter(), gpui::transparent_black()), places, color)
    }

    /// Where the placeholders of what is folded show in the lines `lines`.
    pub(super) fn placeholders(&self, lines: Range<usize>) -> Vec<Range<usize>> {
        let Some(projection) = self.projection.as_ref().filter(|_| !lines.is_empty()) else { return Vec::new() };
        let last = lines.end - 1;
        let shown = self.document.char_index(lines.start, 0)..self.document.char_index(last, self.document.line_len(last));
        projection.placeholders(shown).into_iter().map(|(_, shown)| shown).collect()
    }

    /// The placeholders in their own color and font style (`FOLDED_TEXT_ATTRIBUTES`).
    pub(super) fn with_placeholders(&self, styles: Vec<Styled>, lines: Range<usize>, cx: &App) -> Vec<Styled> {
        let Some(folded) = cx.theme().scheme_attributes("FOLDED_TEXT_ATTRIBUTES") else { return styles };
        restyled(styles, self.placeholders(lines).into_iter(), folded.foreground.map(hsla), folded.font_style)
    }

    fn document_position(&self, at: usize) -> Position {
        let (line, column) = self.document.position_of(at);
        Position { line, column }
    }

    pub(super) fn shape_line(&self, line: usize, display: &DisplayLine, styles: &[Styled], window: &Window) -> LaidOut {
        let run = |len, style: Option<&Styled>| {
            let mut font = self.font.clone();
            match style.map(|style| style.font_style).unwrap_or_default() {
                SchemeFontStyle::Plain => {}
                SchemeFontStyle::Bold => font.weight = FontWeight::BOLD,
                SchemeFontStyle::Italic => font.style = FontStyle::Italic,
                SchemeFontStyle::BoldItalic => (font.weight, font.style) = (FontWeight::BOLD, FontStyle::Italic),
            }
            TextRun {
                len,
                font,
                color: style.and_then(|style| style.color).unwrap_or(self.colors.text),
                background_color: None,
                underline: None,
                strikethrough: None,
            }
        };
        let first = self.document.char_index(line, 0) + display.first_column;
        let last = first + display.starts.len() - 1;
        let mut runs = Vec::new();
        let mut done = 0;
        for style in &styles[styles.partition_point(|style| style.range.end <= first)..] {
            if style.range.start >= last {
                break;
            }
            let start = display.starts[style.range.start.max(first) - first];
            let end = display.starts[style.range.end.min(last) - first];
            if start > done {
                runs.push(run(start - done, None));
            }
            if end > start.max(done) {
                runs.push(run(end - start.max(done), Some(style)));
                done = end;
            }
        }
        if done < display.text.len() || runs.is_empty() {
            runs.push(run(display.text.len() - done, None));
        }
        display.shape(self.font_size, &runs, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_color_their_text_over_the_syntax() {
        let (syntax, found) = (gpui::red(), gpui::black());
        let of = |range, color| Styled { font_style: SchemeFontStyle::Bold, ..Styled::plain(range, color) };
        let styles = vec![of(0..4, syntax), of(6..10, syntax), of(12..14, syntax)];
        let shown = recolored(styles, [1..2, 3..7, 8..8, 20..22].into_iter(), found);
        let expected = vec![
            of(0..1, syntax),
            of(1..2, found),
            of(2..3, syntax),
            of(3..4, found),
            Styled::plain(4..6, found),
            of(6..7, found),
            of(7..10, syntax),
            of(12..14, syntax),
            Styled::plain(20..22, found),
        ];
        assert_eq!(shown, expected);
    }
}
