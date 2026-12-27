// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/indentGuide/IndentGuides.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/IndentGuidePainter.java

//! The vertical lines along the indentation of blocks.

use super::projection::Projection;
use super::*;

/// `IndentGuideDescriptor`, its lines the text's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct IndentGuide {
    pub level: usize,
    /// The line above it, which it belongs to.
    pub opening: usize,
    pub end: usize,
}

/// `IndentGuides.buildDescriptors`, of the lines from `first` to before `last`, where those that go on end. It pushes the
/// indentation before a jump of more than one column. The nearest line that isn't indented is where to start.
pub(super) fn indent_guides(doc: &Document, first: usize, last: usize) -> Vec<IndentGuide> {
    let indent = doc.line_indents();
    let start = (0..first.min(doc.line_count())).rev().find(|&i| indent(i) == Some(0)).unwrap_or(0);
    let mut result = vec![];
    let mut stack: Vec<(usize, usize)> = vec![];
    let mut prev = None;
    for i in start..last.min(doc.line_count()) {
        let Some(current) = indent(i) else { continue };
        while let Some(&(level, opening)) = stack.last()
            && current <= level
        {
            stack.pop();
            if first < i {
                result.push(IndentGuide { level, opening, end: i });
            }
        }
        if let Some((level, line)) = prev
            && level > 0
            && current > level + 1
        {
            stack.push((level, line));
        }
        prev = Some((current, i));
    }
    result.extend(stack.into_iter().map(|(level, opening)| IndentGuide { level, opening, end: last }));
    result
}

/// How a guide shows in rows.
#[derive(Debug, PartialEq, Eq)]
struct ShownGuide {
    level: usize,
    /// The row that it starts under.
    opening: usize,
    at_caret: bool,
    /// The rows it goes along: all but those of wrapped text that starts left of it, which it doesn't cross (`drawLineAroundSoftWraps`).
    parts: Vec<std::ops::Range<usize>>,
}

/// `isHiddenByFold`: what is folded hides the start of the opening line's text and goes on past the line, or joins the line with
/// the one that ends the guide.
fn is_hidden_by_fold(view: &Projection, indent: usize, guide: IndentGuide) -> bool {
    let source = &view.source;
    if view.fold_at(source.char_index(guide.opening, indent)).is_some_and(|fold| source.position_of(fold.end).0 > guide.opening) {
        return true;
    }
    guide.end < source.line_count()
        && view
            .fold_at(source.char_index(guide.end, 0))
            .is_some_and(|fold| fold.contains(&source.char_index(guide.opening, source.line_len(guide.opening))))
}

/// The guides in the rows from `first` to before `last` of `document`, which `view` shows if anything is folded or wrapped. The
/// caret is at a place in the rows. On the sticky lines panel (`is_sticky`) the guide at the caret is one further down.
fn shown_guides(
    document: &Document,
    view: Option<&Projection>,
    caret: Position,
    first: usize,
    last: usize,
    is_sticky: bool,
) -> Vec<ShownGuide> {
    let last = last.min(document.line_count());
    if first >= last {
        return Vec::new();
    }
    let source = view.map_or(document, |view| &view.source);
    let line_at = |row: usize| view.map_or(row, |view| view.logical(Position { line: view.text_row(row), column: 0 }).line);
    let row_of = |line: usize, column: usize| view.map_or(line, |view| view.visual(Position { line, column }).line);
    let caret = view.map_or(caret, |view| view.logical(caret));
    let caret_level = source.visual_column(caret.line, caret.column);
    let below = line_at(last - 1) + 1;
    let below = if is_sticky && caret_level > 0 { below.max(caret.line + 1) } else { below };
    let guides = indent_guides(source, line_at(first), below).into_iter();
    let shown = guides.filter_map(|guide @ IndentGuide { level, opening, end }| {
        let indent = source.line(opening).chars().take_while(|c| matches!(c, ' ' | '\t')).count();
        if view.is_some_and(|view| is_hidden_by_fold(view, indent, guide)) {
            return None;
        }
        let row = row_of(opening, indent);
        let bottom = if end < below { row_of(end, 0).min(last) } else { last };
        let mut top = (row + 1).max(first);
        // `CaretGuide.isCaretGuide`.
        let at_caret = level == caret_level && (opening..end).contains(&caret.line) && (caret.line > opening || caret.column >= indent);
        let mut parts = Vec::new();
        if let Some(view) = view.filter(|_| !at_caret) {
            for row in top..bottom {
                if view.text_start(row).is_some_and(|(indent, _)| indent < level) {
                    parts.push(top..row);
                    top = row + 1;
                }
            }
        }
        parts.push(top..bottom);
        parts.retain(|part| !part.is_empty());
        (!parts.is_empty()).then_some(ShownGuide { level, opening: row, at_caret, parts })
    });
    shown.collect()
}

impl Frame {
    /// `IndentGuidePainter.paint`, for the rows from `first` to before `last`.
    pub(super) fn paint_indent_guides(
        &self,
        (first, last): (usize, usize),
        bounds: Bounds<Pixels>,
        text_area: Bounds<Pixels>,
        window: &mut Window,
        cx: &App,
    ) {
        let Some(plain) = self.scheme.color("INDENT_GUIDE").map(hsla) else { return };
        let line_top = |line: usize| bounds.origin.y + self.line_height * line as f32 - self.scroll.y;
        let text_x = text_area.origin.x - self.scroll.x;
        for guide in shown_guides(&self.document, self.projection.as_deref(), self.caret, first, last, self.sticky) {
            // `guideColor`: the pair of brackets' at the caret, the one the caret is at, or another.
            let color = if self.brace_lines.is_some_and(|(row, _)| row == guide.opening) {
                // Else the line marker's own color (`DefaultLineMarkerRenderer`).
                let marker = || {
                    let attributes = self.scheme.attributes_or_fallback("MATCHED_BRACE_ATTRIBUTES")?;
                    let color = attributes.background.or(attributes.foreground).map(hsla)?;
                    Some(jolt_ui::color_util::shift(color, if cx.theme().is_dark() { 1.5 } else { 0.7 }))
                };
                self.scheme.color("MATCHED_BRACES_INDENT_GUIDE_COLOR").map(hsla).or_else(marker).unwrap_or(plain)
            } else if guide.at_caret {
                self.scheme.color("SELECTED_INDENT_GUIDE").map_or(plain, hsla)
            } else if self.sticky {
                continue;
            } else {
                plain
            };
            // `getIndentGuideShift`: half a tab arrow's gap, which is 5 pixels at the default font size.
            let gap = (5. * f32::from(self.font_size) / DEFAULT_FONT_SIZE).round().max(1.);
            let left = text_x + px((self.metrics.space_width * guide.level as f32).trunc() - (gap / 2.).trunc());
            for part in guide.parts {
                let (top, bottom) = (line_top(part.start), line_top(part.end));
                window.paint_quad(fill(Bounds::new(point(left, top), size(px(1.), bottom - top)), color));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::projection::{Beside, Indent};
    use super::*;

    #[test]
    fn guides_follow_scopes_and_ignore_flat_alignment() {
        let doc = Document::from_text("a\n    b\n        c\n        d\n    e");
        assert_eq!(indent_guides(&doc, 0, 5), [IndentGuide { level: 4, opening: 1, end: 4 }]);
        assert_eq!(indent_guides(&doc, 3, 5), [IndentGuide { level: 4, opening: 1, end: 4 }]);
        let aligned = Document::from_text("            title\n            text");
        assert!(indent_guides(&aligned, 0, 2).is_empty());
    }

    #[test]
    fn guides_go_along_wrapped_rows_that_start_right_of_them() {
        let source = Arc::new(Document::from_text("a\n  bb bb bb bb\n    c cc cc cc cc\n    d\n  e\n"));
        let shown = |indent: Indent, caret: Position| {
            let view = Projection::build(source.clone(), 10, &[], indent, Beside::default());
            let guides = shown_guides(&view.doc, Some(&view), caret, 0, view.doc.line_count(), false);
            (view.doc.text(0, view.doc.len_chars()), guides)
        };
        let nowhere = Position { line: 0, column: 0 };
        let (text, guides) = shown(Some(0), nowhere);
        let rows: Vec<_> = text.lines().collect();
        let d = rows.iter().position(|row| row.trim() == "d").unwrap();
        // From under the opening line's first row, over its own wrapped ones.
        assert_eq!(guides, [ShownGuide { level: 2, opening: 1, at_caret: false, parts: vec![2..d + 1] }], "{text}");
        // Wrapped rows that aren't indented interrupt it, unless it is the caret's.
        let (text, guides) = shown(None, nowhere);
        let rows: Vec<_> = text.lines().collect();
        assert!(
            guides[0].parts.len() > 1 && guides[0].parts.iter().all(|part| part.clone().all(|row| rows[row].starts_with("    "))),
            "{text}"
        );
        let at = |text: &str| Position { line: text.lines().position(|row| row.trim() == "d").unwrap(), column: 2 };
        let (_, guides) = shown(None, at(&text));
        assert!(guides[0].at_caret && guides[0].parts.len() == 1, "{text}");
    }
}
