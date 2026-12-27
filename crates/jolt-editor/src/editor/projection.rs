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

/// The columns that wrapped rows are indented by, after the one with their sign: a line's own indentation and more, or
/// none (`SoftWrapEngine.myRelativeIndent`).
pub(super) type Indent = Option<usize>;

/// The room for a row, in columns; none where lines aren't wrapped.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Room {
    width: f32,
    /// The signs at a wrapped row's end and at the start of the next (`updateSignWidths`), which another font than the text's may have.
    signs: [f32; 2],
    /// A column's width.
    space: f32,
}

impl Room {
    /// The room in a view `width` wide.
    pub fn new(width: f32, metrics: &EditorMetrics, font: &Font, size: Pixels, cx: &App) -> Self {
        let sign = |sign: &str| match f32::from(jolt_ui::text_metrics::java_string_width(sign, font, size, cx)) {
            0. => 1.,
            width => width / metrics.space_width,
        };
        Self { width: (width / metrics.space_width).max(1.), signs: [sign("⤦"), sign("⤥")], space: metrics.space_width }
    }
    /// How many columns a wrapped row's text is from the left, at a whole pixel: after the sign and the indentation, `more` of
    /// which isn't the line's own (`SoftWrapEngine.createSoftWrap`, `indentInPixels`).
    fn text_start(self, indent: usize, more: Indent) -> f32 {
        let more = more.unwrap_or(0).min(indent);
        let sign = (self.signs[1] * self.space).round();
        let own = (sign + (indent - more) as f32 * self.space).trunc();
        (own + more as f32 * self.space).trunc() / self.space
    }
    fn wraps(self) -> bool {
        self.width > 0.
    }
}

#[cfg(test)]
impl From<usize> for Room {
    fn from(columns: usize) -> Self {
        Self { width: columns as f32, signs: [1.; 2], space: 1. }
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

#[derive(Default)]
pub(super) struct Layout {
    pub soft: bool,
    /// Whether `soft` was chosen for this editor, whatever the settings say.
    pub soft_chosen: bool,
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
    /// Where `i` ends up, before what is put in there.
    fn before(&self, i: usize) -> usize {
        match self.0.partition_point(|(s, _)| s.start < i).checked_sub(1).map(|n| &self.0[n]) {
            Some((s, d)) if i >= s.end => d.end + (i - s.end),
            Some((_, d)) => d.start,
            None => i,
        }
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
}

/// Something before a character that takes room but is no text: where it is, and how many columns wide.
pub(super) type Hint = (usize, usize);

/// What is shown beside the text.
#[derive(Clone, Copy, Default)]
pub(super) struct Beside<'a> {
    pub hints: &'a [Hint],
    /// Places in the lines that have an empty row above.
    pub above: &'a [usize],
}

/// What is put in for an empty row above a line; the signs of a wrap are longer.
const EMPTY_ROW: &str = "\n";

fn is_empty_row(shown: &Range<usize>) -> bool {
    shown.len() == EMPTY_ROW.len()
}

impl Beside<'_> {
    /// Its places in the text with folds, without those in folded text.
    fn folded(&self, folds: &Map) -> (Vec<Hint>, Vec<usize>) {
        let shows = |at: usize| folds.backward(folds.forward(at)) == at;
        (
            self.hints.iter().filter(|(at, _)| shows(*at)).map(|&(at, columns)| (folds.forward(at), columns)).collect(),
            self.above.iter().filter(|at| shows(**at)).map(|&at| folds.forward(at)).collect(),
        )
    }
}

/// What is put into the lines, and where.
fn put_in(
    doc: &Document,
    lines: Range<usize>,
    room: Room,
    folds: &Map,
    indent: Indent,
    (hints, above): (&[Hint], &[usize]),
) -> Vec<(usize, String)> {
    let first = doc.char_index(lines.start, 0);
    let last = doc.char_index(lines.end - 1, doc.line_len(lines.end - 1));
    let above = above.iter().filter(|at| (first..=last).contains(*at));
    let mut rows: Vec<_> = above.map(|&at| (doc.char_index(doc.position_of(at).0, 0), EMPTY_ROW.to_owned())).collect();
    rows.extend(wrap_offsets(doc, lines, room, folds, indent, hints).into_iter().map(|(at, indent)| (at, wrap_text(indent))));
    rows.sort_by_key(|(at, _)| *at);
    rows.dedup_by_key(|(at, _)| *at);
    rows
}

/// Where lines are wrapped, and how many columns the rows after are indented by.
fn wrap_offsets(doc: &Document, lines: Range<usize>, room: Room, folds: &Map, indent: Indent, hints: &[Hint]) -> Vec<(usize, usize)> {
    let mut breaks = Vec::new();
    if !room.wraps() {
        return breaks;
    }
    let sign_before = room.signs[0];
    let tab = doc.tab_size();
    for line in lines {
        let base = doc.char_index(line, 0);
        let hints = &hints[hints.partition_point(|hint| hint.0 < base)..];
        let hints = &hints[..hints.partition_point(|hint| hint.0 <= base + doc.line_len(line))];
        // `skipFittingLines`: even one of tabs only fits.
        if doc.line_len(line) * tab + hints.iter().map(|hint| hint.1).sum::<usize>() <= room.width as usize {
            continue;
        }
        let row: Vec<_> = doc.line(line).chars().collect();
        let hint_before = |column: usize| hints.iter().filter(|hint| hint.0 == base + column).map(|hint| hint.1).sum::<usize>();
        let mut first = 0;
        let mut row_indent = None;
        while first < row.len() {
            let mut x = row_indent.map_or(0., |columns| room.text_start(columns, indent));
            let mut limit = first;
            for (i, &c) in row.iter().enumerate().skip(first) {
                x += hint_before(i) as f32 + if c == '\t' { tab as f32 - x % tab as f32 } else { 1. };
                if x > room.width {
                    break;
                }
                if x + sign_before <= room.width || i + 1 == row.len() {
                    limit = i + 1
                }
            }
            if limit == row.len() {
                break;
            }
            limit = limit.max(first + 1);
            if limit >= row.len() {
                break;
            }
            // SoftWrapEngine.findWrapPosition, then the default language-independent rules.
            let basic = |c: char| matches!(c, ' ' | '\t' | '\u{2f00}'..='\u{ffff}');
            let mut at = if basic(row[limit]) {
                limit
            } else {
                (first..limit)
                    .rev()
                    .take(BASIC_LOOK_BACK_LENGTH)
                    .find(|&i| basic(row[i]))
                    .map(|i| i + 1)
                    .or_else(|| {
                        (first + 1..=limit)
                            .rev()
                            .find(|&i| matches!(row[i - 1], ' ' | '\t' | ',' | ';' | ')') || matches!(row[i], '(' | '.'))
                    })
                    .unwrap_or(limit)
            };
            let n = folds.0.partition_point(|(_, d)| d.end <= base + at);
            if let Some((_, d)) = folds.0.get(n)
                && d.start < base + at
            {
                at = if d.start > base + first { d.start - base } else { d.end - base };
            }
            if at < row.len() {
                let indent = *row_indent.get_or_insert_with(|| {
                    let own = row.iter().position(|c| !matches!(c, ' ' | '\t')).filter(|start| *start < at).unwrap_or(0);
                    let own = row[..own].iter().fold(0, |x, &c| crate::line_actions::advance(x, c, tab));
                    indent.map_or(0, |more| own + more)
                });
                breaks.push((base + at, indent))
            }
            first = at;
        }
    }
    breaks
}

/// How many lines `doc` has when wrapped for `room`.
pub(super) fn wrapped_lines(doc: &Document, room: Room, indent: Indent) -> usize {
    doc.line_count() + wrap_offsets(doc, 0..doc.line_count(), room, &Map::default(), indent, &[]).len()
}

impl Projection {
    fn build(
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
        let (hints, above) = beside.folded(&folds);
        let rows = put_in(&folded, 0..folded.line_count(), room, &folds, indent, (&hints, &above));
        let doc = wraps.replace(&folded, rows.into_iter().map(|(at, text)| (at..at, text)));
        let doc = doc.map_or_else(|| folded.clone(), Arc::new);
        Self { doc, source, room, indent, folds, folded, wraps }
    }
    /// After an edit apart from what is folded.
    fn edited(&self, source: &Arc<Document>, start: usize, end: usize, inserted: &str, indent: Indent, beside: Beside) -> Self {
        let length = inserted.chars().count();
        let (folds, folded) = self.refolded(source, start, end, inserted);
        let (hints, above) = beside.folded(&folds);
        let (start, end) = (self.folds.forward(start), self.folds.forward(end));

        let (first, _) = folded.position_of(start);
        let (last, _) = folded.position_of(start + length);
        let (from, to) = (folded.char_index(first, 0), folded.char_index(last, folded.line_len(last)));
        let before_to = to + (end - start) - length;
        let (shown_from, shown_to) = (self.wraps.before(from), self.wraps.forward(before_to));

        let mut wraps = Map(self.wraps.0[..self.wraps.0.partition_point(|(at, _)| at.start < from)].to_vec());
        let mut text = String::new();
        let (mut done, mut length) = (from, shown_from);
        for (at, put) in put_in(&folded, first..last + 1, self.room, &folds, indent, (&hints, &above)) {
            text.push_str(&folded.text(done, at));
            text.push_str(&put);
            let shown = length + at - done;
            length = shown + put.chars().count();
            done = at;
            wraps.0.push((at..at, shown..length));
        }
        text.push_str(&folded.text(done, to));
        length += to - done;
        let after = &self.wraps.0[self.wraps.0.partition_point(|(at, _)| at.start <= before_to)..];
        wraps.0.extend(after.iter().map(|(at, shown)| {
            let (at, start) = (at.start - before_to + to, shown.start - shown_to + length);
            (at..at, start..start + shown.len())
        }));
        let mut doc = (*self.doc).clone();
        doc.replace(shown_from, shown_to, &text);
        Self { doc: Arc::new(doc), source: source.clone(), room: self.room, indent, folds, folded, wraps }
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
    /// Whether a row is an empty one above a line.
    pub fn is_empty_row(&self, row: usize) -> bool {
        let start = self.doc.char_index(row, 0);
        self.wraps.0.binary_search_by_key(&start, |(_, shown)| shown.start).is_ok_and(|n| is_empty_row(&self.wraps.0[n].1))
    }
    /// The row itself, or the one under an empty one above a line.
    pub fn text_row(&self, row: usize) -> usize {
        row + usize::from(self.is_empty_row(row))
    }
    /// `getNumberOfSoftWrapsBefore`.
    fn wraps_before(&self, offset: usize) -> usize {
        let at = self.folds.forward(offset);
        let before = &self.wraps.0[..self.wraps.0.partition_point(|(wrap, _)| wrap.start < at)];
        before.iter().filter(|(_, shown)| !is_empty_row(shown)).count()
    }
    /// The next row of text up or down.
    pub fn next_row(&self, row: usize, up: bool) -> Option<usize> {
        if up {
            let above = row.checked_sub(1)?;
            above.checked_sub(usize::from(self.is_empty_row(above)))
        } else {
            (row + 1 < self.doc.line_count()).then(|| self.text_row(row + 1))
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
    /// The empty row above the line of a place in the text, if it has one and the place isn't in folded text.
    pub fn row_above(&self, offset: usize) -> Option<usize> {
        let at = self.folds.forward(offset);
        let start = self.folded.char_index(self.folded.position_of(at).0, 0);
        let n = self.wraps.0.binary_search_by_key(&start, |(at, _)| at.start).ok()?;
        let shown = &self.wraps.0[n].1;
        (is_empty_row(shown) && self.folds.backward(at) == offset).then(|| self.doc.position_of(shown.start).0)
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
        let next = self.folds.0.partition_point(|(fold, _)| fold.start <= offset);
        next > 0 && offset < self.folds.0[next - 1].0.end
    }
    pub fn logical(&self, p: Position) -> Position {
        let i = self.doc.char_index(p.line, p.column);
        let (line, column) = self.source.position_of(self.folds.backward(self.wraps.backward(i)));
        let past = p.column.saturating_sub(self.doc.line_len(p.line));
        let past = if past > 0 && !self.row_end(p.line).1 { past } else { 0 };
        Position { line, column: column.saturating_add(past) }
    }
    /// The source characters shown in the characters `r`.
    pub fn source_range(&self, r: Range<usize>) -> Range<usize> {
        let back = |i| self.folds.backward(self.wraps.backward(i));
        back(r.start)..back(r.end)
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
        (shown.start < start).then(|| (column, self.room.text_start(column - 1, self.indent) * self.room.space))
    }
    /// The signs of the wraps in the characters `r`, in order.
    pub fn wrap_signs(&self, r: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
        let first = self.wraps.0.partition_point(|(_, shown)| shown.end <= r.start);
        let signs = self.wraps.0[first..].iter().map(|(_, shown)| shown.clone()).filter(|shown| !is_empty_row(shown));
        signs.take_while(move |shown| shown.start < r.end)
    }
    /// The line whose text a row shows, and whether the row starts and whether it ends in the middle of it (`VisualLinesIterator`);
    /// none for an empty row above a line.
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

    fn wrap(&mut self, soft: bool, cx: &mut Context<Self>) {
        if self.layout.soft != soft {
            self.layout.soft = soft;
            self.scroll.x = px(0.);
            cx.notify();
        }
    }
    pub(super) fn projection(&self, cx: &App) -> Option<Rc<Projection>> {
        if self.column_mode || (!self.layout.soft && !self.layout.folds.any_collapsed() && !self.has_lens_rows()) {
            return None;
        }
        let room = if self.layout.soft {
            let bar = self.bar_width(cx);
            let area = self.view_width() - px(self.gutter(cx).width) - bar;
            // `DefaultVisibleAreaWidthProvider`: centered text wraps at the right margin.
            let has_margin = self.document.right_margin() > 0 && self.is_distraction_free(cx);
            let area = if has_margin { area.min(px(self.centered_width(cx))) } else { area };
            let (font, size) = self.font(cx);
            Room::new(f32::from(area), &self.metrics(cx), &font, size, cx)
        } else {
            Room::default()
        };
        let mut cache = self.layout.cache.borrow_mut();
        if cache.as_ref().is_none_or(|p| p.room != room) {
            let hints = if room.wraps() { self.hint_columns(cx) } else { Vec::new() };
            let folded: Vec<_> = self.layout.folds.outermost().map(|region| (region.range.clone(), region.placeholder.clone())).collect();
            let above = self.lens_places();
            let beside = Beside { hints: &hints, above: &above };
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
            TopRow { room: view.room, offset, wraps: view.wraps_before(offset) }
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
        assert_eq!(p.doc.contents(), "ab⤦\n⤥...hij");
        assert_eq!(shown(0..10), ["ab", "hij"]);
        assert_eq!(shown(1..8), ["b", "h"]);
        assert_eq!(shown(3..6), Vec::<String>::new());
        assert_eq!(shown(8..9), ["i"]);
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
        let hints = [(6, 4)];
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
        assert_eq!(wrapped(Room { width: 4.9, signs: [1.; 2], space: 1. }), "lon⤦\n⤥ger");
        assert_eq!(wrapped(Room { width: 4.9, signs: [0.9; 2], space: 1. }), "long⤦\n⤥er");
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
        for (width, folds, above) in [
            (12, &all[..0], &above[..0]),
            (0, &all[..], &above[..0]),
            (0, &all[..0], &above[..]),
            (0, &all[..], &above[..]),
            (12, &all[..], &above[..]),
        ] {
            let before = Projection::build(Arc::new(source.clone()), width, folds, Some(0), Beside { hints: &[], above });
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
                    let above = above.iter().filter(|at| **at < start || **at >= end).map(|&at| by(at, at));
                    let above: Vec<_> = above.collect();
                    let beside = Beside { hints: &[], above: &above };
                    let whole = Projection::build(source.clone(), width, &folds, Some(0), beside);
                    let part = before.edited(&source, start, end, new, Some(0), beside);
                    assert_eq!(part.doc.contents(), whole.doc.contents(), "{width} {start}..{end} {new:?}");
                    assert_eq!(part.folds.0, whole.folds.0, "{width} {start}..{end} {new:?}");
                    assert_eq!(part.wraps.0, whole.wraps.0, "{width} {start}..{end} {new:?}");
                }
            }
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
            Beside { hints: &[], above: &above },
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
}
