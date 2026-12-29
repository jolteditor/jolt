// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/ex/util/EditorScrollingPositionKeeper.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java (beforeChangedUpdate, changedUpdate)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/CaretImpl.java (PositionMarker, SelectionMarker)
// - platform/core-impl/src/com/intellij/openapi/editor/impl/DocumentMutatorImpl.kt (replaceString)

//! What stays as it was when the text changes elsewhere: the carets and selections with their text, and the row of the
//! caret at its height in the view.

use super::*;
use crate::range_marker::moved;
use std::ops::Range;

/// Longer texts aren't searched for the changes in them, which takes time.
const STEP_LIMIT: usize = 100_000;

/// A row that keeps its height in the view: the caret's, or the first one when the caret is out of view.
#[derive(Clone, Copy, Debug)]
pub(super) struct KeptPosition {
    /// The first row's place; none for the caret's.
    first: Option<Position>,
    /// `myViewportShift`.
    shift: Pixels,
}

/// Where the carets, the selections and the kept row go when the text changes.
pub(super) struct Followed {
    /// The carets with what they select, the main one last.
    carets: Vec<CaretState<usize>>,
    /// The kept row's place and its height in the view.
    kept: Option<(usize, Pixels)>,
    scroll: Point<Pixels>,
}

impl Followed {
    /// With the carets where the change itself puts them.
    pub(super) fn with_carets(self, carets: Vec<CaretState<usize>>) -> Self {
        Self { carets, ..self }
    }
}

/// Where a caret and its selection are after `edits` of a text, which are in order and apart from each other.
pub(crate) fn follow_edits(document: &Document, own: CaretState<usize>, edits: &[(Range<usize>, String)]) -> CaretState<usize> {
    // From the last, so that the others' places stay as they are.
    let selected = own.span().and_then(|(start, end)| {
        edits
            .iter()
            .rev()
            .try_fold(start..end, |selected, (range, text)| moved(selected, range, text.chars().count()).filter(|range| !range.is_empty()))
    });
    let caret = follow_edit_points(document, own.caret, edits);
    match selected {
        Some(selected) if own.caret == own.selection().1 => (selected.start, selected.end).into(),
        Some(selected) if own.caret == own.selection().0 => (selected.end, selected.start).into(),
        Some(selected) => CaretState::selecting((selected.start, selected.end), caret).staying_as(own),
        None => CaretState::at(caret),
    }
}

/// Where a caret is after `edits` (`CaretPositionMarkerPolicy`): one in replaced text stays, or goes to the end of what
/// is there now; one where text is put stays before it, unless that continues white space.
fn follow_edit_points(document: &Document, offset: usize, edits: &[(Range<usize>, String)]) -> usize {
    // `CaretImpl.needToShiftWhiteSpaces`.
    let continues_white_space = |offset: usize, text: &str| {
        offset > 0
            && document.text(offset - 1, offset).chars().all(char::is_whitespace)
            && text.chars().all(|character| character.is_whitespace() && character != '\n')
    };
    edits.iter().rev().fold(offset, |offset, (range, text)| {
        let length = text.chars().count();
        if range.start < offset && offset < range.end {
            offset.min(range.start + length)
        } else if offset > range.end || (offset == range.end && (!range.is_empty() || continues_white_space(offset, text))) {
            offset + length - range.len()
        } else {
            offset
        }
    })
}

impl Editor {
    /// `EditorScrollingPositionKeeper.lineBoxTop`.
    pub(super) fn row_top(&self, place: Position, cx: &App) -> Pixels {
        self.metrics(cx).line_height_px() * self.projection(cx).map_or(place, |view| view.visual(place)).line as f32
    }

    /// `EditorScrollingPositionKeeper.savePosition`.
    pub(super) fn save_position(&self, cx: &App) -> KeptPosition {
        let line_height = self.metrics(cx).line_height_px();
        let height = self.painted.get().size.height;
        let scroll = self.scroll_target().y;
        let caret = self.row_top(self.caret, cx) - scroll;
        if caret + line_height > px(0.) && caret < height || height <= px(0.) {
            return KeptPosition { first: None, shift: caret };
        }
        let view = self.projection(cx);
        // The view may still be scrolled past a text that got shorter.
        let last = view.as_ref().map_or(self.document.line_count(), |view| view.doc.line_count()) - 1;
        let first = Position { line: ((scroll / line_height).floor().max(0.) as usize).min(last), column: 0 };
        let first = view.map_or(first, |view| view.logical(first));
        KeptPosition { first: Some(first), shift: self.row_top(first, cx) - scroll }
    }

    /// `EditorScrollingPositionKeeper.restorePosition`.
    pub(super) fn restore_position(&mut self, kept: KeptPosition, cx: &App) {
        self.scroll_at_once();
        self.scroll.y = self.row_top(kept.first.unwrap_or(self.caret), cx) - kept.shift;
        self.clamp_scroll(cx);
    }

    /// `edits`, in order and apart, without what stays the same around the differences (`DocumentMutatorImpl.replaceString`).
    pub(super) fn trimmed(&self, edits: &[(Range<usize>, String)]) -> Vec<(Range<usize>, String)> {
        let trim = |(range, text): &(Range<usize>, String)| {
            if range.is_empty() || text.is_empty() {
                return (range.clone(), text.clone());
            }
            let (same, removed, inserted) = commands::difference(&self.document.text(range.start, range.end), text);
            let start = range.start + same;
            (start..start + removed.chars().count(), inserted)
        };
        edits.iter().map(trim).filter(|(range, text)| !range.is_empty() || !text.is_empty()).collect()
    }

    /// Where the carets and the view will be after `edits`, made in order and apart from each other.
    pub(super) fn before_edits(&self, edits: &[(Range<usize>, String)], cx: &App) -> Followed {
        let place = |offset: usize| follow_edit_points(&self.document, offset, edits);
        let follow = |own: CaretState| {
            // `beforeChangedUpdate` ends sticky selection.
            let own = if self.sticky_start.is_some() { CaretState::at(own.caret) } else { own };
            follow_edits(&self.document, own.moved(|at| self.char_index(at)), edits)
        };
        let carets = self.carets().into_iter().map(follow).collect();
        let position = self.save_position(cx);
        // A change at the caret doesn't move the view, those before it do.
        let kept = position.first.map_or(self.caret_offset(), |first| self.char_index(first));
        let around = edits.iter().find(|(range, _)| match position.first {
            None => range.start <= kept && kept <= range.end,
            Some(_) => range.start < kept && kept < range.end,
        });
        let kept = match (around, position.first) {
            (None, _) => Some((place(kept), position.shift)),
            (Some((range, _)), None) => {
                let start = self.position_of(range.start);
                Some((place(range.start), self.row_top(start, cx) - self.scroll_target().y))
            }
            // An invalid marker: the view stays.
            (Some(_), Some(_)) => None,
        };
        Followed { carets, kept, scroll: self.scroll_target() }
    }

    /// [`Self::before_edits`] with a rule of its own for where a place in the text goes.
    pub(super) fn before_change(&self, place: impl Fn(usize) -> usize, cx: &App) -> Followed {
        let carets = self.carets().into_iter().map(|own| own.moved(|at| place(self.char_index(at)))).collect();
        let position = self.save_position(cx);
        let kept = position.first.map_or(self.caret_offset(), |first| self.char_index(first));
        Followed { carets, kept: Some((place(kept), position.shift)), scroll: self.scroll_target() }
    }

    /// The carets and the view go to where [`Self::before_edits`] said.
    pub(super) fn after_edits(&mut self, followed: Followed, cx: &App) {
        self.sticky_start = None;
        let carets: Vec<_> = followed.carets.iter().map(|own| own.moved(|at| self.position_of(at))).collect();
        let primary = carets.len() - 1;
        self.put_carets(carets, primary);
        self.merge_carets();
        self.keep_view(&followed, cx);
    }

    pub(super) fn keep_view(&mut self, followed: &Followed, cx: &App) {
        self.scroll_at_once();
        self.scroll = followed.scroll;
        if let Some((place, shift)) = followed.kept {
            self.scroll.y = self.row_top(self.position_of(place), cx) - shift;
        }
        self.clamp_scroll(cx);
    }

    /// [`Self::before_edits`] for undoing or redoing a step: its text can hold several changes, which are told apart.
    pub(super) fn before_step(&self, range: Range<usize>, text: &str, cx: &App) -> Followed {
        let start = range.start;
        let several = (1..=STEP_LIMIT).contains(&range.len()) && (1..=STEP_LIMIT).contains(&text.len());
        let edits = if several {
            let parts = context_actions::differences(&self.document.text(range.start, range.end), text);
            parts.into_iter().map(|(range, text)| (start + range.start..start + range.end, text)).collect()
        } else {
            self.trimmed(&[(range, text.to_owned())])
        };
        self.before_edits(&edits, cx)
    }

    /// Replaces parts of the text, in order and apart, in one step. What stays the same around a difference isn't touched, so
    /// that the carets, selections and the view stay with it.
    pub fn replace_differences(&mut self, edits: &[(Range<usize>, String)], cx: &mut Context<Self>) {
        let edits = self.trimmed(edits);
        self.make_edits(&edits, self.before_edits(&edits, cx), cx);
    }

    /// Makes edits, in order and apart, in one step, with the carets and the view going to where `followed` says.
    pub(super) fn make_edits(&mut self, edits: &[(Range<usize>, String)], followed: Followed, cx: &mut Context<Self>) {
        let (Some((first, _)), Some((last, _))) = (edits.first(), edits.last()) else { return };
        let mut text = String::new();
        let mut from = first.start;
        for (range, replacement) in edits {
            text.push_str(&self.document.text(from, range.start));
            text.push_str(replacement);
            from = range.end;
        }
        self.edit_following(first.start, last.end, &text, false, followed, cx);
    }

    pub(super) fn edit_following(
        &mut self,
        start: usize,
        end: usize,
        text: &str,
        typing: bool,
        followed: Followed,
        cx: &mut Context<Self>,
    ) {
        let was = std::mem::replace(&mut self.programmatic, true);
        self.edit(start, end, text, typing, cx);
        self.programmatic = was;
        self.after_edits(followed, cx);
        cx.notify();
    }

    /// Takes `source`'s document after `change` was made there: this is another editor of the file.
    pub fn follow_document(&mut self, source: &Entity<Self>, change: &crate::DocumentChange, cx: &mut Context<Self>) {
        self.take_document(source, change, cx);
        cx.emit(EditorEvent::DocumentFollowed);
        cx.notify();
    }

    /// Takes `source`'s document and history as [`Self::follow_document`] does, as an edit of its own: it reports the change,
    /// so its tab, the line status and its other editors follow it. For an editor of the document that isn't its tab's, like
    /// a diff's.
    pub fn adopt_document(&mut self, source: &Entity<Self>, change: crate::DocumentChange, cx: &mut Context<Self>) {
        self.take_document(source, &change, cx);
        cx.emit(EditorEvent::DocumentChanged(change));
        cx.notify();
    }

    fn take_document(&mut self, source: &Entity<Self>, change: &crate::DocumentChange, cx: &mut Context<Self>) {
        let edits = vec![(change.range.clone(), change.text.to_string())];
        // With several changes at once the first brings the text after them all.
        let known = change.range.end <= self.document.len_chars() && !Arc::ptr_eq(&self.document, &source.read(cx).document);
        let edits = if known { self.trimmed(&edits) } else { edits };
        let followed = self.before_edits(&edits, cx);
        if source.read(cx).line_status.is_none()
            && let Some(ranges) = &mut self.line_status
        {
            *ranges = Rc::new(crate::line_status::follow_edit(ranges, change.start.line, change.end.line, change.inserted_lines));
        }
        self.sync_document(source, cx);
        self.after_edits(followed, cx);
        self.range_markers.follow(change);
        self.clicked_selection = None;
        self.caret_memory.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_editor(cx: &mut gpui::TestAppContext, text: &str, test: impl FnOnce(&mut Editor, &mut Context<Editor>)) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let document = Arc::new(Document::from_text(text));
        let window = cx.add_window(|window, cx| Editor::new(document, window, cx));
        window.update(cx, |editor, _, cx| test(editor, cx)).unwrap();
    }

    #[gpui::test]
    fn carets_stay_with_the_text_around_a_difference(cx: &mut gpui::TestAppContext) {
        with_editor(cx, "a\n\tline 15 of it\nb", |editor, cx| {
            editor.select_range(14, 14, cx);
            editor.replace_differences(&[(2..17, "line 15 of it\nline 16 of it\n".into())], cx);
            assert_eq!(editor.text(), "a\nline 15 of it\nline 16 of it\nb");
            // It was before "it".
            assert_eq!(editor.caret_offset(), 27);
            editor.undo(cx);
            assert_eq!((editor.text().as_str(), editor.caret_offset()), ("a\n\tline 15 of it\nb", 14));
            editor.redo(cx);
            assert_eq!(editor.caret_offset(), 27);
        });
        with_editor(cx, "a\nb\nc\nd\n", |editor, cx| {
            editor.replace_differences(&[(2..4, String::new()), (4..4, "x\n".into()), (6..8, "y\n".into())], cx);
            assert_eq!(editor.text(), "a\nx\nc\ny\n");
            editor.undo(cx);
            assert_eq!(editor.text(), "a\nb\nc\nd\n");
            editor.redo(cx);
            assert_eq!(editor.text(), "a\nx\nc\ny\n");
        });
    }

    #[gpui::test]
    fn changed_lines_follow_edits_of_another_editor(cx: &mut gpui::TestAppContext) {
        use crate::line_status::LineStatusRange;
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        // Another editor of the file marks its changes, a preview of it doesn't.
        for is_marked in [true, false] {
            let document = Arc::new(Document::from_text("a\nb\nc\nd\ne\n"));
            let own = cx.add_window(|window, cx| Editor::new(document.clone(), window, cx));
            let other = cx.add_window(|window, cx| Editor::new(document, window, cx));
            let source = other.root(cx).unwrap();
            let changed = LineStatusRange { line1: 3, line2: 4, vcs_line1: 3, vcs_line2: 4 };
            own.update(cx, |editor, _, cx| editor.set_line_status(Some(vec![changed.into()]), cx)).unwrap();
            other.update(cx, |editor, _, cx| editor.set_line_status(is_marked.then(|| vec![changed.into()]), cx)).unwrap();
            let follow = own.root(cx).unwrap();
            cx.update(|cx| {
                let follow = follow.clone();
                cx.subscribe(&source, move |source, event, cx| {
                    if let EditorEvent::DocumentChanged(change) = event {
                        follow.update(cx, |editor, cx| editor.follow_document(&source, change, cx));
                    }
                })
                .detach();
            });
            let mut lines_after = |from, to, text: &str| {
                other.update(cx, |editor, _, cx| editor.replace_text(from, to, text, cx)).unwrap();
                cx.run_until_parked_with_frame();
                let ranges = own.update(cx, |editor, _, cx| editor.line_status(cx)).unwrap();
                ranges.iter().map(|range| (range.line1, range.line2)).collect::<Vec<_>>()
            };
            assert_eq!(lines_after(0, 0, "x\ny\n"), [(5, 6)]);
            assert_eq!(lines_after(0, 14, "\n"), [(2, 2)]);
        }
    }

    #[gpui::test]
    fn the_view_stays_with_its_rows(cx: &mut gpui::TestAppContext) {
        with_editor(cx, &"line\n".repeat(100), |editor, cx| {
            let row = editor.metrics(cx).line_height_px();
            editor.painted.set(Bounds::new(Point::default(), gpui::size(px(400.), row * 10.)));
            let top = |editor: &Editor| (editor.scroll.y / row).round() as usize;
            // The caret's row, in view.
            editor.select_range(25 * 5, 25 * 5, cx);
            editor.scroll.y = row * 20.;
            editor.replace_text(0, 0, "1\n2\n3\n", cx);
            assert_eq!((editor.caret.line, top(editor)), (28, 23));
            editor.undo(cx);
            assert_eq!((editor.caret.line, top(editor)), (25, 20));
            editor.redo(cx);
            assert_eq!((editor.caret.line, top(editor)), (28, 23));
            editor.undo(cx);
            // Changes below and at the caret leave the view.
            editor.replace_text(40 * 5, 41 * 5, "", cx);
            editor.replace_text(25 * 5, 25 * 5, "1\n2\n", cx);
            assert_eq!((editor.caret.line, top(editor)), (25, 20));
            // The first row, with the caret out of view: it is under the rows put between them.
            editor.scroll.y = row * 40.;
            editor.replace_text(30 * 5, 30 * 5, "1\n2\n", cx);
            assert_eq!((editor.caret.line, top(editor)), (25, 42));
        });
    }

    #[gpui::test]
    fn carets_and_selections_follow_edits(cx: &mut gpui::TestAppContext) {
        with_editor(cx, "one two three", |editor, cx| {
            let mut after = |from, to, edits: &[(Range<usize>, &str)]| {
                editor.select_range(from, to, cx);
                let edits: Vec<_> = edits.iter().map(|(range, text)| (range.clone(), text.to_string())).collect();
                editor.before_edits(&edits, cx).carets[0].pair()
            };
            // In what is replaced: it stays, or goes to the new text's end.
            assert_eq!(after(5, 5, &[(4..7, "2")]), (5, 5));
            assert_eq!(after(6, 6, &[(4..7, "2")]), (5, 5));
            assert_eq!(after(7, 7, &[(4..7, "2")]), (5, 5));
            // Where text is put: before it, but after white space that goes on.
            assert_eq!(after(4, 4, &[(4..4, "x")]), (4, 4));
            assert_eq!(after(4, 4, &[(4..4, "  ")]), (6, 6));
            assert_eq!(after(4, 4, &[(4..4, " \n")]), (4, 4));
            assert_eq!(after(8, 8, &[(0..0, "x"), (4..7, "")]), (6, 6));
            // A selection of a part, all or more of what changes.
            assert_eq!(after(4, 13, &[(4..7, "2")]), (4, 11));
            assert_eq!(after(5, 13, &[(4..7, "2")]), (5, 11));
            assert_eq!(after(4, 7, &[(5..6, "")]), (4, 6));
            assert_eq!(after(5, 6, &[(4..7, "2")]), (5, 5));
        });
    }
}
