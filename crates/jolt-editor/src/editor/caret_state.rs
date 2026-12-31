// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/editor-ui-api/src/com/intellij/openapi/editor/CaretState.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/CaretImpl.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/CaretModelImpl.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java (processMousePressed)

//! Carets with what they select. A caret is mostly at an end of its selection, but Select All and Extend Selection leave it
//! where it was.

use super::*;

/// A caret as most of the code has it: the end of its selection that stays, and its place. Both are the same with nothing selected.
pub(crate) type Caret = (Position, Position);

/// A caret and what it selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CaretState<P = Position> {
    /// The selection's end that stays when Shift moves the caret (`getLeadSelectionOffset`).
    pub lead: P,
    /// The other end: the caret's place, unless it is apart.
    pub end: P,
    pub caret: P,
    /// Either end may stay, as the next move or click wants it (`setUnknownDirection`).
    pub either_way: bool,
}

impl<P: Copy + Ord> From<(P, P)> for CaretState<P> {
    fn from((lead, caret): (P, P)) -> Self {
        Self { lead, end: caret, caret, either_way: false }
    }
}

impl<P: Copy + Ord> CaretState<P> {
    /// `setSelection`, which leaves the caret where it is.
    pub fn selecting((start, end): (P, P), caret: P) -> Self {
        if start == end {
            Self::at(caret)
        } else if caret == end {
            (start, end).into()
        } else {
            Self { lead: end, end: start, caret, either_way: false }
        }
    }

    /// As `setCaretsAndSelections` puts it: the start stays where the caret is at neither end.
    pub fn restored(self) -> Self {
        let (start, end) = self.selection();
        if self.caret == start || !self.selects() { self } else { Self { lead: start, end, either_way: false, ..self } }
    }

    /// The start stays if it did in `own`, which this selection was: `setSelection` leaves the end that stays when the range is
    /// the one that the marker already has.
    pub fn staying_as(self, own: CaretState<impl Copy + Ord>) -> Self {
        if own.selects() && own.lead == own.selection().0 { self.restored() } else { self }
    }

    /// With nothing selected.
    pub fn at(place: P) -> Self {
        (place, place).into()
    }

    /// The same selection with the caret elsewhere.
    pub fn with_caret(self, caret: P) -> Self {
        Self::selecting(self.selection(), caret)
    }

    pub fn pair(self) -> (P, P) {
        (self.lead, self.caret)
    }

    /// What it selects, start before end, or its place twice.
    pub fn selection(self) -> (P, P) {
        (self.lead.min(self.end), self.lead.max(self.end))
    }

    /// What it selects, if anything.
    pub fn span(self) -> Option<(P, P)> {
        self.selects().then(|| self.selection())
    }

    pub fn selects(self) -> bool {
        self.lead != self.end
    }

    /// Whether [`Self::pair`] says less than there is to know.
    pub fn is_apart(self) -> bool {
        self.selects() && (self.caret != self.end || self.either_way)
    }

    /// Whether the caret is between the ends of what it selects.
    pub fn is_inside(self) -> bool {
        let (start, end) = self.selection();
        start < self.caret && self.caret < end
    }

    /// The same after its places went elsewhere.
    pub fn moved<Q: Copy + Ord>(self, place: impl Fn(P) -> Q) -> CaretState<Q> {
        let (lead, end, caret) = (place(self.lead), place(self.end), place(self.caret));
        if lead == end {
            CaretState::at(caret)
        } else if caret == lead {
            // At an end of the selection the other one stays.
            CaretState { lead: end, end: lead, caret, either_way: self.either_way }
        } else {
            CaretState { lead, end, caret, either_way: self.either_way }
        }
    }

    /// `CaretImpl.overlaps`.
    pub fn overlaps(self, other: Self) -> bool {
        let ((a, b), (c, d)) = (self.selection(), other.selection());
        self.caret == other.caret || a < c && b > c || a > c && a < d || a == c && c != d && b > a
    }
}

/// `mergeOverlappingCaretsAndSelections`: those that overlap become one, with what they select together. `primary` is an index
/// in `carets`, and its place in the result, whose order stays, is given.
pub(super) fn merge(carets: Vec<CaretState>, primary: usize) -> (Vec<CaretState>, usize) {
    let mut ordered: Vec<_> = carets.into_iter().enumerate().map(|(index, caret)| (caret, index, index == primary)).collect();
    ordered.sort_by_key(|(caret, ..)| caret.caret);
    let mut merged: Vec<(CaretState, usize, bool)> = Vec::new();
    for (mut caret, mut index, mut is_primary) in ordered {
        while let Some((last, at, was_primary)) = merged.pop_if(|(last, ..)| caret.overlaps(*last)) {
            let ((a, b), (c, d)) = (last.selection(), caret.selection());
            let both = (a.min(c), b.max(d));
            let (kept, place) = if a <= caret.caret && caret.caret <= b { (last, at) } else { (caret, index) };
            index = place;
            caret = if both.0 == both.1 || kept.selection() == both { kept } else { CaretState::selecting(both, kept.caret) };
            is_primary |= was_primary;
        }
        merged.push((caret, index, is_primary));
    }
    merged.sort_by_key(|(_, index, _)| *index);
    let primary = merged.iter().position(|(.., is_primary)| *is_primary).unwrap_or(0);
    (merged.into_iter().map(|(caret, ..)| caret).collect(), primary)
}

/// `editor.mouseSelectionStateResetTimeout`.
const MOUSE_SELECTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

impl Editor {
    pub(super) fn state_of(&self, caret: Caret) -> CaretState {
        self.apart.iter().find(|state| state.pair() == caret).copied().unwrap_or_else(|| caret.into())
    }

    /// The primary caret.
    pub(super) fn own_caret(&self) -> CaretState {
        self.state_of((self.anchor.unwrap_or(self.caret), self.caret))
    }

    /// The carets but for the primary one.
    pub(super) fn other_carets(&self) -> Vec<CaretState> {
        self.secondary.iter().map(|caret| self.state_of(*caret)).collect()
    }

    /// All carets, the primary one last.
    pub(super) fn carets(&self) -> Vec<CaretState> {
        let mut carets = self.other_carets();
        carets.push(self.own_caret());
        carets
    }

    /// Where the carets go, given in the text's order, in the order they came in: the primary one last, the oldest first. Those
    /// that overlap are merged.
    pub(super) fn in_own_order(&self, placed: Vec<CaretState>) -> Vec<CaretState> {
        let before = self.carets();
        if placed.len() != before.len() {
            return placed;
        }
        let mut order: Vec<_> = (0..before.len()).collect();
        order.sort_by_key(|index| before[*index].selection());
        let mut ordered: Vec<_> = order.into_iter().zip(placed).collect();
        ordered.sort_by_key(|(index, _)| *index);
        let primary = ordered.len() - 1;
        let (mut carets, primary) = merge(ordered.into_iter().map(|(_, caret)| caret).collect(), primary);
        let own = carets.remove(primary);
        carets.push(own);
        carets
    }

    /// Sets the carets as they are, without scrolling.
    pub(super) fn put_carets<C: Into<CaretState>>(&mut self, carets: Vec<C>, primary: usize) {
        let mut carets: Vec<CaretState> = carets.into_iter().map(Into::into).collect();
        if carets.is_empty() {
            return;
        }
        let own = carets.remove(primary.min(carets.len() - 1));
        self.put_other_carets(carets);
        self.put_own_caret(own);
    }

    pub(super) fn put_own_caret(&mut self, caret: CaretState) {
        let caret = self.select_text(caret);
        self.anchor = caret.selects().then_some(caret.lead);
        self.caret = caret.caret;
        self.apart.retain(|state| state.pair() != caret.pair());
        self.apart.extend(caret.is_apart().then_some(caret));
    }

    pub(super) fn put_other_carets<C: Into<CaretState>>(&mut self, carets: Vec<C>) {
        let carets: Vec<CaretState> = carets.into_iter().map(|caret| self.select_text(caret.into())).collect();
        self.secondary = carets.iter().map(|caret| caret.pair()).collect();
        self.apart.retain(|state| !self.secondary.contains(&state.pair()));
        self.apart.extend(carets.into_iter().filter(|caret| caret.is_apart()));
    }

    /// Moves the primary caret and what it selects, and the view to it.
    pub(super) fn move_to(&mut self, caret: CaretState, cx: &mut Context<Self>) {
        self.anchor = caret.selects().then_some(caret.lead);
        self.apart.retain(|state| state.pair() != caret.pair());
        self.apart.extend(caret.is_apart().then_some(caret));
        self.move_caret(caret.caret, cx);
    }

    /// Forgets the selections of carets that moved since.
    pub(super) fn forget_apart(&mut self) {
        if !self.apart.is_empty() {
            let own = (self.anchor.unwrap_or(self.caret), self.caret);
            self.apart.retain(|state| state.pair() == own || self.secondary.contains(&state.pair()));
        }
    }

    /// `Caret.setSelection` for the primary caret, whose place and view stay.
    pub(super) fn select_around_caret(&mut self, selection: Span, cx: &mut Context<Self>) {
        self.put_own_caret(CaretState::selecting(selection, self.caret));
        self.merge_carets();
        cx.notify();
    }

    /// `selectLineAtCaret` and `setUnknownDirection`: the caret stays where it was clicked.
    pub(super) fn select_clicked_line(&mut self, spot: caret_moves::Spot, cx: &mut Context<Self>) {
        let place = spot.place;
        let line = self.line_range(place.line);
        self.without_scrolling(|this| this.set_caret(place, false, cx));
        self.put_own_caret(CaretState { either_way: true, ..CaretState::selecting(line, self.caret) });
        self.put_beside(spot);
        self.drag = Some(Granularity::Line(place.line));
        self.clicked_selection = Some((line, std::time::Instant::now()));
    }

    /// The selection's end that stays for a click with Shift at a place (`processMousePressed`).
    pub(super) fn lead_for_click(&self, place: Position) -> Position {
        // Right after clicks that selected a word or line it stays selected.
        if let Some(((start, end), at)) = self.clicked_selection
            && at.elapsed() < MOUSE_SELECTION_TIMEOUT
        {
            return if place < start { end } else { start };
        }
        let own = self.own_caret();
        if own.either_way && place > own.lead { own.selection().0 } else { own.lead }
    }

    /// `moveCaretRelatively` with Shift, after the move `from` there: a caret that was in its selection selects from the end that
    /// is on its other side now. Past the first or last row, up to `edge`, the end that stays is as it was.
    pub(super) fn select_from(&mut self, from: CaretState, edge: Option<usize>) {
        let (start, end) = from.selection();
        if edge.is_some_and(|edge| edge > 0 && self.char_index(from.lead) == edge) {
            return self.put_own_caret(from.with_caret(self.in_text(self.caret)));
        }
        let lead = if edge.is_some() || !from.is_inside() && !from.either_way {
            from.lead
        } else if self.in_text(self.caret) > from.lead {
            start
        } else {
            end
        };
        self.put_own_caret((lead, self.caret).into());
    }

    /// `mergeOverlappingCaretsAndSelections`, after a change of what they select.
    pub(super) fn merge_carets(&mut self) {
        if !self.secondary.is_empty() {
            let carets = self.carets();
            let primary = carets.len() - 1;
            let (carets, primary) = merge(carets, primary);
            self.put_carets(carets, primary);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;

    fn at(column: usize) -> Position {
        Position { line: 0, column }
    }

    fn state(start: usize, end: usize, caret: usize) -> CaretState {
        CaretState::selecting((at(start), at(end)), at(caret))
    }

    #[test]
    fn the_end_that_stays_is_the_one_away_from_the_caret() {
        assert_eq!(state(2, 6, 6).lead, at(2));
        assert_eq!(state(2, 6, 2).lead, at(6));
        // Between the ends, or outside of them, it is the last one.
        assert_eq!(state(2, 6, 4).lead, at(6));
        assert_eq!(state(2, 6, 9).lead, at(6));
        assert_eq!(state(2, 6, 4).selection(), (at(2), at(6)));
        assert!(state(2, 6, 4).is_apart() && !state(2, 6, 6).is_apart() && !state(2, 6, 2).is_apart());
        assert_eq!(state(3, 3, 5), (at(5), at(5)).into());
    }

    #[test]
    fn carets_that_overlap_become_one() {
        // The second caret is in the first one's selection, which goes on.
        let (merged, primary) = merge(vec![state(0, 10, 4), state(6, 12, 8)], 1);
        assert_eq!((merged, primary), (vec![state(0, 12, 4)], 0));
        // Those that select the same keep the first one's place.
        let (merged, _) = merge(vec![state(0, 10, 3), state(0, 10, 7)], 0);
        assert_eq!(merged, vec![state(0, 10, 3)]);
        let (merged, _) = merge(vec![state(0, 2, 1), state(4, 6, 5)], 0);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn it_follows_its_text() {
        let shifted = state(2, 6, 4).moved(|place| Position { column: place.column + 3, ..place });
        assert_eq!(shifted, state(5, 9, 7));
        // Once the caret is at an end, the other one stays.
        let squeezed = state(2, 6, 4).moved(|place| if place.column >= 4 { at(4) } else { place });
        assert_eq!((squeezed.lead, squeezed.caret), (at(2), at(4)));
        assert!(!state(2, 6, 4).moved(|_| at(1)).selects());
    }

    /// The primary caret after actions in a text with one bar, as the offsets of the end that stays, the caret and the selection.
    fn after(name: &str, text: &str, actions: &[&str], cx: &mut gpui::TestAppContext) -> (String, [usize; 4]) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the themes"));
        let mut document = Document::from_text(&text.replace('|', ""));
        document.set_language(jolt_util::machine_path::MachinePath::new(name));
        let window = cx.add_window(|window, cx| Editor::new(std::sync::Arc::new(document), window, cx));
        let caret = text.chars().position(|c| c == '|').expect("a caret");
        let actions: Vec<_> = actions.iter().map(|id| id.to_string()).collect();
        let done = window.update(cx, |editor, window, cx| {
            editor.type_at(caret, None, "", window, cx);
            let carets = editor.perform_all(&actions, window, cx);
            (editor.text(), *carets.last().unwrap())
        });
        done.unwrap()
    }

    #[gpui::test]
    fn the_primary_caret_stays_so_through_edits(cx: &mut gpui::TestAppContext) {
        let mut caret = |actions: &[&str]| after("a.txt", "one two\nth|ree\nfour", actions, cx).1[1];
        let above = "EditorCloneCaretAbove";
        assert_eq!(caret(&[above, "EditorTab"]), 4);
        assert_eq!(caret(&[above, "EditorToggleCase"]), 2);
        assert_eq!(caret(&[above, "EditorJoinLines"]), 7);
        assert_eq!(caret(&[above, "EditorSplitLine"]), 2);
        // Only the oldest stays.
        assert_eq!(caret(&[above, "EditorBackSpace", "EditorEscape"]), 8);
    }

    #[gpui::test]
    fn moves_go_on_from_a_caret_in_its_selection(cx: &mut gpui::TestAppContext) {
        let mut caret = |actions: &[&str]| after("a.txt", "one two\nth|ree two four\n  five two\nsix\n", actions, cx).1;
        assert_eq!(caret(&["$SelectAll"]), [38, 10, 0, 38]);
        assert_eq!(caret(&["$SelectAll", "EditorRight"]), [38, 38, 38, 38]);
        // With Shift from the end that is behind the caret then, but to a line's end from the one that stays.
        assert_eq!(caret(&["EditorSelectWord", "EditorRightWithSelection"]), [13, 11, 11, 13]);
        assert_eq!(caret(&["EditorSelectWord", "EditorDownWithSelection"]), [8, 25, 8, 25]);
        assert_eq!(caret(&["EditorSelectWord", "EditorLineEndWithSelection"]), [13, 22, 13, 22]);
        // The column is forgotten once something is selected.
        assert_eq!(caret(&["EditorLineEnd", "EditorDownWithSelection", "EditorDown"]), [37, 37, 37, 37]);
        assert_eq!(caret(&["EditorLineEnd", "EditorUpWithSelection", "EditorUp"])[1], 0);
        // Past the last row all stays selected.
        assert_eq!(caret(&["$SelectAll", "EditorPageDownWithSelection"]), [0, 38, 0, 38]);
        // It is as it was after shrinking back, and after an undo, which has the start stay.
        assert_eq!(caret(&["EditorSelectWord", "EditorUnSelectWord", "EditorRightWithSelection"]), [10, 11, 10, 11]);
        assert_eq!(caret(&["EditorSelectWord", "EditorDelete", "$Undo"]), [8, 10, 8, 13]);
        assert_eq!(caret(&["EditorSelectWord", "EditorToggleCase"]), [13, 10, 8, 13]);
        assert_eq!(caret(&["EditorSelectWord", "MoveLineDown"]), [24, 21, 19, 24]);
    }

    #[gpui::test]
    fn going_to_a_change_keeps_the_selection(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the themes"));
        let document = Document::from_text("one\ntwo\nthree\nfour\n");
        let window = cx.add_window(|window, cx| Editor::new(std::sync::Arc::new(document), window, cx));
        let done = window.update(cx, |editor, window, cx| {
            let place = |line, column| Position { line, column };
            editor.put_carets(vec![CaretState::selecting((place(0, 3), place(2, 5)), place(2, 5))], 0);
            editor.go_to_line_start(3, cx);
            assert_eq!((editor.caret(), editor.own_caret().selection()), (place(3, 0), (place(0, 3), place(2, 5))));
            editor.perform_all(&["EditorRight".to_owned()], window, cx);
            assert_eq!((editor.caret(), editor.selection()), (place(3, 1), None));
            editor.put_carets(vec![CaretState::selecting((place(0, 3), place(2, 5)), place(3, 0))], 0);
            editor.perform_all(&["EditorEscape".to_owned()], window, cx);
            assert_eq!((editor.caret(), editor.selection()), (place(3, 0), None));
            editor.go_to_line_start(3, cx);
            // The popup starts where the caret's line does: at the text's left, or at the fold that holds that place.
            let left = editor.line_status_anchor(cx).x;
            editor.put_carets(vec![CaretState::selecting((place(0, 3), place(2, 5)), place(2, 5))], 0);
            editor.perform_all(&["CollapseSelection".to_owned()], window, cx);
            editor.caret = place(1, 0);
            editor.line_status_anchor(cx).x - left
        });
        assert!(done.unwrap() > gpui::px(10.));
    }

    #[gpui::test]
    fn changes_leave_a_caret_apart_from_its_selection(cx: &mut gpui::TestAppContext) {
        let mut done = |text: &str, actions: &[&str]| after("a.java", text, actions, cx);
        let (text, caret) = done("|a b\nc d", &["$SelectAll", "EditorIndentSelection"]);
        assert_eq!((text.as_str(), caret), ("    a b\n    c d", [15, 4, 0, 15]));
        let (text, caret) = done("class A {\n  int a|a;\n}\n", &["EditorSelectWord", "CommentByBlockComment"]);
        assert_eq!((text.as_str(), caret), ("class A {\n  int /*aa*/;\n}\n", [22, 19, 16, 22]));
        // The last line gets a line break when it moves up.
        let (text, caret) = done("alpha\ngam|ma two", &["EditorSelectWord", "MoveLineUp"]);
        assert_eq!((text.as_str(), caret), ("gamma two\nalpha\n", [5, 3, 0, 5]));
    }
}
