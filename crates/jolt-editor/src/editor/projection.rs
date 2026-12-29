// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/SoftWrapEngine.java
// - platform/editor-ui-api/src/com/intellij/openapi/editor/LineWrapPositionStrategy.java
// - platform/code-style-api/src/com/intellij/openapi/editor/DefaultLineWrapPositionStrategy.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/softwrap/CompositeSoftWrapPainter.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/softwrap/mapping/SoftWrapApplianceManager.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/AbstractToggleUseSoftWrapsAction.java

use super::*;
use std::ops::Range;

use crate::char_widths::{CharWidths, next_tab_stop};
use crate::special_characters::LONGEST_CODE;
use jolt_ui::advanced_settings::FORCE_SOFT_WRAPS_OVER;

/// The columns that wrapped rows are indented by, after the one with their sign: a line's own indentation and more, or
/// none (`SoftWrapEngine.myRelativeIndent`).
pub(super) type Indent = Option<usize>;

/// The room for a row, in points; none where lines aren't wrapped.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Room {
    width: f32,
    /// The signs at a wrapped row's end and at the start of the next (`updateSignWidths`), which another font than the text's may have.
    signs: [f32; 2],
    /// A column's width.
    space: f32,
    /// The characters'; without them each takes a column.
    widths: Option<Rc<CharWidths>>,
}

impl Room {
    /// Before the view's width is known (`QUICK_DUMMY_WRAPPING`): rows no longer than is quick to lay out, as many as are quick to make.
    fn tentative() -> Self {
        Self { width: QUICK_WRAP_CHAR_COUNT as f32, signs: [0.; 2], space: 1., widths: None }
    }
    /// The room in a view `width` wide.
    pub fn new(width: f32, metrics: &EditorMetrics, font: &Font, size: Pixels, cx: &App) -> Self {
        let sign = |sign: &str| match f32::from(jolt_ui::text_metrics::java_string_width(sign, font, size, cx)) {
            0. => metrics.space_width.round(),
            width => width,
        };
        let widths = Some(CharWidths::of(font, size, metrics, cx));
        Self { width: width.max(metrics.space_width), signs: [sign("⤦"), sign("⤥")], space: metrics.space_width, widths }
    }
    /// How far a wrapped row's text is from the left, at a whole pixel: after the sign and the indentation, `more` of
    /// which isn't the line's own (`SoftWrapEngine.createSoftWrap`, `indentInPixels`).
    fn text_start(&self, indent: usize, more: Indent) -> f32 {
        let more = more.unwrap_or(0).min(indent);
        let own = (self.signs[1] + (indent - more) as f32 * self.space).trunc();
        (own + more as f32 * self.space).trunc()
    }
    fn wraps(&self) -> bool {
        self.width > 0.
    }
    /// Where a character at `x` ends (`getElementEndX`).
    fn end_of(&self, character: char, x: f32, tab: usize) -> f32 {
        match &self.widths {
            _ if character == '\t' => next_tab_stop(x, self.space, tab as f32 * self.space),
            Some(widths) => x + widths.width(character),
            None => x + self.space,
        }
    }
}

#[cfg(test)]
impl From<usize> for Room {
    fn from(columns: usize) -> Self {
        Self { width: columns as f32, signs: [1.; 2], space: 1., widths: None }
    }
}

// CompositeSoftWrapPainter.SYMBOLS, first pair, the second beside the text.
fn wrap_text(indent: usize) -> String {
    format!("⤦\n{}⤥", " ".repeat(indent))
}

/// The settings' indentation of wrapped rows.
pub(super) fn wrap_indent(cx: &App) -> Indent {
    let settings = cx.try_global::<crate::GeneralSettings>();
    settings.map_or(Some(0), |settings| settings.wrap_at_indent.then_some(settings.wrap_extra_indent as usize))
}

const BASIC_LOOK_BACK_LENGTH: usize = 10;
const QUICK_WRAP_CHAR_COUNT: usize = 1000;

#[derive(Default)]
pub(super) struct Layout {
    pub soft: bool,
    /// Whether `soft` was chosen for this editor, whatever the settings say.
    pub soft_chosen: bool,
    /// Whether `soft` was set because of a very long line, or that was switched off again (`EditorImpl.FORCED_SOFT_WRAPS`).
    pub forced: Option<bool>,
    pub folds: super::folding::Folds,
    cache: std::cell::RefCell<Option<Rc<Projection>>>,
    pub icons: std::cell::RefCell<Option<super::gutter_icons::IconCache>>,
    /// What the last edit made out of date, for `rewrap`.
    before_edit: Option<Rc<Projection>>,
    /// As the last frame showed them.
    top: Option<TopRow>,
}

/// The row under the view's top one, by which the text stays in place as the view gets wider or narrower.
struct TopRow {
    /// What the lines were wrapped for.
    room: Room,
    /// `myLastTopLeftCornerOffset`.
    offset: usize,
    /// How many wraps are before it.
    wraps: usize,
}

impl Layout {
    pub fn reveal(&mut self, offset: usize) {
        if self.folds.reveal(offset) {
            self.forget();
        }
    }
    pub fn across(&self, offset: usize, right: bool) -> Option<usize> {
        self.folds.across(offset, right)
    }
    /// What is folded changed, or the width of something in the lines.
    pub fn forget(&mut self) {
        self.take_cache();
    }
    pub fn take_cache(&mut self) -> Option<Rc<Projection>> {
        self.icons.get_mut().take();
        self.cache.get_mut().take()
    }
    pub fn put_cache(&mut self, view: Option<Rc<Projection>>) {
        self.icons.get_mut().take();
        *self.cache.get_mut() = view;
    }
    pub fn edit(&mut self, start: usize, end: usize, inserted: &str) {
        self.before_edit = self.take_cache();
        self.folds.edit(start, end, inserted.chars().count());
    }
    /// After an edit that replaced `start..end` by `inserted`: lays out the lines it changed only, unless it is in something
    /// folded.
    pub fn rewrap(&mut self, source: &Arc<Document>, start: usize, end: usize, inserted: &str, indent: Indent, beside: Beside) {
        let Some(before) = self.before_edit.take() else { return };
        if before.folds.0.iter().all(|(fold, _)| fold.end <= start || fold.start >= end) {
            *self.cache.get_mut() = Some(Rc::new(before.edited(source, start, end, inserted, indent, beside)));
        }
    }
}

// A sparse map of substitutions. Boundaries next to a virtual line feed have
// the same document offset. A place inside a placeholder is the start of what is folded.
#[derive(Default)]
struct Map(Vec<(Range<usize>, Range<usize>)>);
impl Map {
    fn forward(&self, i: usize) -> usize {
        let n = self.0.partition_point(|(s, _)| s.start <= i);
        if n == 0 {
            return i;
        }
        let (s, d) = &self.0[n - 1];
        if i < s.end { d.start } else { d.end + (i - s.end) }
    }
    /// Where the source range `r` ends up, without the substitutes for its parts.
    fn pieces(&self, r: Range<usize>, out: &mut Vec<Range<usize>>) {
        let mut start = r.start;
        let first = self.0.partition_point(|(s, _)| s.end <= r.start);
        for (s, _) in self.0[first..].iter().take_while(|(s, _)| s.start < r.end) {
            if start < s.start {
                out.push(self.forward(start)..self.forward(s.start - 1) + 1);
            }
            start = start.max(s.end);
        }
        if start < r.end {
            out.push(self.forward(start)..self.forward(r.end - 1) + 1);
        }
    }
    fn backward(&self, i: usize) -> usize {
        let n = self.0.partition_point(|(_, d)| d.start <= i);
        if n == 0 {
            return i;
        }
        let (s, d) = &self.0[n - 1];
        if i < d.end { s.start } else { s.end + (i - d.end) }
    }
    fn replace(&mut self, doc: &Document, ranges: impl Iterator<Item = (Range<usize>, String)>) -> Option<Document> {
        let mut out = String::new();
        let (mut src, mut dst) = (0, 0);
        for (r, text) in ranges {
            out.push_str(&doc.text(src, r.start));
            dst += r.start - src;
            out.push_str(&text);
            let start = dst;
            dst += text.chars().count();
            src = r.end;
            self.0.push((r, start..dst));
        }
        if self.0.is_empty() {
            return None;
        }
        out.push_str(&doc.text(src, doc.len_chars()));
        Some(Document::from_text(&out))
    }
}

pub(super) struct Projection {
    pub doc: Arc<Document>,
    pub source: Arc<Document>,
    room: Room,
    indent: Indent,
    folds: Map,
    /// The text with what is folded replaced.
    folded: Arc<Document>,
    /// The wraps' signs and the empty rows above lines, put into `folded`.
    wraps: Map,
    /// How many empty rows are below the last line.
    below: usize,
}

/// Something before a character that takes room but is no text: where it is, and how wide.
pub(super) type Hint = (usize, f32);

/// What is shown beside the text.
#[derive(Clone, Copy, Default)]
pub(super) struct Beside<'a> {
    pub hints: &'a [Hint],
    /// Places in the lines that have an empty row above, one for all those of a line.
    pub above: &'a [usize],
    /// Places in the lines that have empty rows above, and how many each.
    pub gaps: &'a [(usize, usize)],
    /// How many empty rows are below the last line.
    pub below: usize,
}

/// What is put in for each empty row above a line; the signs of a wrap are longer.
const EMPTY_ROW: &str = "\n";

fn is_empty_row(shown: &Range<usize>) -> bool {
    shown.len() == EMPTY_ROW.len()
}

/// What is beside the text, by the places in the text with folds.
struct Placed {
    hints: Vec<Hint>,
    /// The empty rows above lines, by the lines' starts: as many times as there are rows.
    above: Vec<usize>,
}

impl Beside<'_> {
    /// Without what is in folded text.
    fn placed(&self, folds: &Map, folded: &Document) -> Placed {
        let shows = |at: usize| folds.backward(folds.forward(at)) == at;
        let line_start = |at: usize| folded.char_index(folded.position_of(folds.forward(at)).0, 0);
        let mut above: Vec<_> = self.above.iter().filter(|at| shows(**at)).map(|at| line_start(*at)).collect();
        above.dedup();
        let gaps = self.gaps.iter().filter(|(at, _)| shows(*at));
        above.extend(gaps.flat_map(|&(at, rows)| std::iter::repeat_n(line_start(at), rows)));
        above.sort();
        Placed { hints: self.hints.iter().filter(|(at, _)| shows(*at)).map(|&(at, width)| (folds.forward(at), width)).collect(), above }
    }
}

/// What is put into the lines, and where.
fn put_in(lines: Range<usize>, wrapping: &Wrapping, above: &[usize]) -> Vec<(usize, String)> {
    let doc = wrapping.doc;
    let first = doc.char_index(lines.start, 0);
    let last = doc.char_index(lines.end - 1, doc.line_len(lines.end - 1));
    let above = above.iter().filter(|at| (first..=last).contains(*at));
    let mut rows: Vec<_> = above.map(|&at| (at, EMPTY_ROW.to_owned())).collect();
    rows.extend(wrapping.lines(lines).into_iter().map(|(at, indent)| (at, wrap_text(indent))));
    rows.sort_by_key(|(at, _)| *at);
    rows
}

/// What decides where a text is wrapped.
struct Wrapping<'a> {
    doc: &'a Document,
    room: &'a Room,
    folds: &'a Map,
    indent: Indent,
    hints: &'a [Hint],
}

/// Where a row ends.
struct Row {
    /// The first character of the next one, if there is one.
    end: Option<usize>,
    /// Up to where characters decided that.
    seen: usize,
}

impl Wrapping<'_> {
    /// Where lines are wrapped, and how many columns the rows after are indented by.
    fn lines(&self, lines: Range<usize>) -> Vec<(usize, usize)> {
        let mut breaks = Vec::new();
        if self.room.wraps() {
            for line in lines {
                let start = self.doc.char_index(line, 0);
                self.line(start..start + self.doc.line_len(line), None, &mut breaks, |_| false);
            }
        }
        breaks
    }

    /// Where the row from `first` in the line `line` ends, indented by `indent` columns if it isn't the line's first
    /// (`SoftWrapEngine.calcSoftWrapOffset`, with the default language-independent rules).
    fn row(&self, line: &Range<usize>, first: usize, indent: Option<usize>) -> Row {
        let mut x = indent.map_or(0., |columns| self.room.text_start(columns, self.indent));
        let mut hints = self.hints[self.hints.partition_point(|hint| hint.0 < first)..].iter().peekable();
        let mut folds = self.folds.0[self.folds.0.partition_point(|(_, d)| d.start < first)..].iter().map(|(_, d)| d).peekable();
        let mut rest = self.doc.rope().chars_at(first);
        let mut chars = Vec::new();
        // The row ends after `least` and up to `most`. A folded part is one element, and what is before it isn't looked at.
        let (mut least, mut most, mut is_after_fold) = (None, None, false);
        let mut start = first;
        while start < line.end {
            let fold = folds.next_if(|d| d.start == start);
            let end = fold.map_or(start + 1, |d| d.end);
            for (at, c) in (start..end).zip(&mut rest) {
                while let Some(hint) = hints.next_if(|hint| hint.0 == at) {
                    x += hint.1;
                }
                x = self.room.end_of(c, x, self.doc.tab_size());
                chars.push(c);
            }
            let fits = x + self.room.signs[0] <= self.room.width;
            if least.is_none() || fits && fold.is_some() {
                (least, is_after_fold) = (Some(end), fold.is_some());
            } else {
                if !fits && most.is_none() {
                    most = Some(start);
                    least = least.max(most.filter(|_| fold.is_some()));
                }
                if x > self.room.width {
                    break;
                }
            }
            start = end;
        }
        let seen = first + chars.len();
        let (Some(least), Some(most), true) = (least, most, start < line.end) else { return Row { end: None, seen } };
        let basic = |at: usize| matches!(chars[at - first], ' ' | '\t' | '\u{2f00}'..='\u{ffff}');
        let end = if least >= most {
            least
        } else if basic(most) {
            most
        } else {
            let before = least - 1;
            let near = (before..most).rev().take(BASIC_LOOK_BACK_LENGTH).find(|&at| basic(at)).map(|at| at + 1);
            let words = || crate::text_actions::wrap_position(&chars[before - first..], most - before).map(|at| before + at);
            near.or_else(words).unwrap_or(if is_after_fold { least } else { most }).clamp(least, most)
        };
        Row { end: Some(end).filter(|end| *end < line.end), seen }
    }

    /// Adds where the line of the characters `line` is wrapped, from its start or after a wrap `from`, until `is_known` says that
    /// the wraps from one on are. Whether it did.
    fn line(
        &self,
        line: Range<usize>,
        from: Option<(usize, usize)>,
        breaks: &mut Vec<(usize, usize)>,
        is_known: impl Fn((usize, usize)) -> bool,
    ) -> bool {
        // `skipFittingLines`: even one of tabs or of the widest codes only fits.
        let tab = self.doc.tab_size();
        let hints = &self.hints[self.hints.partition_point(|hint| hint.0 < line.start)..];
        let hints = &hints[..hints.partition_point(|hint| hint.0 <= line.end)];
        let widest = (line.len() * tab.max(LONGEST_CODE)) as f32 * self.room.space;
        if widest + hints.iter().map(|hint| hint.1).sum::<f32>() <= self.room.width {
            return false;
        }
        let (mut first, mut row_indent) = from.map_or((line.start, None), |(at, indent)| (at, Some(indent)));
        while first < line.end {
            let Some(at) = self.row(&line, first, row_indent).end else { break };
            let indent = *row_indent.get_or_insert_with(|| {
                let own: Vec<_> = (first..at).zip(self.doc.rope().chars_at(first)).map(|(_, c)| c).collect();
                let blanks = own.iter().position(|c| !matches!(c, ' ' | '\t')).unwrap_or(0);
                let own = own[..blanks].iter().fold(0, |x, &c| crate::line_actions::advance(x, c, tab));
                self.indent.map_or(0, |more| own + more)
            });
            breaks.push((at, indent));
            if is_known((at, indent)) {
                return true;
            }
            first = at;
        }
        false
    }
}

/// How many lines `doc` has when wrapped for `room`.
pub(super) fn wrapped_lines(doc: &Document, room: &Room, indent: Indent) -> usize {
    let wrapping = Wrapping { doc, room, folds: &Map::default(), indent, hints: &[] };
    doc.line_count() + wrapping.lines(0..doc.line_count()).len()
}

/// Which wraps and empty rows an edit leaves before it and after, as numbers of them in the map before it.
struct Unchanged {
    before: usize,
    after: usize,
}

impl Projection {
    pub fn build(
        source: Arc<Document>,
        room: impl Into<Room>,
        folded: &[(Range<usize>, SharedString)],
        indent: Indent,
        beside: Beside,
    ) -> Self {
        let room = room.into();
        let mut folds = Map::default();
        let mut wraps = Map::default();
        let folded = folds.replace(&source, folded.iter().map(|(range, placeholder)| (range.clone(), placeholder.to_string())));
        let folded = folded.map_or_else(|| source.clone(), Arc::new);
        let placed = beside.placed(&folds, &folded);
        let wrapping = Wrapping { doc: &folded, room: &room, folds: &folds, indent, hints: &placed.hints };
        let rows = put_in(0..folded.line_count(), &wrapping, &placed.above);
        let doc = wraps.replace(&folded, rows.into_iter().map(|(at, text)| (at..at, text)));
        let mut doc = doc.map_or_else(|| folded.clone(), Arc::new);
        if beside.below > 0 {
            let doc = Arc::make_mut(&mut doc);
            doc.replace(doc.len_chars(), doc.len_chars(), &EMPTY_ROW.repeat(beside.below));
        }
        Self { doc, source, room, indent, folds, folded, wraps, below: beside.below }
    }
    /// After an edit apart from what is folded.
    fn edited(&self, source: &Arc<Document>, start: usize, end: usize, inserted: &str, indent: Indent, beside: Beside) -> Self {
        let length = inserted.chars().count();
        let (folds, folded) = self.refolded(source, start, end, inserted);
        let placed = beside.placed(&folds, &folded);
        let (start, end) = (self.folds.forward(start), self.folds.forward(end));

        let wrapping = Wrapping { doc: &folded, room: &self.room, folds: &folds, indent, hints: &placed.hints };
        let (first, _) = folded.position_of(start);
        let (last, _) = folded.position_of(start + length);
        let line = folded.char_index(first, 0)..folded.char_index(last, folded.line_len(last));
        let earlier = |at: usize| at + (end - start) - length;
        let is_one_line = first == last && self.folded.position_of(start).0 == self.folded.position_of(end).0;
        let part =
            (is_one_line && self.room.wraps()).then(|| self.wrapped_part(&wrapping, &line, start..end, length, &placed.above)).flatten();
        let (put, unchanged, from, to) = part.unwrap_or_else(|| {
            let before = self.wraps.0.partition_point(|(at, _)| at.start < line.start);
            let after = self.wraps.0.partition_point(|(at, _)| at.start <= earlier(line.end));
            (put_in(first..last + 1, &wrapping, &placed.above), Unchanged { before, after }, line.start, line.end)
        });
        let kept = &self.wraps.0[..unchanged.before];
        let after = &self.wraps.0[unchanged.after..];
        let shown_from = match kept.last() {
            Some((at, shown)) => shown.end + from - at.start,
            None => from,
        };
        let shown_to = match after.first().filter(|(at, _)| at.start == earlier(to)) {
            Some((_, shown)) => shown.start,
            None => self.wraps.forward(earlier(to)),
        };

        let mut wraps = Map(kept.to_vec());
        let mut text = String::new();
        let (mut done, mut length) = (from, shown_from);
        for (at, put) in put {
            text.push_str(&folded.text(done, at));
            text.push_str(&put);
            let shown = length + at - done;
            length = shown + put.chars().count();
            done = at;
            wraps.0.push((at..at, shown..length));
        }
        text.push_str(&folded.text(done, to));
        length += to - done;
        let before_to = earlier(to);
        wraps.0.extend(after.iter().map(|(at, shown)| {
            let (at, start) = (at.start - before_to + to, shown.start - shown_to + length);
            (at..at, start..start + shown.len())
        }));
        let mut doc = (*self.doc).clone();
        doc.replace(shown_from, shown_to, &text);
        Self { doc: Arc::new(doc), source: source.clone(), room: self.room.clone(), indent, folds, folded, wraps, below: self.below }
    }
    /// After an edit of `changed`, in the text with folds, to `length` characters within the line that is `line` now: what is put
    /// into it from the last row before the change that it leaves as it was, to where the rows are again as they were (as
    /// `SoftWrapApplianceManager` ends an update); and from where to where that is. None if the whole line has to be wrapped.
    fn wrapped_part(
        &self,
        wrapping: &Wrapping,
        line: &Range<usize>,
        changed: Range<usize>,
        length: usize,
        above: &[usize],
    ) -> Option<(Vec<(usize, String)>, Unchanged, usize, usize)> {
        let indent_of = |shown: &Range<usize>| shown.len() - wrap_text(0).chars().count();
        let first = self.wraps.0.partition_point(|(at, _)| at.start <= line.start);
        let empty_rows = first - self.wraps.0.partition_point(|(at, _)| at.start < line.start);
        if empty_rows != above.iter().filter(|at| line.contains(at) || **at == line.start).count() {
            return None;
        }
        // A later row is decided by later characters, but for the first, which has another indentation.
        let stays = |row: Row| row.end.is_some() && row.seen <= changed.start;
        let last = self.wraps.0.partition_point(|(at, _)| at.start < changed.start);
        let from = if last > first && stays(wrapping.row(line, line.start, None)) {
            (first..last).rev().find(|&wrap| {
                wrap == first || {
                    let (at, shown) = &self.wraps.0[wrap - 1];
                    stays(wrapping.row(line, at.start, Some(indent_of(shown))))
                }
            })
        } else {
            None
        };
        let earlier = |at: usize| at + changed.len() - length;
        let find = |at: usize| self.wraps.0[first..].binary_search_by_key(&at, |(at, _)| at.start).ok().map(|n| first + n);
        let known = |(at, indent): (usize, usize)| {
            let is_after = at > changed.start + length;
            is_after.then(|| find(earlier(at))).flatten().filter(|&n| indent_of(&self.wraps.0[n].1) == indent)
        };
        let start = from.map(|wrap| &self.wraps.0[wrap]).map(|(at, shown)| (at.start, indent_of(shown)));
        let mut breaks = Vec::new();
        let ends = wrapping.line(line.clone(), start, &mut breaks, |at| known(at).is_some());
        let end = if ends { breaks.pop().and_then(|at| Some((at.0, known(at)?))) } else { None };
        let (to, after) = end.unwrap_or_else(|| (line.end, self.wraps.0.partition_point(|(at, _)| at.start <= earlier(line.end))));
        let unchanged = Unchanged { before: from.map_or(first, |wrap| wrap + 1), after };
        let put = breaks.into_iter().map(|(at, indent)| (at, wrap_text(indent))).collect();
        Some((put, unchanged, start.map_or(line.start, |(at, _)| at), to))
    }
    /// What is folded after an edit apart from it, and the text with it replaced.
    fn refolded(&self, source: &Arc<Document>, start: usize, end: usize, inserted: &str) -> (Map, Arc<Document>) {
        if self.folds.0.is_empty() {
            return (Map::default(), source.clone());
        }
        let mut doc = (*self.folded).clone();
        doc.replace(self.folds.forward(start), self.folds.forward(end), inserted);
        let length = inserted.chars().count();
        let moved = |r: &Range<usize>| r.start - end + start + length..r.end - end + start + length;
        // As many characters are before a fold's placeholder that aren't before the fold as were.
        let folds = self.folds.0.iter().map(|(fold, shown)| {
            let by = |r: &Range<usize>, from: usize| r.start + length + start - from..r.end + length + start - from;
            if fold.start >= end { (moved(fold), by(shown, end)) } else { (fold.clone(), shown.clone()) }
        });
        (Map(folds.collect()), Arc::new(doc))
    }
    /// What is folded in the characters `r`, with where its placeholder shows.
    pub fn placeholders(&self, r: Range<usize>) -> Vec<(Range<usize>, Range<usize>)> {
        let shown = |at: &Range<usize>| self.wraps.forward(at.start)..self.wraps.forward(at.end - 1) + 1;
        let first = self.folds.0.partition_point(|(_, at)| shown(at).end <= r.start);
        let folds = self.folds.0[first..].iter().map(|(fold, at)| (fold.clone(), shown(at)));
        folds.take_while(|(_, shown)| shown.start < r.end).collect()
    }
    pub fn has_folds(&self) -> bool {
        !self.folds.0.is_empty()
    }
    /// Where the placeholder shows of the fold that all of the characters `r` are in, which may begin and end with it
    /// (`EditorPainter.collectVisibleInnerHighlighters`).
    pub fn placeholder_around(&self, r: &Range<usize>) -> Option<(Position, Position)> {
        let first = self.folds.0.partition_point(|(fold, _)| fold.end < r.end);
        let (_, at) = self.folds.0[first..].iter().take(2).find(|(fold, _)| fold.start <= r.start && r.end <= fold.end)?;
        // An empty one right after a fold isn't in it.
        if r.is_empty() && self.folds.backward(at.end) == r.start {
            return None;
        }
        let place = |at| {
            let (line, column) = self.doc.position_of(at);
            Position { line, column }
        };
        Some((place(self.wraps.forward(at.start)), place(self.wraps.forward(at.end - 1) + 1)))
    }
    pub fn visual(&self, p: Position) -> Position {
        let i = self.source.char_index(p.line, p.column);
        let (line, column) = self.doc.position_of(self.wraps.forward(self.folds.forward(i)));
        // As far past the row's end as it is past its line's.
        let past = p.column.saturating_sub(self.source.line_len(p.line));
        let past = if past > 0 && column == self.doc.line_len(line) { past } else { 0 };
        Position { line, column: column.saturating_add(past) }
    }
    /// Where a range that isn't empty shows its end `p`: before a soft wrap there (`offsetToVisualPosition` with
    /// `beforeSoftWrap`).
    pub fn visual_end(&self, p: Position) -> Position {
        let at = self.folds.forward(self.source.char_index(p.line, p.column));
        match self.wraps.0.binary_search_by_key(&at, |(wrap, _)| wrap.start).map(|n| &self.wraps.0[n].1) {
            Ok(shown) if !is_empty_row(shown) => {
                let (line, column) = self.doc.position_of(shown.start);
                Position { line, column }
            }
            _ => self.visual(p),
        }
    }
    /// Whether a row starts at `p` in the middle of a line.
    pub fn wraps_at(&self, p: Position) -> bool {
        let at = self.folds.forward(self.source.char_index(p.line, p.column));
        self.wraps.0.binary_search_by_key(&at, |(wrap, _)| wrap.start).is_ok_and(|n| !is_empty_row(&self.wraps.0[n].1))
    }
    /// The rows between lines that an empty row is of, if it is one.
    pub fn empty_rows(&self, row: usize) -> Option<Range<usize>> {
        let count = self.doc.line_count();
        if row >= count - self.below {
            return Some(count - self.below..count);
        }
        let start = self.doc.char_index(row, 0);
        let n = self.wraps.0.binary_search_by_key(&start, |(_, shown)| shown.start).ok()?;
        is_empty_row(&self.wraps.0[n].1).then(|| self.rows_above(self.wraps.0[n].0.start))
    }
    /// The empty rows above the line that starts at a place in the text with folds.
    fn rows_above(&self, line_start: usize) -> Range<usize> {
        let first = self.wraps.0.partition_point(|(at, _)| at.start < line_start);
        let count = self.wraps.0[first..].partition_point(|(at, shown)| at.start == line_start && is_empty_row(shown));
        let row = self.doc.position_of(self.wraps.forward(line_start)).0;
        row - count..row
    }
    /// Whether a row is an empty one above a line, or below the last.
    pub fn is_empty_row(&self, row: usize) -> bool {
        self.empty_rows(row).is_some()
    }
    /// The row itself, or the one of text that an empty one belongs to: under it, or above it below the last line.
    pub fn text_row(&self, row: usize) -> usize {
        match self.empty_rows(row) {
            Some(rows) if rows.end == self.doc.line_count() => rows.start - 1,
            Some(rows) => rows.end,
            None => row,
        }
    }
    /// For each of some lines, in order, how many rows of text are above it.
    pub fn text_rows_above(&self, lines: impl Iterator<Item = usize>) -> Vec<usize> {
        let (mut next, mut empty) = (0, 0);
        let rows_above = |line: usize| {
            let at = self.folds.forward(self.source.char_index(line, 0));
            let more = self.wraps.0[next..].partition_point(|(put, _)| put.start <= at);
            empty += self.wraps.0[next..next + more].iter().filter(|(_, shown)| is_empty_row(shown)).count();
            next += more;
            self.doc.position_of(self.wraps.forward(at)).0 - empty
        };
        lines.map(rows_above).collect()
    }
    /// Where the empty rows show of each of some places in order with how many it has, unless it is in folded text.
    pub fn gap_rows(&self, gaps: &[(usize, usize)]) -> Vec<Option<Range<usize>>> {
        let mut shown: Vec<Option<Range<usize>>> = Vec::with_capacity(gaps.len());
        let mut line = None;
        for &(at, rows) in gaps {
            let folded = self.folds.forward(at);
            if self.folds.backward(folded) != at {
                shown.push(None);
                continue;
            }
            let line_start = self.folded.char_index(self.folded.position_of(folded).0, 0);
            let start = match line {
                Some((own, end)) if own == line_start => end,
                _ => self.rows_above(line_start).start,
            };
            line = Some((line_start, start + rows));
            shown.push(Some(start..start + rows));
        }
        shown
    }
    /// The rows below the last line.
    pub fn rows_below(&self) -> Range<usize> {
        self.doc.line_count() - self.below..self.doc.line_count()
    }
    /// `getNumberOfSoftWrapsBefore`.
    fn wraps_before(&self, offset: usize) -> usize {
        let at = self.folds.forward(offset);
        let before = &self.wraps.0[..self.wraps.0.partition_point(|(wrap, _)| wrap.start < at)];
        before.iter().filter(|(_, shown)| !is_empty_row(shown)).count()
    }
    /// The next row of text up or down.
    pub fn next_row(&self, row: usize, up: bool) -> Option<usize> {
        let next = if up { row.checked_sub(1)? } else { row + 1 };
        match self.empty_rows(next) {
            Some(rows) if up => rows.start.checked_sub(1),
            Some(rows) => Some(rows.end).filter(|row| *row < self.doc.line_count()),
            None => Some(next).filter(|row| *row < self.doc.line_count()),
        }
    }
    /// The row that the caret goes to up or down: the next one, or `page` rows away.
    pub fn row_from(&self, row: usize, up: bool, page: Option<usize>) -> Option<usize> {
        match page {
            None => self.next_row(row, up),
            Some(page) if up => row.checked_sub(page).map(|row| self.text_row(row)),
            Some(page) => Some(row + page).filter(|row| *row < self.doc.line_count()).map(|row| self.text_row(row)),
        }
    }
    /// The first empty row above the line of a place in the text, if it has one and the place isn't in folded text.
    pub fn row_above(&self, offset: usize) -> Option<usize> {
        let at = self.folds.forward(offset);
        let rows = self.rows_above(self.folded.char_index(self.folded.position_of(at).0, 0));
        (!rows.is_empty() && self.folds.backward(at) == offset).then_some(rows.start)
    }
    /// The last place in a row: before the sign, if it is wrapped, and whether it is.
    pub fn row_end(&self, row: usize) -> (Position, bool) {
        let end = self.doc.line_len(row);
        let sign = self.doc.char_index(row, end).wrapping_sub(1);
        let wrapped = end > 0 && self.wraps.0.binary_search_by_key(&sign, |(_, shown)| shown.start).is_ok();
        (Position { line: row, column: end - usize::from(wrapped) }, wrapped)
    }
    /// The place in the text at `p`, and whether `p` is at or past a wrapped row's end, or before the text of the row after,
    /// where a caret may be too.
    pub fn place(&self, p: Position) -> (Position, bool) {
        let (end, wrapped) = self.row_end(p.line);
        if wrapped && p.column >= end.column {
            return (self.logical(end), true);
        }
        let start = self.doc.char_index(p.line, 0);
        let sign = self.wraps.0.partition_point(|(_, shown)| shown.end <= start);
        let indent = self.wraps.0.get(sign).filter(|(_, shown)| shown.start < start).map_or(0, |(_, shown)| shown.end - start);
        (self.logical(p), p.column < indent)
    }
    /// `FoldingModel.isOffsetCollapsed`.
    pub fn is_folded(&self, offset: usize) -> bool {
        self.fold_at(offset).is_some()
    }
    /// `FoldingModelInternal.getCollapsedRegionAtOffset`.
    pub fn fold_at(&self, offset: usize) -> Option<&Range<usize>> {
        let next = self.folds.0.partition_point(|(fold, _)| fold.start <= offset);
        self.folds.0[..next].last().map(|(fold, _)| fold).filter(|fold| offset < fold.end)
    }
    pub fn logical(&self, p: Position) -> Position {
        let (line, column) = self.source.position_of(self.source_of(self.doc.char_index(p.line, p.column)));
        let past = p.column.saturating_sub(self.doc.line_len(p.line));
        let past = if past > 0 && !self.row_end(p.line).1 { past } else { 0 };
        Position { line, column: column.saturating_add(past) }
    }
    /// The place in the source of a shown character, the source's end for those below the last line.
    fn source_of(&self, shown: usize) -> usize {
        self.folds.backward(self.wraps.backward(shown).min(self.folded.len_chars()))
    }
    /// The source characters shown in the characters `r`.
    pub fn source_range(&self, r: Range<usize>) -> Range<usize> {
        self.source_of(r.start)..self.source_of(r.end)
    }
    /// Where the source characters `r` are shown: not the folds' placeholders or the wraps' signs.
    pub fn shown_ranges(&self, r: Range<usize>) -> Vec<Range<usize>> {
        let (mut folded, mut out) = (Vec::new(), Vec::new());
        self.folds.pieces(r, &mut folded);
        folded.into_iter().for_each(|r| self.wraps.pieces(r, &mut out));
        out
    }
    /// After which column a wrapped row's text starts, and how far from the left.
    pub fn text_start(&self, row: usize) -> Option<(usize, f32)> {
        let start = self.doc.char_index(row, 0);
        let (_, shown) = self.wraps.0.get(self.wraps.0.partition_point(|(_, shown)| shown.end <= start))?;
        let column = shown.end - start;
        (shown.start < start).then(|| (column, self.room.text_start(column - 1, self.indent)))
    }
    /// The signs of the wraps in the characters `r`, in order.
    pub fn wrap_signs(&self, r: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
        let first = self.wraps.0.partition_point(|(_, shown)| shown.end <= r.start);
        let signs = self.wraps.0[first..].iter().map(|(_, shown)| shown.clone()).filter(|shown| !is_empty_row(shown));
        signs.take_while(move |shown| shown.start < r.end)
    }
    /// The line whose text a row shows, and whether the row starts and whether it ends in the middle of it (`VisualLinesIterator`);
    /// none for an empty row.
    pub fn line_shown(&self, row: usize) -> Option<(usize, bool, bool)> {
        let start = self.logical(Position { line: row, column: 0 });
        (!self.is_empty_row(row)).then(|| (start.line, start.column > 0, self.row_end(row).1))
    }
}

impl Editor {
    pub fn soft_wraps(&self) -> bool {
        self.layout.soft
    }
    /// Wraps lines at the view's width, or not (`SoftWrapsEditorCustomization`).
    pub fn set_soft_wraps(&mut self, soft: bool, cx: &mut Context<Self>) {
        self.layout.soft_chosen = true;
        self.wrap(soft, cx);
    }

    /// Wraps the lines of a file whose name the settings have, unless that was chosen for this editor. One too large
    /// for language features isn't wrapped by itself.
    /// The settings changed, or the file's name.
    pub(super) fn wrap_by_name(&mut self, cx: &mut Context<Self>) {
        self.layout.cache.get_mut().take();
        if !self.layout.soft_chosen && self.embedded.is_none() && !self.one_line {
            // An editor without a file isn't one of the main editors.
            let is_file = self.document.name().is_some() && self.kind == EditorKind::MainEditor && self.document.language_features;
            self.wrap(is_file && crate::GeneralSettings::get(cx).wraps(self.document.name()), cx);
        }
    }

    /// The document is another: wraps its lines if some are very long (`SoftWrapModelImpl`'s constructor).
    pub(super) fn wrap_if_very_long(&mut self, cx: &mut Context<Self>) {
        let limit = FORCE_SOFT_WRAPS_OVER.count().max(0) as usize;
        if !self.layout.soft && self.document.has_line_over(limit) {
            self.force_wrapping(cx);
        }
    }

    /// `SoftWrapModelImpl.documentChanged`: the lines `changed` may be very long now.
    pub(super) fn wrap_if_very_long_now(&mut self, mut changed: Range<usize>, cx: &mut Context<Self>) {
        let limit = FORCE_SOFT_WRAPS_OVER.count().max(0) as usize;
        if !self.layout.soft && changed.any(|line| self.document.line_len(line) > limit) {
            self.force_wrapping(cx);
        }
    }

    /// `forceSoftWraps`, unless the lines were unwrapped again since.
    fn force_wrapping(&mut self, cx: &mut Context<Self>) {
        if !self.layout.soft && !self.one_line && self.layout.forced != Some(false) {
            (self.layout.forced, self.layout.soft_chosen) = (Some(true), true);
            self.wrap(true, cx);
        }
    }

    /// Whether lines are wrapped because some are very long (or were), even if all fit.
    pub fn has_forced_wraps(&self) -> bool {
        self.layout.forced == Some(true)
    }

    /// Whether lines are wrapped because some are very long, for the banner that tells of it (`ForcedSoftWrapsNotificationProvider`).
    pub fn wraps_by_force(&self, cx: &App) -> bool {
        self.has_forced_wraps() && self.projection(cx).is_some_and(|view| view.room.wraps() && !view.wraps.0.is_empty())
    }

    /// The banner's "Hide notification".
    pub fn forget_forced_wraps(&mut self, cx: &mut Context<Self>) {
        self.layout.forced = None;
        cx.notify();
    }

    fn wrap(&mut self, soft: bool, cx: &mut Context<Self>) {
        if self.layout.soft != soft {
            self.layout.soft = soft;
            self.scroll.x = px(0.);
            cx.notify();
        }
    }
    pub(super) fn projection(&self, cx: &App) -> Option<Rc<Projection>> {
        let is_plain = !self.layout.soft && !self.layout.folds.any_collapsed() && !self.has_lens_rows() && self.gaps.is_empty();
        if self.column_mode || is_plain {
            return None;
        }
        let room = if self.layout.soft {
            let bar = self.bar_width(cx);
            let area = self.view_width() - px(self.gutter(cx).width) - bar;
            // `DefaultVisibleAreaWidthProvider`: centered text wraps at the right margin.
            let has_margin = self.document.right_margin() > 0 && self.is_distraction_free(cx);
            let area = if has_margin { area.min(px(self.centered_width(cx))) } else { area };
            if area > px(0.) {
                let (font, size) = self.font(cx);
                Room::new(f32::from(area), &self.metrics(cx), &font, size, cx)
            } else {
                Room::tentative()
            }
        } else {
            Room::default()
        };
        let mut cache = self.layout.cache.borrow_mut();
        if cache.as_ref().is_none_or(|p| p.room != room) {
            let hints = if room.wraps() { self.hint_widths(cx) } else { Vec::new() };
            let folded: Vec<_> = self.layout.folds.outermost().map(|region| (region.range.clone(), region.placeholder.clone())).collect();
            let (above, gaps) = (self.lens_places(), self.gaps.places());
            let beside = Beside { hints: &hints, above: &above, gaps: &gaps, below: self.gaps.below() };
            *cache = Some(Rc::new(Projection::build(self.document.clone(), room, &folded, wrap_indent(cx), beside)));
        }
        cache.clone()
    }
    /// `recalculateIfNecessary`: once the view has another width, it scrolls by as many rows as came or went above it.
    pub(super) fn keep_top_row(&mut self, cx: &App) {
        let Some(before) = self.layout.top.take() else { return };
        let Some(view) = self.projection(cx).filter(|view| view.room.wraps() && view.room != before.room) else { return };
        let more = view.wraps_before(before.offset) as f32 - before.wraps as f32;
        if more != 0. {
            self.scroll_at_once();
            self.scroll.y += self.metrics(cx).line_height_px() * more;
            self.clamp_scroll(cx);
        }
    }
    /// `updateLastTopLeftCornerOffset`.
    pub(super) fn note_top_row(&mut self, cx: &App) {
        self.layout.top = self.projection(cx).filter(|view| view.room.wraps()).map(|view| {
            let offset = if self.scroll.y == px(0.) {
                0
            } else {
                let row = 1 + (self.scroll.y / self.metrics(cx).line_height_px()) as usize;
                let row = view.doc.char_index(row.min(view.doc.line_count() - 1), 0);
                view.source_range(row..row).start
            };
            TopRow { room: view.room.clone(), offset, wraps: view.wraps_before(offset) }
        });
    }
    pub(super) fn view_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.fold_action(id, window, cx) {
            return true;
        }
        if id != "EditorToggleUseSoftWraps" {
            return false;
        }
        self.toggle_soft_wraps(!self.layout.soft, window, cx);
        true
    }

    /// Wraps lines or not, the text at the view's top left staying at its top (`AbstractToggleUseSoftWrapsAction.toggleSoftWraps`).
    pub fn toggle_soft_wraps(&mut self, soft: bool, window: &mut Window, cx: &mut Context<Self>) {
        let line_height = self.metrics(cx).line_height_px();
        let last = self.projection(cx).map_or(self.document.line_count(), |view| view.doc.line_count()) - 1;
        let row = ((self.scroll.y / line_height) as usize).min(last);
        let shift = self.scroll.y - line_height * row as f32;
        let place = self.spot_in_row(row, self.scroll.x, window, cx).place;
        let anchor = self.projection(cx).map_or(place, |view| view.logical(place));
        self.set_soft_wraps(soft, cx);
        if !soft && self.layout.forced == Some(true) {
            self.layout.forced = Some(false);
        }
        self.layout.cache.get_mut().take();
        self.scroll_at_once();
        let row = self.projection(cx).map_or(anchor, |view| view.visual(anchor)).line;
        self.scroll.y = line_height * row as f32 + shift;
        self.clamp_scroll(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_ranges_as_shown() {
        let source = Arc::new(Document::from_text("abcdefghij"));
        let p = Projection::build(source, 7, &[(2..7, "...".into())], None, Beside::default());
        let shown = |r| p.shown_ranges(r).into_iter().map(|r| p.doc.text(r.start, r.end)).collect::<Vec<_>>();
        // Rather after what is folded than before it.
        assert_eq!(p.doc.contents(), "ab...⤦\n⤥hij");
        assert_eq!(shown(0..10), ["ab", "hij"]);
        assert_eq!(shown(1..8), ["b", "h"]);
        assert_eq!(shown(3..6), Vec::<String>::new());
        assert_eq!(shown(8..9), ["i"]);
    }

    #[test]
    fn rows_break_before_a_sign_behind_a_word() {
        let wrapped = |text: &str| Projection::build(Arc::new(Document::from_text(text)), 12, &[], None, Beside::default()).doc.contents();
        assert_eq!(wrapped("some-long-names"), "some-long⤦\n⤥-names");
        // A place by a rule only if the row isn't much shorter then.
        assert_eq!(wrapped("a(b+c+d+e+f+g"), "a(b+c+d+e+f⤦\n⤥+g");
        assert_eq!(wrapped("abcde(ab-cd-ef"), "abcde⤦\n⤥(ab-cd-ef");
        assert_eq!(wrapped("abcdefghijklmnop"), "abcdefghijk⤦\n⤥lmnop");
    }

    #[test]
    fn wrapped_rows_start_at_the_text() {
        let wrapped =
            |text: &str, indent| Projection::build(Arc::new(Document::from_text(text)), 12, &[], indent, Beside::default()).doc.contents();
        assert_eq!(wrapped("  one two three four", Some(0)), "  one two ⤦\n  ⤥three ⤦\n  ⤥four");
        assert_eq!(wrapped("  one two three", Some(2)), "  one two ⤦\n    ⤥three");
        assert_eq!(wrapped("  one two three", None), "  one two ⤦\n⤥three");
        assert_eq!(wrapped("\tone three\n", Some(0)), "\tone ⤦\n    ⤥three\n");
        // What is no text takes room too, in the row of the character after it.
        let hints = [(6, 4.)];
        let hinted = Projection::build(
            Arc::new(Document::from_text("  one two three")),
            12,
            &[],
            None,
            Beside { hints: &hints, ..Beside::default() },
        );
        assert_eq!(hinted.doc.contents(), "  one ⤦\n⤥two ⤦\n⤥three");
        // A line wrapped in its indentation has none to keep.
        assert_eq!(wrapped("            ab", Some(0)), "           ⤦\n⤥ ab");
        // An indentation wider than the view still leaves room for a character.
        assert_eq!(wrapped("        ab cdef", Some(10)).matches('\n').count(), 4);
    }

    #[test]
    fn signs_take_the_room_of_their_font() {
        let wrapped = |room| Projection::build(Arc::new(Document::from_text("longer")), room, &[], None, Beside::default()).doc.contents();
        assert_eq!(wrapped(Room { width: 4.9, ..4.into() }), "lon⤦\n⤥ger");
        assert_eq!(wrapped(Room { width: 4.9, signs: [0.9; 2], ..4.into() }), "long⤦\n⤥er");
    }

    #[test]
    fn wraps_are_counted_before_a_place() {
        let source = Arc::new(Document::from_text("one two three\none two three"));
        let narrow = Projection::build(source.clone(), 7, &[], None, Beside { above: &[14], ..Beside::default() });
        assert_eq!(narrow.doc.contents(), "one ⤦\n⤥two ⤦\n⤥three\n\none ⤦\n⤥two ⤦\n⤥three");
        // A wrap at the place itself isn't before it, nor is an empty row above a line one.
        assert_eq!([0, 4, 5, 14, 27].map(|offset| narrow.wraps_before(offset)), [0, 0, 1, 2, 4]);
        assert_eq!(Projection::build(source, 80, &[], None, Beside::default()).wraps_before(27), 0);
    }

    #[test]
    fn a_wrap_is_looked_for_after_a_fold() {
        let doc = Arc::new(Document::from_text("a git options commit -F /private/some/long/path/of/a/file"));
        let row = |folds: &[_]| Projection::build(doc.clone(), 46, folds, None, Beside::default()).doc.line(0).to_string();
        // A blank counts more than a slash, but less so the farther before it the blank is, counted from the fold.
        assert_eq!(row(&[]), "a git options commit -F ⤦");
        assert_eq!(row(&[(6..13, "...".into())]), "a git ... commit -F /private/some/long/path⤦");
    }

    #[test]
    fn wraps_keep_source_offsets() {
        let doc = Arc::new(Document::from_text("😀abc def ghi\r\nx"));
        let p = Projection::build(doc.clone(), 7, &[], None, Beside::default());
        assert_eq!(p.doc.line(0), "😀abc ⤦");
        assert_eq!([0, 1].map(|row| p.line_shown(row)), [Some((0, false, true)), Some((0, true, true))]);
        for i in 0..doc.len_chars() {
            let (line, column) = doc.position_of(i);
            if column <= doc.line_len(line) {
                let a = Position { line, column };
                assert_eq!(p.logical(p.visual(a)), a);
                assert_eq!(p.logical(p.visual_end(a)), a);
            }
        }
        // At a wrap a range starts in the row after it and ends in the one before.
        let at = |line, column| Position { line, column };
        assert_eq!((p.visual(at(0, 5)), p.visual_end(at(0, 5))), (at(1, 1), at(0, 5)));
        assert_eq!(p.visual_end(at(0, 4)), p.visual(at(0, 4)));
    }
    #[test]
    fn multiline_placeholder() {
        let p = Projection::build(Arc::new(Document::from_text("😀ab\ncd!\nf")), 0, &[(2..6, "...".into())], None, Beside::default());
        assert_eq!(p.doc.line(0), "😀a...!");
        assert_eq!(p.line_shown(1), Some((2, false, false)));
        assert_eq!(p.logical(Position { line: 0, column: 5 }), Position { line: 1, column: 2 });
        assert_eq!(p.placeholders(0..9), [(2..6, 2..5)]);
        assert!(p.placeholders(0..2).is_empty() && p.placeholders(5..9).is_empty());
        let at = |column| Position { line: 0, column };
        for inside in [2..6, 2..3, 4..6, 3..3] {
            assert_eq!(p.placeholder_around(&inside), Some((at(2), at(5))), "{inside:?}");
        }
        for outside in [1..3, 5..7, 0..1, 6..7, 6..6] {
            assert_eq!(p.placeholder_around(&outside), None, "{outside:?}");
        }
    }

    #[test]
    fn edits_show_as_the_whole_text_would() {
        let text = "one two three four five {\r\n  six seven\n} eight nine\n\n\tten (\n eleven\n) twelve\nlast one of these lines";
        let length = text.chars().count();
        let place = |of: &str| text.replace("\r\n", "\n").find(of).unwrap();
        let source = Document::from_text(text);
        let length = length.min(source.len_chars());
        let all: [(Range<usize>, SharedString); 2] =
            [(place("{")..place("}") + 1, "{...}".into()), (place("(")..place(")") + 1, "(..)".into())];
        let above = [0, place("two"), place("seven"), place("ten"), place("last one")];
        let gaps = [(above[1], 2), (above[3], 1), (above[4], 5)];
        for (width, folds, above, gaps) in [
            (12, &all[..0], &above[..0], &gaps[..0]),
            (0, &all[..], &above[..0], &gaps[..]),
            (0, &all[..0], &above[..], &gaps[..0]),
            (0, &all[..], &above[..], &gaps[..0]),
            (12, &all[..], &above[..], &gaps[..]),
        ] {
            let below = gaps.len();
            let beside = Beside { above, gaps, below, ..Beside::default() };
            let before = Projection::build(Arc::new(source.clone()), width, folds, Some(0), beside);
            for (start, end) in (0..=length).flat_map(|start| [0, 1, 3, 9, 40].map(|n| (start, (start + n).min(length)))) {
                if folds.iter().any(|(fold, _)| fold.end > start && fold.start < end) {
                    continue;
                }
                for new in ["", "x", "\n", " a longer piece of text", "b c\n  d e f g h i j k l m n\n"] {
                    let mut source = source.clone();
                    source.replace(start, end, new);
                    let source = Arc::new(source);
                    let move_by = new.len() as isize - (end - start) as isize;
                    let by = |at: usize, from: usize| if from >= end { at.strict_add_signed(move_by) } else { at };
                    let folds: Vec<_> =
                        folds.iter().map(|(fold, text)| (by(fold.start, fold.start)..by(fold.end, fold.start), text.clone())).collect();
                    let stays = |at: usize| at < start || at >= end;
                    let above: Vec<_> = above.iter().filter(|at| stays(**at)).map(|&at| by(at, at)).collect();
                    let gaps: Vec<_> = gaps.iter().filter(|(at, _)| stays(*at)).map(|&(at, rows)| (by(at, at), rows)).collect();
                    let beside = Beside { above: &above, gaps: &gaps, below, ..Beside::default() };
                    let whole = Projection::build(source.clone(), width, &folds, Some(0), beside);
                    let part = before.edited(&source, start, end, new, Some(0), beside);
                    assert_eq!(part.doc.contents(), whole.doc.contents(), "{width} {start}..{end} {new:?}");
                    assert_eq!(part.folds.0, whole.folds.0, "{width} {start}..{end} {new:?}");
                    assert_eq!(part.wraps.0, whole.wraps.0, "{width} {start}..{end} {new:?}");
                }
            }
        }
    }

    #[gpui::test]
    fn very_long_lines_are_wrapped(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let limit = |characters| jolt_ui::advanced_settings::load([(FORCE_SOFT_WRAPS_OVER.id, characters)]);
        limit("500");
        let document = |length: usize| Arc::new(Document::from_text(&format!("short\n{}\n", "x".repeat(length))));
        let (editor, mut cx) = cx.add_window_view(|window, cx| Editor::new(document(500), window, cx));
        let state = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            editor.read_with(cx, |editor, cx| (editor.soft_wraps(), editor.wraps_by_force(cx)))
        };
        assert_eq!(state(&mut cx), (false, false));
        // One character more.
        let add = |cx: &mut gpui::VisualTestContext| editor.update(cx, |editor, cx| editor.replace_differences(&[(6..6, "y".into())], cx));
        add(&mut cx);
        assert_eq!(state(&mut cx), (true, true));
        // Without the notification, which doesn't come back.
        editor.update(&mut cx, Editor::forget_forced_wraps);
        add(&mut cx);
        assert_eq!(state(&mut cx), (true, false));

        // Once unwrapped, the lines stay so, whatever comes.
        let (editor, mut cx) = cx.add_window_view(|window, cx| Editor::new(document(501), window, cx));
        editor.update_in(&mut cx, |editor, window, cx| {
            assert!(editor.soft_wraps());
            editor.toggle_soft_wraps(false, window, cx);
            editor.replace_differences(&[(6..6, "y".into())], cx);
            editor.wrap_by_name(cx);
            assert!(!editor.soft_wraps());
        });
        // Another limit shows when the text changes next.
        let (editor, mut cx) = cx.add_window_view(|window, cx| Editor::new(document(400), window, cx));
        limit("399");
        editor.update(&mut cx, |editor, cx| {
            assert!(!editor.soft_wraps());
            editor.replace_differences(&[(6..6, "y".into())], cx);
            assert!(editor.soft_wraps());
        });
        jolt_ui::advanced_settings::load([]);
    }

    #[gpui::test(iterations = 40)]
    fn edits_of_long_lines_wrap_only_what_changes(mut random: rand::rngs::StdRng) {
        use rand::Rng as _;
        const LETTERS: [&str; 14] = ["a", "b", "c", "word", " ", "  ", "\t", ",", "(", ")", ".", "-", "日", "\n"];
        let write = |random: &mut rand::rngs::StdRng, count: usize, kinds: usize| -> String {
            (0..count).map(|_| LETTERS[random.random_range(0..kinds)]).collect()
        };
        let blanks = " ".repeat(random.random_range(0..6));
        let kinds = random.random_range(1..LETTERS.len());
        let mut source = Document::from_text(&format!("first\n{blanks}{}\nlast", write(&mut random, 300, kinds)));
        let width = random.random_range(3..40);
        let indent = [None, Some(0), Some(8)][random.random_range(0..3)];
        let mut hints: Vec<Hint> = (0..random.random_range(0..9)).map(|_| (random.random_range(0..200), 2.5)).collect();
        hints.sort_by_key(|hint| hint.0);
        // Folds of a few characters each, apart from each other.
        let mut folds: Vec<(Range<usize>, SharedString)> = Vec::new();
        for _ in 0..random.random_range(0..12) {
            let start = folds.last().map_or(8, |(last, _)| last.end + 1) + random.random_range(0..30);
            let end = start + random.random_range(1..30);
            let text = ["...", "{...}", "/.../", "a b"][random.random_range(0..4)];
            if end < source.len_chars() - 6 {
                folds.push((start..end, text.into()));
            }
        }
        let beside = Beside { hints: &hints, ..Beside::default() };
        let mut last = Projection::build(Arc::new(source.clone()), width, &folds, indent, beside);
        for _ in 0..60 {
            let start = random.random_range(0..=source.len_chars());
            let end = (start + [0, 0, 1, 2, 30][random.random_range(0..5)]).min(source.len_chars());
            let kinds = if random.random_bool(0.1) { LETTERS.len() } else { LETTERS.len() - 1 };
            let count = [0, 1, 1, 1, 20][random.random_range(0..5)];
            let new = write(&mut random, count, kinds);
            let length = new.chars().count();
            source.replace(start, end, &new);
            hints.retain(|hint| !(start < hint.0 && hint.0 < end));
            for hint in hints.iter_mut().filter(|hint| hint.0 >= end && hint.0 > start) {
                hint.0 = hint.0 + length - (end - start);
            }
            let before = folds.len();
            folds.retain(|(fold, _)| fold.end < start || end < fold.start);
            for (fold, _) in folds.iter_mut().filter(|(fold, _)| fold.start > end) {
                *fold = fold.start + length - (end - start)..fold.end + length - (end - start);
            }
            let beside = Beside { hints: &hints, ..Beside::default() };
            let now = Arc::new(source.clone());
            let build = || Projection::build(now.clone(), width, &folds, indent, beside);
            let whole = build();
            last = if folds.len() == before { last.edited(&now, start, end, &new, indent, beside) } else { build() };
            assert_eq!(last.doc.contents(), whole.doc.contents(), "{width} {start}..{end} {new:?}");
            assert_eq!(last.wraps.0, whole.wraps.0, "{width} {start}..{end} {new:?}");
        }
    }

    #[test]
    fn empty_rows_are_above_their_lines() {
        let above = [0, 6, 8, 11];
        let p = Projection::build(
            Arc::new(Document::from_text("ab\ncd (\nx\ny)\nlast")),
            0,
            &[(6..12, "...".into())],
            None,
            Beside { above: &above, ..Beside::default() },
        );
        assert_eq!(p.doc.contents(), "\nab\n\ncd ...\nlast");
        let lines: Vec<_> = (0..5).map(|row| p.line_shown(row).map(|(line, ..)| line)).collect();
        assert_eq!(lines, [None, Some(0), None, Some(1), Some(4)]);
        assert_eq!(p.visual(Position { line: 1, column: 0 }), Position { line: 3, column: 0 });
        assert_eq!(p.logical(Position { line: 2, column: 0 }), Position { line: 1, column: 0 });
        assert_eq!(above.map(|at| p.row_above(at)), [Some(0), Some(2), None, None]);
        assert_eq!((p.next_row(1, true), p.next_row(3, true), p.next_row(1, false)), (None, Some(1), Some(3)));
        assert_eq!((p.next_row(3, false), p.next_row(4, false)), (Some(4), None));
        assert!(!p.wraps_at(Position { line: 1, column: 0 }) && p.wrap_signs(0..99).next().is_none());
    }

    #[test]
    fn gaps_are_beside_their_lines() {
        let source = Arc::new(Document::from_text("ab\ncd efg\nx\nlast"));
        let gaps = [(0, 1), (3, 2), (3, 1), (10, 0)];
        let p = Projection::build(source.clone(), 5, &[], None, Beside { gaps: &gaps, below: 3, ..Beside::default() });
        assert_eq!(p.doc.contents(), "\nab\n\n\n\ncd ⤦\n⤥efg\nx\nlast\n\n\n");
        let lines: Vec<_> = (0..12).map(|row| p.line_shown(row).map(|(line, ..)| line)).collect();
        let [ab, cd, x, last] = [0, 1, 2, 3].map(Some);
        assert_eq!(lines, [None, ab, None, None, None, cd, cd, x, last, None, None, None]);
        assert_eq!([0, 1, 2, 4, 7, 9, 11].map(|row| p.text_row(row)), [1, 1, 5, 5, 7, 8, 8]);
        assert_eq!([1, 5, 8].map(|row| p.next_row(row, true)), [None, Some(1), Some(7)]);
        assert_eq!([1, 5, 8].map(|row| p.next_row(row, false)), [Some(5), Some(6), None]);
        assert_eq!(p.gap_rows(&gaps), [Some(0..1), Some(2..4), Some(4..5), Some(7..7)]);
        assert_eq!(p.rows_below(), 9..12);
        // Wrapped rows count, empty ones don't.
        assert_eq!(p.text_rows_above([0, 1, 1, 3].into_iter()), [0, 1, 1, 4]);
        // The end of the text is in its last line, and what is below it belongs there.
        let end = Position { line: 3, column: 4 };
        assert_eq!((p.visual(end), p.logical(Position { line: 11, column: 0 })), (Position { line: 8, column: 4 }, end));
        assert_eq!(p.source_range(0..p.doc.len_chars()), 0..source.len_chars());
        // Those of folded lines don't show.
        let folded = Projection::build(source, 0, &[(1..9, "...".into())], None, Beside { gaps: &gaps, ..Beside::default() });
        assert_eq!(folded.doc.contents(), "\na...\nx\nlast");
        assert_eq!(folded.gap_rows(&gaps), [Some(0..1), None, None, Some(2..2)]);
    }
}
