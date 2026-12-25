// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/actions/DocumentFragmentContent.java
// - platform/diff-impl/src/com/intellij/diff/actions/DocumentsSynchronizer.java
// - platform/diff-impl/src/com/intellij/diff/util/DiffLineNumberConverter.java
// - platform/core-impl/src/com/intellij/openapi/editor/impl/RangeMarkerImpl.java

//! An editor of a part of another's document: each takes the other's changes, and undoing is the other's.

use super::*;
use gpui::WeakEntity;
use std::{cell::RefCell, ops::Range, rc::Weak};

/// A range of an editor's document that follows its changes, taking in what is put at its ends
/// (`RangeMarker` with `setGreedyToLeft` and `setGreedyToRight`).
#[derive(Debug)]
pub struct RangeMarker(RefCell<Option<Range<usize>>>);

impl RangeMarker {
    /// Where it is now, in characters; none once a change has taken its text away (`isValid`).
    pub fn range(&self) -> Option<Range<usize>> {
        self.0.borrow().clone()
    }

    fn follow(&self, change: &crate::DocumentChange) {
        let moved = self.0.take().and_then(|range| crate::range_marker::apply_change_greedily(range, change));
        *self.0.borrow_mut() = moved;
    }
}

/// The line numbers of an editor of a part of a document (`LINE_NUMBER_CONVERTOR`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineNumbers {
    /// Those of the part: its first line's index in the whole.
    From(usize),
    /// None: the part is gone.
    Hidden,
}

impl LineNumbers {
    /// The number of a line of the part, from 1 (`DiffLineNumberConverter.convertImpl`).
    pub(super) fn number(self, line: usize) -> Option<usize> {
        match self {
            Self::From(first) => Some(first + line + 1),
            Self::Hidden => None,
        }
    }
}

/// The marked ranges of an editor's document, as long as someone holds them.
#[derive(Default)]
pub(super) struct RangeMarkers(Vec<Weak<RangeMarker>>);

impl RangeMarkers {
    pub(super) fn follow(&mut self, change: &crate::DocumentChange) {
        self.0.retain(|marker| {
            marker.upgrade().is_some_and(|marker| {
                marker.follow(change);
                true
            })
        });
    }
}

impl Editor {
    /// `Document.createRangeMarker`.
    pub fn mark_range(&mut self, range: Range<usize>) -> Rc<RangeMarker> {
        let marker = Rc::new(RangeMarker(RefCell::new(Some(range))));
        self.range_markers.0.push(Rc::downgrade(&marker));
        marker
    }

    /// Makes this an editor of a part of `original`'s document (`UndoManager.ORIGINAL_DOCUMENT`): Undo and Redo are the
    /// original's, and so is the question before a write-protected file is changed.
    pub fn set_original(&mut self, original: &Entity<Self>, cx: &App) {
        self.original = Some(original.downgrade());
        self.writing.access = original.read(cx).writing.access.clone();
    }

    pub(super) fn original(&self) -> Option<Entity<Self>> {
        self.original.as_ref().and_then(WeakEntity::upgrade)
    }

    pub fn set_line_numbers(&mut self, numbers: LineNumbers, cx: &mut Context<Self>) {
        if self.line_numbers.replace(numbers) != Some(numbers) {
            cx.notify();
        }
    }

    /// Whether the last change was typed, so that the next one can join it.
    pub fn last_change_was_typed(&self) -> bool {
        self.undo.last().is_some_and(|edit| edit.typing)
    }

    /// `MyDocumentsSynchronizer.onDocumentChanged1`: the text becomes the part's again, only what differs being replaced.
    pub fn show_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let shown = self.document.contents();
        if shown == text {
            return;
        }
        let (start, removed, inserted) = commands::difference(&shown, text);
        self.replace_text(start, start + removed.chars().count(), &inserted, cx);
    }

    /// `MyDocumentsSynchronizer.onDocumentChanged2`: takes a change made in an editor of a part, which starts at `start`.
    pub fn take_change_of_part(&mut self, start: usize, change: &crate::DocumentChange, typed: bool, cx: &mut Context<Self>) {
        self.replace_text_as(start + change.range.start, start + change.range.end, &change.text, typed, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_count_from_the_part_s_first_line() {
        assert_eq!(LineNumbers::From(0).number(0), Some(1));
        assert_eq!(LineNumbers::From(7).number(2), Some(10));
        assert_eq!(LineNumbers::Hidden.number(2), None);
    }

    #[gpui::test]
    fn an_editor_of_a_part_shares_its_changes(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let open = |text: &str, cx: &mut gpui::TestAppContext| {
            let document = Arc::new(Document::from_text(text));
            cx.add_window(|window, cx| Editor::new(document, window, cx))
        };
        let whole = open("one\ntwo\nthree\nfour\n", cx);
        let part = open("two\nthree", cx);
        let marker = whole.update(cx, |whole, _, _| whole.mark_range(4..13)).unwrap();
        let original = whole.root(cx).unwrap();
        part.update(cx, |part, _, cx| part.set_original(&original, cx)).unwrap();
        let change = |range: Range<usize>, text: &str| crate::DocumentChange {
            start: Position { line: 0, column: 0 },
            end: Position { line: 0, column: 0 },
            inserted_lines: 0,
            inserted: text.chars().count(),
            range,
            text: text.into(),
            parts: Default::default(),
        };
        let text = |cx: &mut gpui::TestAppContext| original.read_with(cx, |whole, _| whole.text());
        // Typed at the part's end, it joins the part.
        whole.update(cx, |whole, _, cx| whole.take_change_of_part(4, &change(9..9, "x"), true, cx)).unwrap();
        whole.update(cx, |whole, _, cx| whole.take_change_of_part(4, &change(10..10, "y"), true, cx)).unwrap();
        assert_eq!(text(cx), "one\ntwo\nthreexy\nfour\n");
        assert_eq!(marker.range(), Some(4..15));
        // Undone from the part, it goes away in one step.
        part.update(cx, |part, _, cx| part.undo(cx)).unwrap();
        assert_eq!(text(cx), "one\ntwo\nthree\nfour\n");
        assert_eq!(marker.range(), Some(4..13));
        // Text before it moves it, and replacing more than it ends it.
        whole.update(cx, |whole, _, cx| whole.replace_text(0, 0, "zero\n", cx)).unwrap();
        assert_eq!(marker.range(), Some(9..18));
        part.update(cx, |part, _, cx| part.show_text("2\nthree", cx)).unwrap();
        assert_eq!(part.update(cx, |part, _, _| part.text()).unwrap(), "2\nthree");
        whole.update(cx, |whole, _, cx| whole.replace_text(3, 20, "", cx)).unwrap();
        assert_eq!(marker.range(), None);
    }
}
