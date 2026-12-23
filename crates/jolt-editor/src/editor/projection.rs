// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/SoftWrapEngine.java
// - platform/editor-ui-api/src/com/intellij/openapi/editor/LineWrapPositionStrategy.java
// - platform/code-style-api/src/com/intellij/openapi/editor/DefaultLineWrapPositionStrategy.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/softwrap/CompositeSoftWrapPainter.java
// - platform/foldings/src/com/intellij/codeInsight/folding/impl/CollapseSelectionHandler.java

use super::*;
use std::ops::Range;

const PLACEHOLDER: &str = "...";
/// The columns that wrapped rows are indented by, after the one with their sign: a line's own indentation and more, or
/// none (`SoftWrapEngine.myRelativeIndent`).
pub(super) type Indent = Option<usize>;

// CompositeSoftWrapPainter.SYMBOLS, first pair. Each sign occupies one editor cell, the second beside the text.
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
    folds: Vec<(Range<usize>, bool)>,
    cache: std::cell::RefCell<Option<Rc<Projection>>>,
    /// What the last edit made out of date, for `rewrap`.
    before_edit: Option<Rc<Projection>>,
}

impl Layout {
    pub fn reveal(&mut self, offset: usize) {
        for (r, collapsed) in &mut self.folds {
            if *collapsed && r.start < offset && offset < r.end {
                *collapsed = false;
                self.cache.get_mut().take();
            }
        }
    }
    pub fn across(&self, offset: usize, right: bool) -> Option<usize> {
        self.folds.iter().find_map(|(r, collapsed)| {
            if !collapsed {
                return None;
            }
            if right { (r.start == offset).then_some(r.end) } else { (r.end == offset).then_some(r.start) }
        })
    }
    /// The width of something in the lines changed.
    pub fn forget(&mut self) {
        self.cache.get_mut().take();
    }
    pub fn edit(&mut self, start: usize, end: usize, inserted: &str) {
        self.before_edit = self.cache.get_mut().take();
        if self.folds.is_empty() {
            return;
        }
        let length = inserted.chars().count();
        self.folds.retain_mut(|(r, _)| {
            if r.start >= end {
                r.start = r.start - end + start + length;
                r.end = r.end - end + start + length;
            } else if r.end > start {
                if r.start > start || r.end < end || r.start == start && r.end == end {
                    return false;
                }
                r.end = r.end - end + start + length;
            }
            true
        });
    }
}

impl Layout {
    /// After an edit that replaced `start..end` by `inserted` characters: wraps the lines it changed only, unless
    /// something is folded.
    pub fn rewrap(&mut self, source: &Arc<Document>, start: usize, end: usize, inserted: usize, indent: Indent, hints: &[Hint]) {
        let Some(before) = self.before_edit.take().filter(|before| before.width > 0 && before.folds.0.is_empty()) else { return };
        *self.cache.get_mut() = Some(Rc::new(before.rewrapped(source, start, end, inserted, indent, hints)));
    }
}

// A sparse map of substitutions. Boundaries next to a virtual line feed have
// the same document offset. A click inside a placeholder goes to the nearer end.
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
        if i < d.end { if i - d.start < d.end - i { s.start } else { s.end } } else { s.end + (i - d.end) }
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
    width: usize,
    folds: Map,
    wraps: Map,
}

/// Something before a character that takes room but is no text: where it is, and how many columns wide.
pub(super) type Hint = (usize, usize);

/// Where lines are wrapped, and how many columns the rows after are indented by.
fn wrap_offsets(doc: &Document, lines: Range<usize>, width: usize, folds: &Map, indent: Indent, hints: &[Hint]) -> Vec<(usize, usize)> {
    let mut breaks = Vec::new();
    if width == 0 {
        return breaks;
    }
    for line in lines {
        let base = doc.char_index(line, 0);
        let hints = &hints[hints.partition_point(|hint| hint.0 < base)..];
        let hints = &hints[..hints.partition_point(|hint| hint.0 <= base + doc.line_len(line))];
        // `skipFittingLines`: even one of tabs only fits.
        if doc.line_len(line) * TAB_SIZE + hints.iter().map(|hint| hint.1).sum::<usize>() <= width {
            continue;
        }
        let row: Vec<_> = doc.line(line).chars().collect();
        let hint_before = |column: usize| hints.iter().filter(|hint| hint.0 == base + column).map(|hint| hint.1).sum::<usize>();
        let mut first = 0;
        let mut row_indent = None;
        while first < row.len() {
            let mut x = row_indent.map_or(0, |indent| indent + 1);
            let mut limit = first;
            for (i, &c) in row.iter().enumerate().skip(first) {
                x += hint_before(i) + if c == '\t' { TAB_SIZE - x % TAB_SIZE } else { 1 };
                if x > width {
                    break;
                }
                if x < width || i + 1 == row.len() {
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
                    let own = row[..own].iter().fold(0, |x, &c| x + if c == '\t' { TAB_SIZE - x % TAB_SIZE } else { 1 });
                    indent.map_or(0, |more| own + more)
                });
                breaks.push((base + at, indent))
            }
            first = at;
        }
    }
    breaks
}

/// How many lines `doc` has when wrapped at `width` columns.
pub(super) fn wrapped_lines(doc: &Document, width: usize, indent: Indent) -> usize {
    doc.line_count() + wrap_offsets(doc, 0..doc.line_count(), width, &Map::default(), indent, &[]).len()
}

impl Projection {
    fn build(source: Arc<Document>, width: usize, regions: &[(Range<usize>, bool)], indent: Indent, hints: &[Hint]) -> Self {
        let mut folds = Map::default();
        let mut wraps = Map::default();
        let folded = folds.replace(&source, regions.iter().filter(|r| r.1).map(|r| (r.0.clone(), PLACEHOLDER.to_owned())));
        let doc = folded.as_ref().unwrap_or(&source);
        let hints: Vec<_> = hints.iter().map(|&(at, columns)| (folds.forward(at), columns)).collect();
        let breaks = wrap_offsets(doc, 0..doc.line_count(), width, &folds, indent, &hints);
        let doc = wraps
            .replace(doc, breaks.into_iter().map(|(at, indent)| (at..at, wrap_text(indent))))
            .or(folded)
            .map(Arc::new)
            .unwrap_or_else(|| source.clone());
        Self { doc, source, width, folds, wraps }
    }
    fn rewrapped(&self, source: &Arc<Document>, start: usize, end: usize, inserted: usize, indent: Indent, hints: &[Hint]) -> Self {
        let (first, _) = source.position_of(start);
        let (last, _) = source.position_of(start + inserted);
        let (from, to) = (source.char_index(first, 0), source.char_index(last, source.line_len(last)));
        let before_to = to + (end - start) - inserted;
        let (shown_from, shown_to) = (self.wraps.forward(from), self.wraps.forward(before_to));

        let mut wraps = Map(self.wraps.0[..self.wraps.0.partition_point(|(at, _)| at.start < from)].to_vec());
        let mut text = String::new();
        let (mut done, mut length) = (from, shown_from);
        for (at, indent) in wrap_offsets(source, first..last + 1, self.width, &Map::default(), indent, hints) {
            let sign = wrap_text(indent);
            text.push_str(&source.text(done, at));
            text.push_str(&sign);
            let shown = length + at - done;
            length = shown + sign.chars().count();
            done = at;
            wraps.0.push((at..at, shown..length));
        }
        text.push_str(&source.text(done, to));
        length += to - done;
        let after = &self.wraps.0[self.wraps.0.partition_point(|(at, _)| at.start <= before_to)..];
        wraps.0.extend(after.iter().map(|(at, shown)| {
            let (at, start) = (at.start - before_to + to, shown.start - shown_to + length);
            (at..at, start..start + shown.len())
        }));
        let mut doc = (*self.doc).clone();
        doc.replace(shown_from, shown_to, &text);
        Self { doc: Arc::new(doc), source: source.clone(), width: self.width, folds: Map::default(), wraps }
    }
    pub fn visual(&self, p: Position) -> Position {
        let i = self.source.char_index(p.line, p.column);
        let (line, column) = self.doc.position_of(self.wraps.forward(self.folds.forward(i)));
        Position { line, column }
    }
    /// Whether a row starts at `p` in the middle of a line.
    pub fn wraps_at(&self, p: Position) -> bool {
        let at = self.folds.forward(self.source.char_index(p.line, p.column));
        self.wraps.0.binary_search_by_key(&at, |(wrap, _)| wrap.start).is_ok()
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
    pub fn logical(&self, p: Position) -> Position {
        let i = self.doc.char_index(p.line, p.column);
        let (line, column) = self.source.position_of(self.folds.backward(self.wraps.backward(i)));
        Position { line, column }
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
    /// The signs of the wraps in the characters `r`, in order.
    pub fn wrap_signs(&self, r: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
        let first = self.wraps.0.partition_point(|(_, shown)| shown.end <= r.start);
        self.wraps.0[first..].iter().map(|(_, shown)| shown.clone()).take_while(move |shown| shown.start < r.end)
    }
    pub fn number(&self, line: usize) -> Option<usize> {
        let p = self.logical(Position { line, column: 0 });
        (p.column == 0).then_some(p.line)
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
    pub fn can_fold_selection(&self) -> bool {
        self.has_selection() || self.layout.folds.iter().any(|(r, _)| r.start <= self.caret_offset() && self.caret_offset() <= r.end)
    }
    pub(super) fn projection(&self, cx: &App) -> Option<Rc<Projection>> {
        if self.column_mode || (!self.layout.soft && !self.layout.folds.iter().any(|r| r.1)) {
            return None;
        }
        let width = if self.layout.soft {
            let space = self.metrics(cx).space_width;
            let bar = if self.excerpt.is_some() { scrollbar::THICKNESS } else { error_stripe::width(cx) };
            let area = self.view_width() - px(self.gutter(cx).width) - bar;
            (f32::from(area) / space).floor() as usize
        } else {
            0
        };
        let mut cache = self.layout.cache.borrow_mut();
        if cache.as_ref().is_none_or(|p| p.width != width) {
            let hints = if width > 0 { self.hint_columns(cx) } else { Vec::new() };
            *cache = Some(Rc::new(Projection::build(self.document.clone(), width, &self.layout.folds, wrap_indent(cx), &hints)));
        }
        cache.clone()
    }
    pub(super) fn view_action(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        match id {
            "EditorToggleUseSoftWraps" => {
                self.set_soft_wraps(!self.layout.soft, cx);
            }
            "CollapseSelection" => {
                let (a, mut b) = self.selected_chars();
                if a < b && self.document.text(b - 1, b) == "\n" {
                    b -= 1;
                    if a < b && self.document.text(b - 1, b) == "\r" {
                        b -= 1
                    }
                }
                let folds = &mut self.layout.folds;
                if let Some(i) = folds.iter().position(|(r, _)| if a == b { r.start <= a && a <= r.end } else { *r == (a..b) }) {
                    folds.remove(i);
                } else if a < b {
                    if folds.iter().any(|(r, _)| r.start < b && a < r.end) {
                        self.information_hint("Selection overlaps an existing fold", cx);
                        return true;
                    }
                    folds.push((a..b, true));
                    folds.sort_by_key(|r| r.0.start);
                    self.anchor = None;
                    self.caret = self.position_of(a);
                }
            }
            "ExpandRegion" | "CollapseRegion" | "ExpandAllRegions" | "CollapseAllRegions" | "ExpandCollapseToggleAction" => {
                let offset = self.caret_offset();
                for (r, collapsed) in &mut self.layout.folds {
                    if id.contains("All") || r.start <= offset && offset <= r.end {
                        *collapsed = if id == "ExpandCollapseToggleAction" { !*collapsed } else { id.starts_with("Collapse") };
                        if *collapsed && r.contains(&offset) {
                            let (line, column) = self.document.position_of(r.start);
                            self.caret = Position { line, column };
                        }
                    }
                }
            }
            _ => return false,
        }
        self.layout.cache.get_mut().take();
        self.scroll_at_once();
        self.scroll_to_caret(cx);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_ranges_as_shown() {
        let source = Arc::new(Document::from_text("abcdefghij"));
        let p = Projection::build(source, 7, &[(2..7, true)], None, &[]);
        let shown = |r| p.shown_ranges(r).into_iter().map(|r| p.doc.text(r.start, r.end)).collect::<Vec<_>>();
        assert_eq!(p.doc.contents(), "ab⤦\n⤥...hij");
        assert_eq!(shown(0..10), ["ab", "hij"]);
        assert_eq!(shown(1..8), ["b", "h"]);
        assert_eq!(shown(3..6), Vec::<String>::new());
        assert_eq!(shown(8..9), ["i"]);
    }

    #[test]
    fn wrapped_rows_start_at_the_text() {
        let wrapped = |text: &str, indent| Projection::build(Arc::new(Document::from_text(text)), 12, &[], indent, &[]).doc.contents();
        assert_eq!(wrapped("  one two three four", Some(0)), "  one two ⤦\n  ⤥three ⤦\n  ⤥four");
        assert_eq!(wrapped("  one two three", Some(2)), "  one two ⤦\n    ⤥three");
        assert_eq!(wrapped("  one two three", None), "  one two ⤦\n⤥three");
        assert_eq!(wrapped("\tone three\n", Some(0)), "\tone ⤦\n    ⤥three\n");
        // What is no text takes room too, in the row of the character after it.
        let hints = [(6, 4)];
        let hinted = Projection::build(Arc::new(Document::from_text("  one two three")), 12, &[], None, &hints);
        assert_eq!(hinted.doc.contents(), "  one ⤦\n⤥two ⤦\n⤥three");
        // A line wrapped in its indentation has none to keep.
        assert_eq!(wrapped("            ab", Some(0)), "           ⤦\n⤥ ab");
        // An indentation wider than the view still leaves room for a character.
        assert_eq!(wrapped("        ab cdef", Some(10)).matches('\n').count(), 4);
    }

    #[test]
    fn edits_wrap_their_lines_as_the_whole_text_would_be() {
        let text = "one two three four five\r\n  six seven eight nine\n\n\tten eleven twelve\nlast one of these lines";
        let length = text.chars().count();
        for (start, end) in (0..length).flat_map(|start| [0, 1, 9, 40].map(|n| (start, (start + n).min(length)))) {
            for new in ["", "x", " a longer piece of text", "\n", "b c\n  d e f g h i j k l m n\n"] {
                let mut source = Document::from_text(text);
                let before = Projection::build(Arc::new(source.clone()), 12, &[], Some(0), &[]);
                source.replace(start, end, new);
                let source = Arc::new(source);
                let whole = Projection::build(source.clone(), 12, &[], Some(0), &[]);
                let part = before.rewrapped(&source, start, end, new.chars().count(), Some(0), &[]);
                assert_eq!(part.doc.contents(), whole.doc.contents(), "{start}..{end} {new:?}");
                assert_eq!(part.wraps.0, whole.wraps.0, "{start}..{end} {new:?}");
            }
        }
    }

    #[test]
    fn wraps_keep_source_offsets() {
        let doc = Arc::new(Document::from_text("😀abc def ghi\r\nx"));
        let p = Projection::build(doc.clone(), 7, &[], None, &[]);
        assert_eq!(p.doc.line(0), "😀abc ⤦");
        assert_eq!(p.number(1), None);
        for i in 0..doc.len_chars() {
            let (line, column) = doc.position_of(i);
            if column <= doc.line_len(line) {
                let a = Position { line, column };
                assert_eq!(p.logical(p.visual(a)), a)
            }
        }
    }
    #[test]
    fn multiline_placeholder_and_rebase() {
        let mut layout = Layout::default();
        layout.folds.push((1..5, true));
        layout.edit(0, 0, "😀");
        let p = Projection::build(Arc::new(Document::from_text("😀ab\ncd!\nf")), 0, &layout.folds, None, &[]);
        assert_eq!(p.doc.line(0), "😀a...!");
        assert_eq!(p.number(1), Some(2));
        assert_eq!(p.logical(Position { line: 0, column: 5 }), Position { line: 1, column: 2 });
    }
}
