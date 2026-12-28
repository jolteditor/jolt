// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorSizeManager.java.

//! How wide the text is, which is how far it scrolls sideways: as its widest line, in view or not. Laying out every line of a
//! large file would take too long, so a line that wasn't laid out yet counts as so many of the widest letter.

use super::inlay_hints::ShownHints;
use super::projection::Projection;
use super::*;
use crate::char_widths::{CharWidths, next_tab_stop};
use std::collections::HashMap;

/// What an editor shows, whose lines have widths.
pub(super) struct Shown<'a> {
    /// The text with what is folded, wrapped and put above lines.
    pub document: &'a Arc<Document>,
    pub source: &'a Document,
    pub view: Option<&'a Projection>,
    pub hints: &'a ShownHints,
    pub metrics: &'a EditorMetrics,
    /// Whether lines are wrapped to the view's width.
    pub wraps: bool,
}

impl Shown<'_> {
    fn hint_widths(&self) -> Option<&Rc<Vec<f32>>> {
        Some(&self.hints.widths).filter(|widths| !widths.is_empty())
    }
}

/// The widths of a text's lines that were laid out (`myLineWidths`).
#[derive(Default)]
pub(super) struct LineWidths {
    /// The text, its hints and the width of a letter that they are for.
    of: Option<(std::sync::Weak<Document>, Option<std::rc::Weak<Vec<f32>>>, f32)>,
    laid_out: HashMap<usize, f32>,
    /// The widest line (`myWidthInPixels`), until another is laid out.
    widest: Option<f32>,
    /// The widest line as last painted, and whether it was so for another text, which counts until this one is painted.
    painted: (f32, bool),
}

impl LineWidths {
    fn is_for(&self, shown: &Shown) -> bool {
        self.of.as_ref().is_some_and(|(document, hints, letter)| {
            std::ptr::eq(document.as_ptr(), Arc::as_ptr(shown.document))
                && hints.as_ref().map(|hints| hints.as_ptr()) == shown.hint_widths().map(Rc::as_ptr)
                && *letter == shown.metrics.letter_width
        })
    }

    fn follow(&mut self, shown: &Shown) {
        if !self.is_for(shown) {
            let hints = shown.hint_widths().map(Rc::downgrade);
            self.of = Some((Arc::downgrade(shown.document), hints, shown.metrics.letter_width));
            self.laid_out.clear();
            self.widest = None;
            self.painted.1 = true;
        }
    }

    /// The width of a line that was laid out (`textLayoutPerformed`).
    pub fn insert(&mut self, line: usize, width: f32, shown: &Shown) {
        self.follow(shown);
        if self.laid_out.insert(line, width) != Some(width) {
            self.widest = None;
        }
    }

    /// `getTextPreferredWidth`. While the text isn't painted yet, it is at least as wide as before: the line that changed may be
    /// wider than it is taken for.
    pub fn text_width(&mut self, shown: &Shown) -> f32 {
        self.follow(shown);
        let widest = match self.widest {
            Some(widest) => widest,
            None => *self.widest.insert(widest(&self.laid_out, shown)),
        };
        if self.painted.1 { widest.max(self.painted.0) } else { widest }
    }

    /// The same once the lines in view are laid out.
    pub fn text_painted(&mut self, shown: &Shown) -> f32 {
        self.follow(shown);
        self.painted.1 = false;
        self.painted.0 = self.text_width(shown);
        self.painted.0
    }
}

/// `calculateTextPreferredWidth`.
fn widest(laid_out: &HashMap<usize, f32>, shown: &Shown) -> f32 {
    let mut widest = laid_out.values().fold(0., |a: f32, b| a.max(b.trunc()));
    // Their rows are made to fit.
    if shown.wraps {
        return widest;
    }
    let hints = shown.hints.widths_by_line(shown.source, shown.document, shown.view);
    let letter = shown.metrics.letter_width;
    let mut count = |line: usize, columns: u32, hints: f32| {
        let width = (columns as f32 * letter + hints).trunc();
        if width > widest && !laid_out.contains_key(&line) {
            widest = width;
        }
    };
    shown.document.each_line_length(|(line, columns)| count(line, columns, hints.get(&line).copied().unwrap_or_default()));
    widest
}

impl Editor {
    /// How far a place shown is from the text's left, without laying out its line (`visualPositionToXY`): after the hints before
    /// it, but not those right at it.
    pub(super) fn x_of_shown(&self, shown: Position, cx: &App) -> f32 {
        let (view, metrics, (font, size)) = (self.projection(cx), self.metrics(cx), self.font(cx));
        let document = view.as_ref().map_or(&self.document, |view| &view.doc);
        let widths = CharWidths::of(&font, size, &metrics, cx);
        let gaps = self.gaps(shown.line, cx);
        let mut gaps = gaps.iter().peekable();
        let tab_width = document.tab_size() as f32 * metrics.space_width;
        // A wrapped row's text starts at a whole pixel.
        let start = view.as_ref().and_then(|view| view.text_start(shown.line)).filter(|(column, _)| *column <= shown.column);
        let (first, mut x) = start.unwrap_or((0, 0.));
        for (column, character) in document.line(shown.line).chars().enumerate().take(shown.column).skip(first) {
            while let Some(gap) = gaps.next_if(|gap| gap.column <= column) {
                x += gap.width;
            }
            x = if character == '\t' { next_tab_stop(x, metrics.space_width, tab_width) } else { x + widths.width(character) };
        }
        x + shown.column.saturating_sub(document.line_len(shown.line)) as f32 * metrics.space_width
    }

    /// The width a field of one line asks for its text (`EditorSizeManager.getPreferredSize`), in whole pixels: with a column
    /// after it (`setAdditionalColumnsCount(1)`).
    pub(crate) fn one_line_width(&self, cx: &App) -> f32 {
        let end = Position { line: 0, column: self.document.line_len(0) };
        (self.x_of_shown(end, cx).trunc() + self.metrics(cx).space_width).trunc()
    }

    /// How wide the text is, without the columns to scroll past it.
    pub(super) fn text_width(&self, cx: &App) -> Pixels {
        px(self.with_line_widths(|widths, shown| widths.text_width(shown), cx))
    }

    /// Notes how wide a line shown is.
    pub(super) fn note_line_width(&self, line: usize, width: Pixels, cx: &App) {
        self.with_line_widths(|widths, shown| widths.insert(line, f32::from(width), shown), cx);
    }

    fn with_line_widths<R>(&self, ask: impl FnOnce(&mut LineWidths, &Shown) -> R, cx: &App) -> R {
        let view = self.projection(cx);
        let shown = Shown {
            document: view.as_ref().map_or(&self.document, |view| &view.doc),
            source: &self.document,
            view: view.as_deref(),
            hints: &self.shown_hints(cx),
            metrics: &self.metrics(cx),
            wraps: self.soft_wraps(),
        };
        ask(&mut self.line_widths.borrow_mut(), &shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_editor(cx: &mut gpui::TestAppContext, text: &str, test: impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>)) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let document = Arc::new(Document::from_text(text));
        cx.add_window(|window, cx| Editor::new(document, window, cx)).update(cx, test).unwrap();
    }

    #[gpui::test]
    fn the_longest_line_counts_out_of_view(cx: &mut gpui::TestAppContext) {
        let text = format!("{}{}\n{}", "short\n".repeat(500), "x".repeat(400), "short\n".repeat(500));
        with_editor(cx, &text, |editor, window, cx| {
            let row = px(editor.metrics(cx).line_height as f32);
            let letter = editor.metrics(cx).letter_width;
            let columns = |count: f32| px((count * letter).trunc());
            editor.painted.set(Bounds::new(Point::default(), gpui::size(px(400.), row * 10.)));
            assert_eq!(editor.text_width(cx), columns(400.));
            // Scrolled sideways at the long line, the view stays there when it goes elsewhere.
            editor.set_scroll_position(point(px(1000.), row * 495.), cx);
            editor.set_scroll_position(point(px(1000.), px(0.)), cx);
            assert_eq!(editor.scroll_position().x, px(1000.));
            // With something folded, too.
            editor.debug_folding("0 11 ...", cx);
            editor.fold_action("CollapseAllRegions", window, cx);
            assert!(editor.projection(cx).is_some());
            assert_eq!(editor.text_width(cx), columns(400.));
            editor.set_scroll_position(point(px(1000.), px(18.)), cx);
            assert_eq!(editor.scroll_position().x, px(1000.));
        });
    }

    #[gpui::test]
    fn places_are_where_the_laid_out_line_has_them(cx: &mut gpui::TestAppContext) {
        with_editor(cx, "a\tb\u{a0}\t漢字\t\u{0}é\tx", |editor, window, cx| {
            for column in 0..=editor.document.line_len(0) {
                let place = Position { line: 0, column };
                let laid_out = f32::from(editor.x_of(place, window, cx) - editor.x_of(Position { line: 0, column: 0 }, window, cx));
                assert!((editor.x_of_shown(place, cx) - laid_out).abs() < 0.01, "{column}: {} {laid_out}", editor.x_of_shown(place, cx));
            }
        });
    }

    #[gpui::test]
    fn a_shorter_text_is_narrower_once_painted(cx: &mut gpui::TestAppContext) {
        with_editor(cx, "short\n123456789", |editor, _, cx| {
            let letter = editor.metrics(cx).letter_width;
            let metrics = editor.metrics(cx);
            let hints = ShownHints::default();
            let paint = |editor: &Editor, laid_out: &[(usize, f32)]| {
                let document = editor.document.clone();
                let shown = Shown { document: &document, source: &document, view: None, hints: &hints, metrics: &metrics, wraps: false };
                let mut widths = editor.line_widths.borrow_mut();
                laid_out.iter().for_each(|(line, width)| widths.insert(*line, *width, &shown));
                (widths.text_width(&shown), widths.text_painted(&shown))
            };
            let nine = (9. * letter).trunc();
            assert_eq!(paint(editor, &[]), (nine, nine));
            // Laid out, the line is as wide as it is.
            assert_eq!(paint(editor, &[(1, 200.5)]), (200., 200.));
            assert_eq!(paint(editor, &[(1, 20.)]), ((5. * letter).trunc().max(20.), (5. * letter).trunc().max(20.)));
            assert_eq!(paint(editor, &[(1, 200.)]), (200., 200.));
            editor.replace_text(6, 15, "", cx);
            let five = (5. * letter).trunc();
            assert_eq!(editor.text_width(cx), px(200.));
            assert_eq!(editor.text_width(cx), px(200.));
            assert_eq!(paint(editor, &[]), (200., five));
            assert_eq!(paint(editor, &[]), (five, five));
        });
    }
}
