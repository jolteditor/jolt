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
// CompositeSoftWrapPainter.SYMBOLS, first pair. Each sign occupies one editor cell.
const BREAK: &str = "⤦\n⤥";
const BASIC_LOOK_BACK_LENGTH: usize = 10;

#[derive(Default)]
pub(super) struct Layout {
    pub soft: bool,
    folds: Vec<(Range<usize>, bool)>,
    cache: std::cell::RefCell<Option<Rc<Projection>>>,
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
    pub fn edit(&mut self, start: usize, end: usize, inserted: &str) {
        self.cache.get_mut().take();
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
    fn replace(&mut self, doc: &Document, ranges: impl Iterator<Item = Range<usize>>, text: &str) -> Option<Document> {
        let mut out = String::new();
        let (mut src, mut dst) = (0, 0);
        for r in ranges {
            out.push_str(&doc.text(src, r.start));
            dst += r.start - src;
            out.push_str(text);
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

fn wrap_offsets(doc: &Document, width: usize, folds: &Map) -> Vec<Range<usize>> {
    let mut breaks = Vec::new();
    if width == 0 {
        return breaks;
    }
    for line in 0..doc.line_count() {
        let row: Vec<_> = doc.line(line).chars().collect();
        let base = doc.char_index(line, 0);
        let mut first = 0;
        while first < row.len() {
            let mut x = usize::from(first != 0);
            let mut limit = first;
            for (i, &c) in row.iter().enumerate().skip(first) {
                x += if c == '\t' { TAB_SIZE - x % TAB_SIZE } else { 1 };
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
                breaks.push(base + at..base + at)
            }
            first = at;
        }
    }
    breaks
}

/// How many lines `doc` has when wrapped at `width` columns.
pub(super) fn wrapped_lines(doc: &Document, width: usize) -> usize {
    doc.line_count() + wrap_offsets(doc, width, &Map::default()).len()
}

impl Projection {
    fn build(source: Arc<Document>, width: usize, regions: &[(Range<usize>, bool)]) -> Self {
        let mut folds = Map::default();
        let mut wraps = Map::default();
        let folded = folds.replace(&source, regions.iter().filter(|r| r.1).map(|r| r.0.clone()), PLACEHOLDER);
        let doc = folded.as_ref().unwrap_or(&source);
        let breaks = wrap_offsets(doc, width, &folds);
        let doc = wraps.replace(doc, breaks.into_iter(), BREAK).or(folded).map(Arc::new).unwrap_or_else(|| source.clone());
        Self { doc, source, width, folds, wraps }
    }
    pub fn visual(&self, p: Position) -> Position {
        let i = self.source.char_index(p.line, p.column);
        let (line, column) = self.doc.position_of(self.wraps.forward(self.folds.forward(i)));
        Position { line, column }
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
            let bar = if self.excerpt.is_some() { scrollbar::THICKNESS } else { error_stripe::WIDTH };
            let area = self.view_width() - px(self.gutter(cx).width) - bar;
            (f32::from(area) / space).floor() as usize
        } else {
            0
        };
        let mut cache = self.layout.cache.borrow_mut();
        if cache.as_ref().is_none_or(|p| p.width != width) {
            *cache = Some(Rc::new(Projection::build(self.document.clone(), width, &self.layout.folds)));
        }
        cache.clone()
    }
    pub(super) fn view_action(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        match id {
            "EditorToggleUseSoftWraps" => {
                self.layout.soft = !self.layout.soft;
                self.scroll.x = px(0.);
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
        let p = Projection::build(source, 7, &[(2..7, true)]);
        let shown = |r| p.shown_ranges(r).into_iter().map(|r| p.doc.text(r.start, r.end)).collect::<Vec<_>>();
        assert_eq!(p.doc.contents(), "ab⤦\n⤥...hij");
        assert_eq!(shown(0..10), ["ab", "hij"]);
        assert_eq!(shown(1..8), ["b", "h"]);
        assert_eq!(shown(3..6), Vec::<String>::new());
        assert_eq!(shown(8..9), ["i"]);
    }

    #[test]
    fn wraps_keep_source_offsets() {
        let doc = Arc::new(Document::from_text("😀abc def ghi\r\nx"));
        let p = Projection::build(doc.clone(), 7, &[]);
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
        let p = Projection::build(Arc::new(Document::from_text("😀ab\ncd!\nf")), 0, &layout.folds);
        assert_eq!(p.doc.line(0), "😀a...!");
        assert_eq!(p.number(1), Some(2));
        assert_eq!(p.logical(Position { line: 0, column: 5 }), Position { line: 1, column: 2 });
    }
}
