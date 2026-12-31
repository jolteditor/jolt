//! Syntax highlighting: the document's syntax tree, made while drawing or in the background, and
//! the color scheme's attributes for what it captures.

use std::ops::Range;
use std::time::Duration;

use gpui::FontStyle;
use jolt_syntax::Backdrop;
use jolt_theme::{Color, EditorColorsScheme, EffectType, FontStyle as SchemeFontStyle, TextAttributes};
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
    has_separators: bool,
    shown: Highlighted,
}

/// What some characters of the source text are, in its order.
#[derive(Clone, Default)]
struct Highlighted {
    spans: Rc<Vec<jolt_syntax::Span>>,
    backdrops: Rc<Vec<(Backdrop, Range<usize>)>>,
    /// Where declarations start that have a line above them; none unless such lines are shown.
    separators: Rc<Vec<usize>>,
}

/// Characters of the shown document and their attributes.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Styled {
    range: Range<usize>,
    color: Option<Hsla>,
    background: Option<Hsla>,
    font_style: SchemeFontStyle,
    effects: Effects,
}

impl Styled {
    fn plain(range: Range<usize>, color: Option<Hsla>, font_style: SchemeFontStyle) -> Self {
        Self { range, color, background: None, font_style, effects: Effects::default() }
    }

    pub(super) fn contains(&self, offset: usize) -> bool {
        self.range.contains(&offset)
    }

    /// The characters with a background, and its color.
    pub(super) fn filled(&self) -> Option<(&Range<usize>, Hsla)> {
        Some((&self.range, self.background?))
    }

    /// Those with a frame, and its color.
    pub(super) fn framed(&self) -> Option<(&Range<usize>, Hsla)> {
        Some((&self.range, self.effects.frame.map(hsla)?))
    }
}

/// `TextAttributesEffectsBuilder.EffectSlot`: a place shows one of each.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Effects {
    underline: Option<(EffectType, Color)>,
    strikeout: Option<Color>,
    frame: Option<Color>,
    is_faded: bool,
}

impl Effects {
    fn of(attributes: &TextAttributes) -> Self {
        let (color, kind) = (attributes.effect_color, attributes.effect_type);
        match kind {
            EffectType::Strikeout => Self { strikeout: color, ..Self::default() },
            EffectType::Boxed => Self { frame: color, ..Self::default() },
            EffectType::Faded => Self { is_faded: is_faded(attributes), ..Self::default() },
            _ => Self { underline: color.map(|color| (kind, color)), ..Self::default() },
        }
    }

    fn over(self, under: Self) -> Self {
        Self {
            underline: self.underline.or(under.underline),
            strikeout: self.strikeout.or(under.strikeout),
            frame: self.frame.or(under.frame),
            is_faded: self.is_faded || under.is_faded,
        }
    }
}

/// Whether text with `attributes` is faded; like every effect, it takes a color to be one, though that doesn't show.
pub(super) fn is_faded(attributes: &TextAttributes) -> bool {
    attributes.effect_type == EffectType::Faded && attributes.effect_color.is_some()
}

/// What a scheme sets for some text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Attributes {
    foreground: Option<Color>,
    background: Option<Color>,
    is_bold: bool,
    is_italic: bool,
    effects: Effects,
}

impl Attributes {
    /// `LayeredTextAttributes.create`: those of the span's keys over those of what it is in (`TextAttributes.merge`).
    fn of(span: &jolt_syntax::Span, scheme: &EditorColorsScheme) -> Option<Self> {
        let mut merged: Option<Self> = None;
        for keys in std::iter::once(&span.keys).chain(&span.outer) {
            let Some(attributes) = keys.iter().find_map(|key| scheme.attributes(key)) else { continue };
            let above = merged.unwrap_or_default();
            if super::console::TERMINAL_COLORS.contains(keys) {
                merged = Some(Self { foreground: above.foreground.or(attributes.foreground), ..above });
                continue;
            }
            merged = Some(Self {
                foreground: above.foreground.or(attributes.foreground),
                background: above.background.or(attributes.background.filter(|_| !has_backdrop(keys))),
                is_bold: above.is_bold || matches!(attributes.font_style, SchemeFontStyle::Bold | SchemeFontStyle::BoldItalic),
                is_italic: above.is_italic || matches!(attributes.font_style, SchemeFontStyle::Italic | SchemeFontStyle::BoldItalic),
                effects: above.effects.over(Effects::of(attributes)),
            });
        }
        merged
    }

    fn font_style(&self) -> SchemeFontStyle {
        match (self.is_bold, self.is_italic) {
            (false, false) => SchemeFontStyle::Plain,
            (true, false) => SchemeFontStyle::Bold,
            (false, true) => SchemeFontStyle::Italic,
            (true, true) => SchemeFontStyle::BoldItalic,
        }
    }
}

/// Whether the background of `keys` is behind the text's lines instead of the text (see [`Backdrop`]).
fn has_backdrop(keys: jolt_syntax::Keys) -> bool {
    [Backdrop::BlockQuote, Backdrop::CodeFence, Backdrop::CodeSpan].iter().any(|kind| keys.first() == Some(&kind.key()))
}

/// The columns of a line of `len` characters from `first` on that `styles` give an effect.
pub(super) fn with_effects(styles: &[Styled], first: usize, len: usize) -> impl Iterator<Item = (Range<usize>, EffectType, Hsla)> {
    let styles = &styles[styles.partition_point(|style| style.range.end <= first)..];
    let styles = styles.iter().take_while(move |style| style.range.start < first + len);
    styles.flat_map(move |style| {
        let columns = style.range.start.max(first) - first..style.range.end.min(first + len) - first;
        let strikeout = style.effects.strikeout.map(|color| (EffectType::Strikeout, color));
        let effects = style.effects.underline.into_iter().chain(strikeout);
        effects.map(move |(kind, color)| (columns.clone(), kind, hsla(color)))
    })
}

/// How text looks when copied with the colors of `scheme`.
pub(super) fn looks(spans: Vec<jolt_syntax::Span>, scheme: &EditorColorsScheme) -> Vec<(Range<usize>, crate::rich_copy::Look)> {
    let look = |span: jolt_syntax::Span| {
        let attributes = Attributes::of(&span, scheme)?;
        let look = crate::rich_copy::Look {
            foreground: attributes.foreground,
            background: attributes.background,
            bold: attributes.is_bold,
            italic: attributes.is_italic,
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
    let scheme = cx.theme().popup_scheme();
    let plain = hsla(scheme.default_foreground());
    let look = |span: jolt_syntax::Span| {
        let attributes = Attributes::of(&span, scheme)?;
        Some(CodeSpan {
            range: span.range,
            // Text in the editor's own color is as if not highlighted.
            color: attributes.foreground.map(hsla).filter(|color| *color != plain),
            bold: attributes.is_bold,
            italic: attributes.is_italic,
        })
    };
    let shown = |span: &CodeSpan| span.color.is_some() || span.bold || span.italic;
    syntax.highlights(&rope, 0..rope.len_bytes()).into_iter().filter_map(look).filter(shown).collect()
}

/// `styles` with the text in `ranges` in `color`: a highlighter's foreground goes over the
/// syntax's, whose font style stays (`IterationState.reinit` merges their attributes). Both are in
/// the text's order.
pub(super) fn recolored(styles: Vec<Styled>, ranges: impl Iterator<Item = Range<usize>>, color: Hsla) -> Vec<Styled> {
    restyled(styles, ranges, Some(color), SchemeFontStyle::Plain, false)
}

/// The same with a font style, which goes over the syntax's unless it is plain, maybe without a color, and maybe faded. The ranges
/// may be in any order and lie over each other, as what Hippie Completion took a word from does over the matches of a search.
pub(super) fn restyled(
    styles: Vec<Styled>,
    ranges: impl Iterator<Item = Range<usize>>,
    color: Option<Hsla>,
    font_style: SchemeFontStyle,
    is_faded: bool,
) -> Vec<Styled> {
    let faded = Effects { is_faded, ..Effects::default() };
    let plain = |range| Styled { effects: faded, ..Styled::plain(range, color, font_style) };
    let mut styles = std::collections::VecDeque::from(styles);
    let mut result = Vec::with_capacity(styles.len());
    let mut sorted: Vec<_> = ranges.filter(|range| !range.is_empty()).collect();
    sorted.sort_by_key(|range| range.start);
    sorted.dedup_by(|next, last| {
        let joins = next.start < last.end;
        if joins {
            last.end = last.end.max(next.end);
        }
        joins
    });
    for range in sorted {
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
                let effects = faded.over(style.effects);
                result.push(Styled { range: start..end, color: color.or(style.color), font_style, effects, ..style.clone() });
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
    pub fn set_language(&mut self, path: &jolt_util::machine_path::MachinePath, cx: &mut Context<Self>) {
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

/// The parts of `range` in none of `others`, which are in the text's order and apart.
fn outside(range: Range<usize>, others: &[Range<usize>]) -> impl Iterator<Item = Range<usize>> {
    let others = &others[others.partition_point(|other| other.end <= range.start)..];
    let others = others.iter().take_while(|other| other.start < range.end);
    let ends = std::iter::once(range.start).chain(others.clone().map(|other| other.end));
    let starts = others.map(|other| other.start).chain([range.end]);
    ends.zip(starts).filter(|(from, to)| from < to).map(|(from, to)| from..to).collect::<Vec<_>>().into_iter()
}

impl Frame {
    /// What is in the lines `lines` as far as it shows.
    fn highlighted(&self, lines: Range<usize>, width: Pixels) -> Highlighted {
        let source = self.projection.as_ref().map_or(&self.document, |projection| &projection.source);
        let version = source.syntax().map(jolt_syntax::Syntax::version);
        if version.is_none() && self.names.is_empty() && !source.is_template() {
            return Highlighted::default();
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
        if let Some(cached) = &*cache
            && cached.version == version
            && !source.is_template()
            && Rc::ptr_eq(&cached.names, &self.names)
            && cached.ranges == ranges
            && cached.has_separators == self.has_separators
        {
            return cached.shown.clone();
        }
        let spans = ranges.iter().flat_map(|range| semantic::merged(source.highlights(range.clone()), &self.names, range.clone()));
        let all = ranges.first().zip(ranges.last()).map_or(0..0, |(first, last)| first.start..last.end);
        let separators = if self.has_separators { source.separators(all.clone()) } else { Vec::new() };
        let shown =
            Highlighted { spans: Rc::new(spans.collect()), backdrops: Rc::new(source.backdrops(all)), separators: Rc::new(separators) };
        *cache = Some(Cached { version, names: self.names.clone(), ranges, has_separators: self.has_separators, shown: shown.clone() });
        shown
    }

    /// The parts of the source text with a background of their own in the lines `lines`.
    pub(super) fn backdrops(&self, lines: Range<usize>, width: Pixels) -> Rc<Vec<(Backdrop, Range<usize>)>> {
        self.highlighted(lines, width).backdrops
    }

    /// Where the declarations with a line above them start, for the lines `lines` and the next one.
    pub(super) fn separators(&self, lines: Range<usize>, width: Pixels) -> Rc<Vec<usize>> {
        self.highlighted(lines, width).separators
    }

    /// The attributes of the lines `lines`, in the text's order.
    pub(super) fn syntax_styles(&self, lines: Range<usize>, width: Pixels) -> Vec<Styled> {
        let spans = self.highlighted(lines, width).spans;
        let mut styles = Vec::new();
        let spans = spans.iter().flat_map(|span| outside(span.range.clone(), &self.erased).map(move |range| (range, span)));
        for (range, span) in spans {
            let Some(attributes) = Attributes::of(span, &self.scheme) else { continue };
            let shown = match &self.projection {
                Some(projection) => projection.shown_ranges(range),
                None => vec![range],
            };
            styles.extend(shown.into_iter().map(|range| Styled {
                range,
                color: attributes.foreground.map(hsla),
                background: attributes.background.map(hsla),
                font_style: attributes.font_style(),
                effects: attributes.effects,
            }));
        }
        styles
    }

    /// Leaves the signs of wraps out of the text. Gives where those that show are, and their color.
    pub(super) fn wrap_signs(&self, styles: Vec<Styled>, lines: Range<usize>, cx: &App) -> (Vec<Styled>, Vec<Position>, Hsla) {
        let color = self.scheme.color("SOFT_WRAP_SIGN_COLOR").map_or(self.colors.text, hsla);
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

    /// The columns of the row `line` that a soft wrap's signs and indent take.
    pub(super) fn wrap_columns(&self, line: usize) -> Vec<Range<usize>> {
        let Some(projection) = &self.projection else { return Vec::new() };
        let first = self.document.char_index(line, 0);
        let end = first + self.document.line_len(line);
        projection.wrap_signs(first..end).map(|at| at.start.max(first) - first..at.end.min(end) - first).collect()
    }

    /// Where the placeholders of what is folded show in the lines `lines`.
    pub(super) fn placeholders(&self, lines: Range<usize>) -> Vec<Range<usize>> {
        let Some(projection) = self.projection.as_ref().filter(|_| !lines.is_empty()) else { return Vec::new() };
        let last = lines.end - 1;
        let shown = self.document.char_index(lines.start, 0)..self.document.char_index(last, self.document.line_len(last));
        projection.placeholders(shown).into_iter().map(|(_, shown)| shown).collect()
    }

    /// How placeholders look; like other text in a comparison (`DiffUtil.setFoldingModelSupport`).
    pub(super) fn folded_attributes(&self) -> Option<&jolt_theme::TextAttributes> {
        self.scheme.attributes_or_fallback("FOLDED_TEXT_ATTRIBUTES").filter(|_| !self.diff)
    }

    /// The placeholders in their own color and font style (`FOLDED_TEXT_ATTRIBUTES`).
    pub(super) fn with_placeholders(&self, styles: Vec<Styled>, lines: Range<usize>) -> Vec<Styled> {
        let Some(folded) = self.folded_attributes() else { return styles };
        restyled(styles, self.placeholders(lines).into_iter(), folded.foreground.map(hsla), folded.font_style, is_faded(folded))
    }

    pub(super) fn document_position(&self, at: usize) -> Position {
        let (line, column) = self.document.position_of(at);
        Position { line, column }
    }

    pub(super) fn styled_font(&self, style: Option<&Styled>) -> Font {
        let mut font = self.font.clone();
        match style.map(|style| style.font_style).unwrap_or_default() {
            SchemeFontStyle::Plain => {}
            SchemeFontStyle::Bold => font.weight = self.bold_weight,
            SchemeFontStyle::Italic => font.style = FontStyle::Italic,
            SchemeFontStyle::BoldItalic => (font.weight, font.style) = (self.bold_weight, FontStyle::Italic),
        }
        font
    }

    pub(super) fn shape_line(&self, line: usize, display: &DisplayLine, styles: &[Styled], window: &Window) -> LaidOut {
        // `ColorUtil.editorFaded`.
        let faded = if jolt_ui::color_util::is_dark(hsla(self.scheme.default_background())) { 0.6 } else { 0.5 };
        let run = |len, style: Option<&Styled>| {
            let font = self.styled_font(style);
            let color = style.and_then(|style| style.color).unwrap_or(self.colors.text);
            TextRun {
                len,
                font,
                color: if style.is_some_and(|style| style.effects.is_faded) { color.opacity(faded) } else { color },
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
        display.shape(self.font_size, &runs, &self.font, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_fades_with_any_attribute_that_is_faded() {
        let faded = TextAttributes { effect_type: EffectType::Faded, effect_color: Some(Color::BLACK), ..Default::default() };
        assert!(is_faded(&faded));
        assert!(!is_faded(&TextAttributes { effect_color: None, ..faded.clone() }));
        let (syntax, frame) = (Effects::of(&faded), Effects { frame: Some(Color::BLACK), ..Effects::default() });
        assert!(frame.over(syntax).is_faded && syntax.over(frame).frame.is_some());
        let styles = vec![Styled::plain(0..4, Some(gpui::red()), SchemeFontStyle::Bold)];
        let shown = restyled(styles, std::iter::once(2..6), None, SchemeFontStyle::Plain, true);
        let of = |range, color, style, is_faded| Styled {
            effects: Effects { is_faded, ..Effects::default() },
            ..Styled::plain(range, color, style)
        };
        let red = Some(gpui::red());
        let expected = [
            of(0..2, red, SchemeFontStyle::Bold, false),
            of(2..4, red, SchemeFontStyle::Bold, true),
            of(4..6, None, SchemeFontStyle::Plain, true),
        ];
        assert_eq!(shown, expected);
    }

    #[test]
    fn matches_color_their_text_over_the_syntax() {
        let (syntax, found) = (gpui::red(), gpui::black());
        let of = |range, color| Styled::plain(range, Some(color), SchemeFontStyle::Bold);
        let plain = |range, color| Styled::plain(range, Some(color), SchemeFontStyle::Plain);
        let styles = vec![of(0..4, syntax), of(6..10, syntax), of(12..14, syntax)];
        let shown = recolored(styles, [1..2, 3..7, 8..8, 20..22].into_iter(), found);
        let expected = vec![
            of(0..1, syntax),
            of(1..2, found),
            of(2..3, syntax),
            of(3..4, found),
            plain(4..6, found),
            of(6..7, found),
            of(7..10, syntax),
            of(12..14, syntax),
            plain(20..22, found),
        ];
        assert_eq!(shown, expected);
    }

    #[test]
    fn matches_may_lie_over_each_other() {
        let plain = |range| Styled::plain(range, Some(gpui::black()), SchemeFontStyle::Plain);
        let shown = recolored(vec![plain(2..4)], [5..9, 6..7, 1..3, 0..2].into_iter(), gpui::black());
        assert_eq!(shown, [plain(0..2), plain(2..3), plain(3..4), plain(5..9)]);
    }

    #[test]
    fn styles_of_what_text_is_in_show_through() {
        let scheme = jolt_theme::load_editor_scheme("Islands Dark", jolt_theme::Os::Mac).unwrap();
        let of = |keys: jolt_syntax::Keys, outer: &[jolt_syntax::Keys]| {
            Attributes::of(&jolt_syntax::Span { range: 0..1, keys, outer: outer.to_vec() }, &scheme).unwrap()
        };
        let both = of(&["MARKDOWN_BOLD"], &[&["MARKDOWN_ITALIC"], &["MARKDOWN_TEXT"], &["DEFAULT_KEYWORD"]]);
        assert_eq!(both.font_style(), SchemeFontStyle::BoldItalic);
        assert_eq!(both.foreground, scheme.attributes("DEFAULT_KEYWORD").unwrap().foreground);
        // A terminal's color is that of the text alone.
        let red = scheme.attributes("CONSOLE_RED_OUTPUT").unwrap();
        assert!(red.background.is_some());
        let shown = of(&["CONSOLE_RED_OUTPUT", "CONSOLE_NORMAL_OUTPUT"], &[]);
        assert_eq!((shown.foreground, shown.background), (red.foreground, None));
        // Code has its background from the backdrops.
        assert_eq!(of(&["MARKDOWN_CODE_SPAN"], &[]).background, None);
    }
}
