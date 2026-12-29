// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/components/impl/JBHtmlPaneInputTranspiler.kt
// - platform/util/ui/src/com/intellij/util/ui/html/InlineViewEx.kt
// - platform/util/ui/src/com/intellij/util/ui/html/WbrView.kt
// - platform/util/ui/src/com/intellij/util/ui/html/WordWrapParagraphView.kt

//! Styled text wrapped to a width, laid out as Swing's HTML views lay out the simple HTML of
//! IntelliJ's panels (`HtmlPanel`: a body of runs in a font, bold and colored spans, links and line
//! breaks): words go on a line while they fit, the line breaking at the last opportunity before
//! the first that does not: after white space, and in a document with characters beyond Latin-1 at
//! `BreakIterator`'s line breaks (see [`breaks_between`]); a word longer than a whole line breaks
//! between characters when the panel allows it (`ExtendableHTMLViewFactory.Extensions.WORD_WRAP`).
//! Text is measured with the integer metrics Swing's text views use, and each line is as tall as
//! its tallest font, with no spacing between lines.

use std::rc::Rc;

use gpui::{
    App, Font, HighlightStyle, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled, StyledText, Window, div, px,
};

use crate::link_label::WholeLink;
use crate::selectable_text::{FollowLink, LaidOut, Selectable, Selection};
use crate::text_metrics::{FontMetrics, TextSource, java_advances_width, java_string_width};

/// The text of a run that is an icon.
pub const ICON: &str = "\u{FFFC}";

/// Where a line may break within a word (`<wbr>`): what stands before and after it is measured apart.
const SOFT_BREAK: char = '\u{200B}';
/// `WbrView.getPreferredSpan`.
const SOFT_BREAK_SPAN: f32 = 0.01;

/// How far apart the tab stops are (`ParagraphView.nextTabStop`). A tab is a piece of its own.
const TAB_STOP: f32 = 72.;
const TAB: &str = "\t";

/// A span of text in one font and color.
#[derive(Clone)]
pub struct Run {
    pub text: SharedString,
    pub font: Font,
    pub color: Hsla,
    /// Its font size where it isn't the text's.
    pub size: Option<Pixels>,
    /// The space beside, and above and below, each of its pieces (`InlineViewEx`'s padding and margin). Runs side by side with the
    /// same one share a box, the space being at its ends.
    pub padding: (f32, f32),
    /// The size of the icon it stands for, its text being [`ICON`]. It is laid out in whole pixels, for the text's owner to draw
    /// ([`icon_places`]).
    pub icon: Option<f32>,
    /// Whether the document it is in has characters beyond Latin-1 (`GlyphView`'s line breaks go by that), where it is more than
    /// the runs laid out together.
    pub wide: bool,
}

/// Whether `text` has characters beyond Latin-1, the marks here aside.
pub fn is_wide(text: &str) -> bool {
    text.chars().any(|c| c > '\u{FF}' && c != SOFT_BREAK) && text != ICON
}

impl Run {
    pub fn new(text: impl Into<SharedString>, font: Font, color: Hsla) -> Self {
        Self { text: text.into(), font, color, size: None, padding: (0., 0.), icon: None, wide: false }
    }
}

/// `text` with the soft breaks a `JBHtmlPane` puts into it (`JBHtmlPaneInputTranspiler.transpileTextNode`): after a dot between
/// letters, and after a `]`, `)` or `/` before a letter or digit.
pub fn soft_breaks(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        result.push(c);
        let breaks = if c.is_alphabetic() {
            chars.next_if_eq(&'.').is_some_and(|dot| {
                result.push(dot);
                chars.peek().is_some_and(|next| next.is_alphabetic())
            })
        } else {
            matches!(c, ')' | ']' | '/') && chars.peek().is_some_and(|next| next.is_alphanumeric())
        };
        if breaks {
            result.push(SOFT_BREAK);
        }
    }
    result
}

/// A piece of a run on a line, `x` from the line's start.
#[derive(Clone)]
pub struct Piece {
    pub text: SharedString,
    pub font: Font,
    pub color: Hsla,
    pub x: f32,
    /// Its width, padding included.
    pub width: f32,
    /// The padding before and after it.
    pub padding: (f32, f32),
    /// The index of its run.
    pub run: usize,
    /// Whether a soft break follows it, so that it ends its view.
    ends: bool,
}

#[derive(Clone)]
pub struct Line {
    pub pieces: Vec<Piece>,
    /// The line's top, its baseline below it, and its height.
    pub top: f32,
    pub ascent: f32,
    pub height: f32,
    /// Whether a line break (`<br>`, a newline) ends it.
    pub breaks: bool,
}

impl Line {
    pub fn width(&self) -> f32 {
        self.pieces.last().map_or(0., |piece| piece.x + piece.width)
    }

    /// The width a paragraph wants for the line (`WordWrapParagraphView.unwrappedWidth`, rounded up as its preferred span is): the
    /// views of the soft breaks count in it, so that one with any is a point wider.
    pub fn natural_width(&self) -> f32 {
        let breaks = self.pieces.iter().filter(|piece| piece.ends).count();
        (self.width() + breaks as f32 * SOFT_BREAK_SPAN).ceil()
    }
}

impl Line {
    /// How far the line under its piece at `place` goes, in text of `size`: not under blanks that end the line
    /// (`GlyphView.paintTextUsingColor`).
    pub(crate) fn underlined(&self, place: usize, size: Pixels, window: &impl TextSource) -> f32 {
        let piece = &self.pieces[place];
        let blanks = &piece.text[piece.text.trim_end().len()..];
        if place + 1 < self.pieces.len() || blanks.is_empty() {
            return piece.width;
        }
        piece.width - f32::from(java_advances_width(blanks, &piece.font, size, window))
    }
}

/// A piece of one run within a unit.
struct UnitPart {
    run: usize,
    text: String,
    /// Whether its run starts with it.
    starts: bool,
}

/// What wrapping keeps together: the text from one break opportunity to the next, a word and
/// the whitespace after it, perhaps across runs. The whitespace must fit on the line too.
struct Unit {
    parts: Vec<UnitPart>,
    width: f32,
    /// A line break (`<br>`, a newline) follows it.
    breaks: bool,
    /// A soft break does.
    ends: bool,
}

impl Unit {
    fn new() -> Self {
        Self { parts: Vec::new(), width: 0., breaks: false, ends: false }
    }
}

/// How wide `runs` are without wrapping.
pub fn natural_width(runs: &[Run], size: Pixels, window: &impl TextSource, cx: &App) -> f32 {
    layout(runs, f32::MAX, size, false, window, cx).iter().map(Line::natural_width).fold(0., f32::max)
}

/// How wide a `<br>` in a component's HTML text is before an empty line: as a space, which its line is longer by. Before others it has no
/// width.
pub fn break_width(font: &Font, size: Pixels, window: &impl TextSource) -> f32 {
    f32::from(java_string_width(" ", font, size, window))
}

/// The width a paragraph of a component's HTML text has at least, however narrow the component is: the longest word of each run,
/// side by side with those of the others up to a `<br>` (`View.getMinimumSpan`).
pub fn least_width<'a>(runs: impl IntoIterator<Item = (&'a str, &'a Font)>, size: Pixels, window: &impl TextSource) -> f32 {
    let word = |text: &str, font: &Font| f32::from(java_string_width(text, font, size, window));
    // How wide the line before is with its break.
    let (mut widest, mut width, mut before) = (0f32, 0f32, 0f32);
    for (text, font) in runs {
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                if width == 0. {
                    widest = widest.max(before);
                }
                before = width + break_width(font, size, window);
                width = 0.;
            }
            width += line.split(' ').map(|text| word(text, font)).fold(0., f32::max);
            widest = widest.max(width);
        }
    }
    widest
}

/// Lays `runs` out in `width`, at `size`, breaking words longer than a line when `break_words`.
pub fn layout(runs: &[Run], width: f32, size: Pixels, break_words: bool, window: &impl TextSource, cx: &App) -> Vec<Line> {
    layout_spaced(runs, width, size, break_words, None, window, cx)
}

/// [`layout`] with the lines at least so many times as tall as the paragraph's own font as `line_height` says, the space
/// halved above and below in whole pixels (`ParagraphViewEx`, CSS's `line-height`).
pub fn layout_spaced(
    runs: &[Run],
    width: f32,
    size: Pixels,
    break_words: bool,
    line_height: Option<(f32, &Font)>,
    window: &impl TextSource,
    cx: &App,
) -> Vec<Line> {
    let measure = |text: &str, run: &Run| match run.icon {
        Some(width) => width,
        // It goes to the next stop, wherever it is.
        None if text == TAB => 0.,
        None => f32::from(java_string_width(text, &run.font, run.size.unwrap_or(size), window)),
    };
    // Break opportunities as the JDK's line `BreakIterator` finds them; a newline breaks the line.
    let mut units: Vec<Unit> = Vec::new();
    let wide = runs.iter().any(|run| run.wide || is_wide(&run.text));
    let mut unit = Unit::new();
    let (mut before, mut previous): (Option<char>, Option<char>) = (None, None);
    for (index, run) in runs.iter().enumerate() {
        let mut part = String::new();
        let mut starts = true;
        let mut flush_part = |part: &mut String, unit: &mut Unit| {
            if !part.is_empty() {
                let width = measure(part, run);
                unit.width += width;
                unit.parts.push(UnitPart { run: index, text: std::mem::take(part), starts: std::mem::take(&mut starts) });
            }
        };
        for ch in run.text.chars() {
            if ch == '\n' {
                flush_part(&mut part, &mut unit);
                unit.breaks = true;
                units.push(std::mem::replace(&mut unit, Unit::new()));
                (before, previous) = (None, None);
                continue;
            }
            if ch == SOFT_BREAK {
                flush_part(&mut part, &mut unit);
                // The views of a run with padding share it: they are measured as one here.
                unit.ends = run.padding.0 == 0.;
                units.push(std::mem::replace(&mut unit, Unit::new()));
                (before, previous) = (None, None);
                continue;
            }
            if ch == '\t' {
                flush_part(&mut part, &mut unit);
                units.push(std::mem::replace(&mut unit, Unit::new()));
                units.push(Unit { parts: vec![UnitPart { run: index, text: TAB.into(), starts: false }], ..Unit::new() });
                (before, previous) = (None, None);
                continue;
            }
            if let Some(previous) = previous
                && breaks_between(before, previous, ch, wide)
            {
                flush_part(&mut part, &mut unit);
                units.push(std::mem::replace(&mut unit, Unit::new()));
            }
            part.push(ch);
            (before, previous) = (previous, Some(ch));
        }
        flush_part(&mut part, &mut unit);
    }
    if !unit.parts.is_empty() {
        units.push(unit);
    }

    let mut lines: Vec<Line> = Vec::new();
    let mut pieces: Vec<Piece> = Vec::new();
    let mut x = 0.;
    let finish = |pieces: &mut Vec<Piece>, x: &mut f32, lines: &mut Vec<Line>| {
        let top = lines.last().map_or(0., |line| line.top + line.height);
        let shown: Vec<&Run> =
            if pieces.is_empty() { runs.first().into_iter().collect() } else { pieces.iter().map(|piece| &runs[piece.run]).collect() };
        let (mut ascent, mut descent) = (0i32, 0i32);
        for run in shown {
            if let Some(icon) = run.icon {
                let above = icon_ascent(run.size.unwrap_or(size));
                ascent = ascent.max(above);
                descent = descent.max(icon as i32 - above);
                continue;
            }
            let metrics = FontMetrics::new(&run.font.family, run.size.unwrap_or(size), run.font.weight, cx);
            let space = run.padding.1 as i32;
            ascent = ascent.max(metrics.ascent + space);
            descent = descent.max(metrics.height - metrics.ascent + space);
        }
        if let Some((factor, font)) = line_height {
            let font = FontMetrics::new(&font.family, size, font.weight, cx).height as f32;
            let space = (factor * font - (ascent + descent) as f32).max(0.) as i32 / 2;
            (ascent, descent) = (ascent + space, descent + space);
        }
        lines.push(Line { pieces: std::mem::take(pieces), top, ascent: ascent as f32, height: (ascent + descent) as f32, breaks: false });
        *x = 0.;
    };
    // `InlineViewEx.updatePaddingsAndMargins`: views side by side with the same padding are taken as parts of one element, with the
    // padding at its ends.
    let shares = |run: usize, other: usize| {
        runs[run].padding.0 > 0. && runs.get(other).is_some_and(|other| other.padding == runs[run].padding && other.icon.is_none())
    };
    // The padding that counts as a line is filled: that of a view among all of the paragraph's, or of what is left of one after a
    // line's end, which isn't among them (`FlowStrategy.createView`).
    let counted = |run: usize, starts: bool| {
        let has_before = starts && run.checked_sub(1).is_some_and(|before| shares(run, before));
        let sides = [has_before, starts && shares(run, run + 1)].into_iter().filter(|shared| !shared).count();
        sides as f32 * runs[run].padding.0
    };
    let place = |part: &UnitPart, text: String, starts: bool, x: &mut f32, pieces: &mut Vec<Piece>| {
        let run = &runs[part.run];
        if let Some(last) = pieces.last_mut().filter(|last| last.run != part.run && last.text != TAB && shares(part.run, last.run)) {
            last.width -= std::mem::take(&mut last.padding.1);
        }
        let is_shared = pieces.last().is_some_and(|last| last.run != part.run && last.text != TAB && shares(part.run, last.run));
        let padding = (if is_shared { 0. } else { run.padding.0 }, run.padding.0);
        // `FlowView.FlowStrategy.layoutRow` breaks lines by the exact widths, and `BoxView` then lays out whole ones.
        let at = pieces.last().map_or(0., |last| last.x + last.width);
        if text == TAB {
            let width = ((*x / TAB_STOP).floor() + 1.) * TAB_STOP - *x;
            let (font, color) = (run.font.clone(), run.color);
            pieces.push(Piece { text: text.into(), font, color, x: at, width, padding: (0., 0.), run: part.run, ends: false });
            *x += width;
            return;
        }
        // A run's text on a line is one view (`GlyphView`), measured as a whole.
        if let Some(last) = pieces.last_mut().filter(|last| last.run == part.run && last.text != TAB && !last.ends) {
            last.text = format!("{}{text}", last.text).into();
            let before = std::mem::replace(&mut last.width, measure(&last.text, run) + last.padding.0 + last.padding.1);
            *x += last.width - before;
            return;
        }
        let exact = measure(&text, run);
        let width = if run.icon.is_some() { exact.floor() } else { exact } + padding.0 + padding.1;
        pieces.push(Piece {
            text: text.into(),
            font: run.font.clone(),
            color: run.color,
            x: at,
            width,
            padding,
            run: part.run,
            ends: false,
        });
        *x += exact + counted(part.run, starts);
    };
    // The padding that parts bring to a line where their runs have no piece yet.
    let padding = |parts: &[UnitPart], pieces: &[Piece]| {
        let mut last = pieces.last().map(|piece| piece.run);
        let new = parts.iter().filter(|part| last.replace(part.run) != Some(part.run));
        new.map(|part| counted(part.run, part.starts)).sum::<f32>()
    };
    let exact = |text: &str, run: &Run| match run.icon {
        Some(width) => width,
        None if text == TAB => 0.,
        None => f32::from(java_advances_width(text, &run.font, run.size.unwrap_or(size), window)),
    };
    // How far a unit goes on a line, with its text's width rounded and exact. The part that continues a run's text is measured
    // together with it, as `place` does: widths rounded one by one can add up to more than the whole's.
    let end = |unit: &Unit, x: f32, pieces: &[Piece]| {
        let joined = pieces.last().zip(unit.parts.first()).filter(|(last, part)| last.run == part.run && last.text != TAB && !last.ends);
        let more = joined.map_or(0., |(last, part)| {
            let run = &runs[part.run];
            measure(&format!("{}{}", last.text, part.text), run) - measure(&last.text, run) - measure(&part.text, run)
        });
        let rounding = unit.parts.last().map_or(0., |part| {
            let run = &runs[part.run];
            let before = joined.filter(|_| unit.parts.len() == 1).map_or("", |(last, _)| last.text.as_ref());
            let text = format!("{before}{}", part.text);
            measure(&text, run) - exact(&text, run)
        });
        let rounded = x + unit.width + more + padding(&unit.parts, pieces);
        (rounded, rounded - rounding)
    };
    let mut units = units.into_iter().peekable();
    while let Some(unit) = units.next() {
        let next = units.peek().and_then(|next| next.parts.first()).map(|part| part.run);
        let goes_on = !unit.ends && !unit.breaks && next.is_some() && next == unit.parts.last().map(|part| part.run);
        if x > 0. && !fits(end(&unit, x, &pieces), goes_on, width) {
            finish(&mut pieces, &mut x, &mut lines);
        }
        if x == 0. && unit.width + padding(&unit.parts, &pieces) > width && break_words {
            // A unit longer than the line: as many characters as fit on each line, by their width before it is rounded, unlike whole
            // units, in whole pixels of the line.
            for part in &unit.parts {
                let run = &runs[part.run];
                let mut text = String::new();
                let mut starts = part.starts;
                for ch in part.text.chars() {
                    let candidate = format!("{text}{ch}");
                    let candidate_width = f32::from(java_advances_width(&candidate, &run.font, run.size.unwrap_or(size), window));
                    if x + candidate_width + counted(part.run, starts) > width.floor() && (x > 0. || !text.is_empty()) {
                        if !text.is_empty() {
                            place(part, std::mem::take(&mut text), std::mem::take(&mut starts), &mut x, &mut pieces);
                        }
                        finish(&mut pieces, &mut x, &mut lines);
                    }
                    text.push(ch);
                }
                place(part, text, starts, &mut x, &mut pieces);
            }
        } else {
            for part in &unit.parts {
                place(part, part.text.clone(), part.starts, &mut x, &mut pieces);
            }
        }
        if unit.ends
            && let Some(last) = pieces.last_mut()
        {
            last.ends = true;
            x += SOFT_BREAK_SPAN;
        }
        if unit.breaks {
            finish(&mut pieces, &mut x, &mut lines);
            if let Some(line) = lines.last_mut() {
                line.breaks = true;
            }
        }
    }
    if !pieces.is_empty() {
        finish(&mut pieces, &mut x, &mut lines);
    }
    lines
}

/// Whether text that ends at `rounded`, or at `exact` before its width is rounded, fits in `width`. Swing measures a run rounded
/// only as a whole (`GlyphPainter1.getSpan`), in whole pixels, so that the soft breaks before it don't count
/// (`FlowView.FlowStrategy.layoutRow`). Where the run goes on, the exact width has to fit (`GlyphPainter1.getBoundedPosition`).
fn fits((rounded, exact): (f32, f32), goes_on: bool, width: f32) -> bool {
    if goes_on { exact <= width } else { rounded.floor() <= width }
}

/// Characters that hold the text on either side together: no-break spaces and the like.
fn is_glue(c: char) -> bool {
    matches!(c, '\u{00A0}' | '\u{0F0C}' | '\u{2007}' | '\u{2011}' | '\u{202F}' | '\u{FEFF}')
}

fn is_space(c: char) -> bool {
    (c.is_whitespace() || c.is_control()) && !is_glue(c)
}

/// Dashes (dash punctuation and the soft hyphen), which a word may end with.
fn is_dash(c: char) -> bool {
    !is_glue(c)
        && matches!(
            c,
            '-' | '\u{00AD}' | '\u{058A}' | '\u{05BE}' | '\u{1400}' | '\u{1806}' | '\u{2010}'
                ..='\u{2015}'
                    | '\u{2E17}'
                    | '\u{2E1A}'
                    | '\u{2E3A}'
                    | '\u{2E3B}'
                    | '\u{2E40}'
                    | '\u{301C}'
                    | '\u{3030}'
                    | '\u{30A0}'
                    | '\u{FE31}'
                    | '\u{FE32}'
                    | '\u{FE58}'
                    | '\u{FE63}'
                    | '\u{FF0D}'
        )
}

/// Punctuation that sticks to the end of a word: closing brackets and quotes, and the marks that
/// end a sentence or a clause.
fn is_post_word(c: char) -> bool {
    matches!(
        c,
        '"' | '!'
            | '%'
            | '.'
            | ','
            | ':'
            | ';'
            | '?'
            | ')'
            | ']'
            | '}'
            | '\u{00A2}'
            | '\u{00B0}'
            | '\u{00BB}'
            | '\u{2019}'
            | '\u{201D}'
            | '\u{203A}'
            | '\u{066A}'
            | '\u{2030}'
            ..='\u{2034}'
                | '\u{2103}'
                | '\u{2105}'
                | '\u{2109}'
                | '\u{3001}'
                | '\u{3002}'
                | '\u{3009}'
                | '\u{300B}'
                | '\u{300D}'
                | '\u{300F}'
                | '\u{3011}'
                | '\u{FF01}'
                | '\u{FF05}'
                | '\u{FF09}'
                | '\u{FF0C}'
                | '\u{FF0E}'
                | '\u{FF1A}'
                | '\u{FF1B}'
                | '\u{FF1F}'
    )
}

/// Characters that stick to the start of a word: opening brackets and quotes, and currency signs
/// other than the cent sign.
fn is_pre_word(c: char) -> bool {
    matches!(
        c,
        '(' | '['
            | '{'
            | '"'
            | '\''
            | '$'
            | '\u{00A3}'
            | '\u{00A4}'
            | '\u{00A5}'
            | '\u{00AB}'
            | '\u{2018}'
            | '\u{201C}'
            | '\u{2039}'
            | '\u{20A0}'..='\u{20C0}' | '\u{3008}' | '\u{300A}' | '\u{300C}' | '\u{300E}' | '\u{3010}' | '\u{FF08}'
    )
}

/// Ideographs, kana and Hangul syllables: each a word of its own.
fn is_kanji(c: char) -> bool {
    matches!(c, '\u{4E00}'..='\u{9FA5}' | '\u{AC00}'..='\u{D7A3}' | '\u{F900}'..='\u{FA2D}' | '\u{FA30}'..='\u{FA6A}' | '\u{3041}'..='\u{3094}' | '\u{30A1}'..='\u{30FA}')
        && !is_post_word(c)
}

/// Whether a line may break between `previous` and `next` (`before` the character before
/// `previous`): after white space, and in a `wide` document as the JDK's line `BreakIterator` decides: words are kept together with the
/// whitespace after them, and a word is opening punctuation, a core (a run of letters, digits
/// and other characters, a number whose digits a period or comma joins, or one ideograph) and
/// closing punctuation or dashes. So a line may break after whitespace, after the punctuation or
/// dashes ending a word when another word follows ("8:" | "36"), before opening punctuation that
/// follows a word, and between ideographs; never next to a no-break space there, nor at an apostrophe or
/// dollar sign, which join the words around them.
pub(crate) fn breaks_between(before: Option<char>, previous: char, next: char, wide: bool) -> bool {
    // Without a `BreakIterator` a no-break space doesn't hold on to white space before it (`WhitespaceBasedBreakIterator`).
    if !wide {
        return is_space(previous) && !is_space(next);
    }
    if is_glue(previous) || is_glue(next) {
        return false;
    }
    if is_space(previous) {
        return !is_space(next);
    }
    if is_space(next) || matches!(previous, '\'' | '$') || matches!(next, '\'' | '$') {
        return false;
    }
    let starts_word = |c: char| !is_post_word(c) && !is_dash(c);
    if is_post_word(previous) || is_dash(previous) {
        // A number's period or comma between digits.
        let in_number = matches!(previous, '.' | ',') && before.is_some_and(|c| c.is_ascii_digit()) && next.is_ascii_digit();
        return !in_number && starts_word(next);
    }
    if is_pre_word(next) {
        return !is_pre_word(previous);
    }
    if is_kanji(previous) || is_kanji(next) {
        return !is_pre_word(previous) && starts_word(next);
    }
    false
}

/// How much of an icon is above the baseline: as much as the font is large (`JBIconView.getAlignment`).
fn icon_ascent(size: Pixels) -> i32 {
    f32::from(size) as i32
}

/// Where the icons in a text of `size` are: their runs, and the left tops.
pub fn icon_places(runs: &[Run], lines: &[Line], size: Pixels) -> Vec<(usize, f32, f32)> {
    let pieces = lines.iter().flat_map(|line| line.pieces.iter().map(move |piece| (line, piece)));
    let icons = pieces.filter(|(_, piece)| runs[piece.run].icon.is_some());
    icons.map(|(line, piece)| (piece.run, piece.x, line.top + line.ascent - icon_ascent(size) as f32)).collect()
}

/// The lines' height together.
pub fn height(lines: &[Line]) -> f32 {
    lines.last().map_or(0., |line| line.top + line.height)
}

/// The text laid out in `width`, as tall as its lines.
#[derive(IntoElement)]
pub struct WrappedText {
    runs: Vec<Run>,
    width: f32,
    size: Pixels,
    break_words: bool,
    line_height: Option<f32>,
    /// Each run's link, and what a click on one does.
    links: Vec<Option<SharedString>>,
    open: Option<OpenLink>,
    /// See [`Self::selectable`].
    selectable: Option<Selectable>,
    /// See [`Self::laid_out`].
    lines: Option<Vec<Line>>,
}

type OpenLink = std::rc::Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

impl WrappedText {
    pub fn new(runs: Vec<Run>, width: f32, size: Pixels) -> Self {
        Self { runs, width, size, break_words: false, line_height: None, links: Vec::new(), open: None, selectable: None, lines: None }
    }

    /// Draws lines that were laid out already.
    pub fn laid_out(self, lines: Vec<Line>) -> Self {
        Self { lines: Some(lines), ..self }
    }

    /// Lines so many times as tall as the interface's font ([`layout_spaced`]).
    pub fn line_height(self, line_height: Option<f32>) -> Self {
        Self { line_height, ..self }
    }

    /// Breaks words longer than a line between characters (`WORD_WRAP`).
    pub fn break_words(mut self) -> Self {
        self.break_words = true;
        self
    }
}

impl WrappedText {
    /// Makes the runs that have a link clickable, `open` following it.
    pub fn links(mut self, links: Vec<Option<SharedString>>, open: OpenLink) -> Self {
        (self.links, self.open) = (links, Some(open));
        self
    }

    /// The text can be selected and copied.
    pub fn selectable(self, how: Selectable) -> Self {
        Self { selectable: Some(how), ..self }
    }
}

impl RenderOnce for WrappedText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let lines = self.lines.unwrap_or_else(|| {
            let font = crate::fonts::ui_font(&crate::ActiveTheme::theme(&*cx).ui_font_family);
            let line_height = self.line_height.map(|factor| (factor, &font));
            layout_spaced(&self.runs, self.width, self.size, self.break_words, line_height, window, cx)
        });
        let selection = self.selectable.map(|how| {
            let text = LaidOut { lines: &lines, runs: &self.runs, font_size: self.size, at: Default::default(), width: self.width };
            let selection = Selection::new(how, &[text], window, cx);
            let Some(open) = &self.open else { return selection };
            // Runs beside each other with the same link are one.
            let mut numbers: Vec<usize> = Vec::with_capacity(self.links.len());
            for (index, link) in self.links.iter().enumerate() {
                let goes_on = index > 0 && *link == self.links[index - 1];
                numbers.push(if goes_on { numbers[index - 1] } else { index });
            }
            let link = |run: usize| -> Option<(usize, FollowLink)> {
                let (link, open) = (self.links.get(run)?.clone()?, open.clone());
                Some((numbers[run], Rc::new(move |window: &mut Window, cx: &mut App| open(&link, window, cx))))
            };
            selection.links(lines.iter().flat_map(|line| &line.pieces).map(|piece| link(piece.run)), cx)
        });
        let place = div().relative().w(px(self.width)).h(px(height(&lines)));
        let mut text = div().relative().size_full().text_size(self.size);
        let whole = whole_links(self.links.iter().map(Option::as_ref));
        let pieces = lines.iter().flat_map(|line| line.pieces.iter().zip(1..).map(move |(piece, place)| (line, piece.clone(), place)));
        for (index, (line, piece, place)) in pieces.enumerate() {
            let baseline = (line.top + line.ascent) as i32;
            let run = piece.run;
            if self.runs[run].icon.is_some() {
                continue;
            }
            let size = self.runs[run].size.unwrap_or(self.size);
            let line_under =
                whole.get(run).map(|link| underline_at(link, &piece.font, piece.color, size, line.underlined(place - 1, size, window), cx));
            let colored = selection.as_ref().and_then(|selection| selection.colored(index, &piece.text));
            let highlights = colored.map(|(range, color)| (range, HighlightStyle { color: Some(color), ..Default::default() }));
            let shown = StyledText::new(piece.text).with_highlights(highlights);
            let content = text_at(shown, piece.font, piece.color, size, piece.x, baseline, cx);
            let link = self.links.get(run).cloned().flatten().zip(self.open.clone());
            text = match link {
                None => text.child(content),
                Some((link, open)) => {
                    let id = (line.top as usize) * 1000 + place;
                    let follows = selection.as_ref().map(Selection::follows_links);
                    text.child(
                        content
                            .id(("link", id))
                            .cursor_pointer()
                            .on_click(move |_, window, cx| {
                                if follows.as_ref().is_none_or(|follows| follows(cx)) {
                                    open(&link, window, cx)
                                }
                            })
                            .children(line_under),
                    )
                }
            };
        }
        match selection {
            Some(selection) => selection.wrap(place, None, text, cx),
            None => place.child(text),
        }
    }
}

/// For each of these parts of a text, which is one of a link or not, the link that it belongs to.
pub(crate) fn whole_links<'a>(links: impl Iterator<Item = Option<&'a SharedString>>) -> Vec<WholeLink> {
    let mut before: Option<(Option<&SharedString>, WholeLink)> = None;
    let whole = |link| {
        let whole = match before.take() {
            Some((last, whole)) if last == link => whole,
            _ => WholeLink::default(),
        };
        before = Some((link, whole.clone()));
        whole
    };
    links.map(whole).collect()
}

/// The line under a part of `link` that is a [`text_at`], `width` wide: a child of it.
pub(crate) fn underline_at(link: &WholeLink, font: &Font, color: Hsla, size: Pixels, width: f32, cx: &App) -> impl IntoElement + use<> {
    let top = FontMetrics::new(&font.family, size, font.weight, cx).whole_line(0).0;
    link.underline(-f32::from(top), width, color)
}

/// Text on one line whose baseline is at `baseline`.
pub fn text_at(text: impl IntoElement, font: Font, color: Hsla, size: Pixels, x: f32, baseline: i32, cx: &App) -> gpui::Div {
    let (top, line_height) = FontMetrics::new(&font.family, size, font.weight, cx).whole_line(baseline);
    div()
        .absolute()
        .left(px(x))
        .top(top)
        .line_height(line_height)
        .whitespace_nowrap()
        .text_size(size)
        .font(font)
        .text_color(color)
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::{ICON, Run, breaks_between, fits, is_wide, layout, soft_breaks};

    fn breaks_in(text: &str, wide: bool) -> Vec<usize> {
        let chars: Vec<char> = text.chars().collect();
        (1..chars.len()).filter(|&i| breaks_between(i.checked_sub(2).map(|j| chars[j]), chars[i - 1], chars[i], wide)).collect()
    }

    fn breaks(text: &str) -> Vec<usize> {
        breaks_in(text, true)
    }

    #[test]
    fn lines_of_latin_text_break_at_white_space_alone() {
        assert_eq!(breaks_in("a well-known (one) aaa(bbb)", false), vec![2, 13, 19]);
        assert_eq!(breaks_in("a\u{A0}b  c", false), vec![5]);
        // White space ends a line also before a no-break space, but not where the JDK decides.
        assert_eq!((breaks_in("a \u{A0}b", false), breaks_in("a \u{A0}b", true)), (vec![2], vec![]));
        assert!(is_wide("and so on\u{2026}") && !is_wide("na\u{EF}ve /a/\u{200B}b") && !is_wide(ICON));
    }

    #[test]
    fn line_breaks_follow_the_jdk() {
        assert_eq!(breaks("at 8:36\u{202F}am"), vec![3, 5]);
        assert_eq!(breaks("17/12/2026 1.5"), vec![11]);
        assert_eq!(breaks("aaa(bbb) don't"), vec![3, 9]);
        assert_eq!(breaks("well-known"), vec![5]);
    }

    #[gpui::test]
    fn runs_with_the_same_padding_share_a_box(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let (font, size) = (crate::fonts::ui_font(&"Inter".into()), gpui::px(13.));
            let measure = |text: &str| f32::from(crate::text_metrics::java_string_width(text, &font, size, window));
            let runs = ["[", "one two", "]", "end"].map(|text| {
                let padding = if text == "end" { (0., 0.) } else { (4., 1.) };
                Run { padding, ..Run::new(text, font.clone(), gpui::black()) }
            });
            let paddings = |width: f32| {
                let lines = layout(&runs, width, size, true, window, cx);
                lines
                    .iter()
                    .map(|line| (line.width(), line.pieces.iter().map(|piece| piece.padding).collect::<Vec<_>>()))
                    .collect::<Vec<_>>()
            };
            let whole = measure("[") + measure("one two") + measure("]") + 8. + measure("end");
            assert_eq!(paddings(1000.), [(whole, vec![(4., 0.), (0., 0.), (0., 4.), (0., 0.)])]);
            // A run in the middle breaks without room for the padding, which it gets all the same.
            let first = measure("[") + 4. + measure("one ");
            let lines = paddings(first);
            assert_eq!(lines[0], (first + 4., vec![(4., 0.), (0., 4.)]));
            assert_eq!(lines[1].1[..2], [(4., 0.), (0., 4.)]);
        });
    }

    #[gpui::test]
    fn a_link_is_not_underlined_past_its_line(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let (font, size) = (crate::fonts::ui_font(&"Inter".into()), gpui::px(13.));
            let width = |text: &str| f32::from(crate::text_metrics::java_advances_width(text, &font, size, window));
            let runs = ["see ", "the other ", "one"].map(|text| Run::new(text, font.clone(), gpui::black()));
            let lines = layout(&runs, width("see the other "), size, true, window, cx);
            assert_eq!(lines.iter().map(|line| line.pieces.len()).collect::<Vec<_>>(), [2, 1]);
            assert_eq!(lines[0].underlined(0, size, window), width("see "));
            assert_eq!(lines[0].underlined(1, size, window), width("the other"));
            assert_eq!(lines[1].underlined(0, size, window), width("one"));
        });
    }

    #[test]
    fn only_a_whole_text_may_be_rounded_down_to_fit() {
        // "When using the mouse wheel/touchpad, " in 13 pixel Inter.
        assert!(!fits((250., 250.453), true, 250.));
        assert!(fits((250., 250.453), false, 250.));
        assert!(fits((250.02, 249.9), false, 250.) && !fits((251., 250.6), false, 250.));
    }

    #[test]
    fn soft_breaks_follow_dots_brackets_and_slashes() {
        let marked = |text: &str| soft_breaks(text).replace('\u{200B}', "|");
        assert_eq!(marked("java.util.List 1.5 a. b..c"), "java.|util.|List 1.5 a. b..c");
        assert_eq!(marked("/src/a(b)c [d]e) f"), "/|src/|a(b)|c [d]|e) f");
    }

    #[gpui::test]
    fn soft_breaks_count_in_a_paragraphs_width(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window();
        let widths = cx.update(|window, cx| {
            let width = |text: &str| {
                let run = super::Run::new(text.to_owned(), crate::fonts::ui_font(&"Inter".into()), gpui::black());
                super::natural_width(&[run], gpui::px(13.), window, cx)
            };
            (width("ab/") + width("cd"), width(&soft_breaks("ab/cd")))
        });
        assert_eq!(widths.0 + 1., widths.1);
    }
}
