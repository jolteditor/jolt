// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/CaretModelImpl.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/CaretImpl.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/AddCaretPerSelectedLineAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/CloneCaretActionHandler.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/DeleteLineAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/moveUpDown/BaseMoveHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/smartEnter/SmartEnterAction.java

//! Actions that run for one caret after the other (`EditorActionHandler.ForEachCaret`).

use super::*;
use crate::line_actions::{self, Replacement};
use crate::settings::SmartKeysSettings;
use crate::statement_completion;
use crate::statement_moving::{self, PARSE_BUDGET};

/// The caret moves that every caret makes, with and without selecting.
const MOVES: &[&str] = &[
    "EditorLeft",
    "EditorRight",
    "EditorUp",
    "EditorDown",
    "EditorPageUp",
    "EditorPageDown",
    "EditorLineStart",
    "EditorLineEnd",
    "EditorNextWord",
    "EditorPreviousWord",
    "EditorMoveToPageTop",
    "EditorMoveToPageBottom",
    "EditorSwapSelectionBoundaries",
];

/// Those that only select from every caret; without selecting, one caret is left.
const SELECTING_MOVES: &[&str] = &["EditorTextStart", "EditorTextEnd"];

/// A caret with its selection's other end before it.
type Caret = (Position, Position);

fn sorted((a, b): Caret) -> Span {
    (a.min(b), a.max(b))
}

/// `CaretImpl.overlaps`.
pub(super) fn overlap(one: Caret, other: Caret) -> bool {
    let ((a, b), (c, d)) = (sorted(one), sorted(other));
    one.1 == other.1 || a < c && b > c || a > c && a < d || a == c && c != d && b > a
}

/// `mergeOverlappingCaretsAndSelections`: those that overlap become one, with what they select together. `primary` is an index
/// in `carets`, and its place in the result, whose order stays, is given.
fn merge(carets: Vec<Caret>, primary: usize) -> (Vec<Caret>, usize) {
    let mut ordered: Vec<_> = carets.into_iter().enumerate().map(|(index, caret)| (caret, index, index == primary)).collect();
    ordered.sort_by_key(|(caret, ..)| caret.1);
    let mut merged: Vec<(Caret, usize, bool)> = Vec::new();
    for (mut caret, mut index, mut is_primary) in ordered {
        while let Some((last, at, was_primary)) = merged.pop_if(|(last, ..)| overlap(caret, *last)) {
            let ((a, b), (c, d)) = (sorted(last), sorted(caret));
            let (start, end) = (a.min(c), b.max(d));
            let (kept, place) = if a <= caret.1 && caret.1 <= b { (last, at) } else { (caret, index) };
            index = place;
            // `setSelection` leaves the caret; here it is at one of the ends.
            caret = if start == end {
                kept
            } else if kept.1 == start || kept.1 != end && kept.1 < kept.0 {
                (end, start)
            } else {
                (start, end)
            };
            is_primary |= was_primary;
        }
        merged.push((caret, index, is_primary));
    }
    merged.sort_by_key(|(_, index, _)| *index);
    let primary = merged.iter().position(|(.., is_primary)| *is_primary).unwrap_or(0);
    (merged.into_iter().map(|(caret, ..)| caret).collect(), primary)
}

/// What a caret keeps from one action to the next, for as long as it is where the first left it.
#[derive(Clone, Copy, Default)]
pub(super) struct CaretMemory {
    /// The column that up and down moves keep (`myDesiredX`).
    column: Option<usize>,
    /// How often it was cloned, less than 0 upwards (`CloneCaretActionHandler.LEVEL`).
    level: i32,
    /// Where it is shown in the space beside a wrap.
    beside_wrap: Option<Position>,
    /// The columns of the first caret, and of its selection's ends, for lines that are shorter.
    cloned: Option<(usize, Option<(usize, usize)>)>,
}

/// The actions between which Clone Caret goes on, or takes its clones back (`OUR_ACTIONS`).
fn keeps_clones(id: &str) -> bool {
    let selecting = id.strip_suffix("WithSelection");
    id.starts_with("EditorCloneCaret") || selecting.is_some_and(|id| MOVES[..10].contains(&id))
}

/// `CaretImpl.clone`: a caret on the next or the previous line.
fn cloned(doc: &Document, (anchor, caret): Caret, memory: CaretMemory, down: bool) -> Option<(Caret, CaretMemory)> {
    let count = doc.line_count();
    let place = |line: usize, column: usize| match if down { Some(line + 1) } else { line.checked_sub(1) } {
        None => Position::default(),
        Some(line) if line >= count => Position { line: count - 1, column: doc.line_len(count - 1) },
        Some(line) => Position { line, column: column.min(doc.line_len(line)) },
    };
    if if down { caret.line + 1 >= count } else { caret.line == 0 } {
        return None;
    }
    let (column, selected) = memory.cloned.unwrap_or((caret.column, None));
    let selected = selected.or((anchor != caret).then_some((anchor.column, caret.column)));
    let to = place(caret.line, column);
    let to = selected.map_or((to, to), |(first, last)| (place(anchor.line, first), place(caret.line, last)));
    Some((
        to,
        CaretMemory {
            column: memory.column.or(Some(caret.column)),
            level: memory.level,
            beside_wrap: None,
            cloned: Some((column, selected)),
        },
    ))
}

impl Editor {
    /// All carets, the primary one last.
    pub(super) fn carets(&self) -> Vec<Caret> {
        let own = (self.anchor.unwrap_or(self.caret), self.caret);
        self.secondary.iter().copied().chain([own]).collect()
    }

    /// Sets the carets as they are, without scrolling.
    pub(super) fn put_carets(&mut self, mut carets: Vec<Caret>, primary: usize) {
        if carets.is_empty() {
            return;
        }
        let (anchor, caret) = carets.remove(primary.min(carets.len() - 1));
        self.anchor = (anchor != caret).then_some(anchor);
        self.caret = caret;
        self.secondary = carets;
    }

    /// Moves every caret, if `base` is a move. The view follows the primary one.
    pub(super) fn move_each_caret(&mut self, base: &str, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.secondary.is_empty() || !(MOVES.contains(&base) || action.id.ends_with("WithSelection") && SELECTING_MOVES.contains(&base))
        {
            return false;
        }
        let carets = self.carets();
        let mut memories: Vec<_> = carets.iter().map(|caret| self.memory_of(*caret)).collect();
        self.secondary.clear();
        self.for_each_caret = true;
        let mut moved = Vec::new();
        for (index, ((anchor, caret), memory)) in carets.iter().copied().zip(&mut memories).enumerate() {
            let last = index + 1 == carets.len();
            let mut step = |this: &mut Self| {
                this.anchor = (anchor != caret).then_some(anchor);
                this.caret = caret;
                this.beside_wrap = memory.beside_wrap.map(|shown| (caret, shown));
                this.preferred_column = memory.column;
                this.perform_action(action, window, cx);
            };
            if last {
                step(self)
            } else {
                self.without_scrolling(step)
            }
            moved.push((self.anchor.unwrap_or(self.caret), self.caret));
            *memory = CaretMemory { column: self.preferred_column, level: memory.level, beside_wrap: self.own_beside_wrap(), cloned: None };
        }
        self.for_each_caret = false;
        self.beside_wrap = None;
        self.caret_memory = moved.iter().copied().zip(memories).collect();
        let primary = moved.len() - 1;
        let (moved, primary) = merge(moved, primary);
        self.put_carets(moved, primary);
        let shown = self.shown_beside_wrap((self.anchor.unwrap_or(self.caret), self.caret));
        self.beside_wrap = shown.map(|shown| (self.caret, shown));
        cx.notify();
        true
    }

    fn memory_of(&self, caret: Caret) -> CaretMemory {
        let known = self.caret_memory.iter().find(|(known, _)| *known == caret).map(|(_, memory)| *memory).unwrap_or_default();
        // The primary one's column is always known.
        if caret.1 == self.caret {
            CaretMemory { column: self.preferred_column, beside_wrap: self.own_beside_wrap(), ..known }
        } else {
            known
        }
    }

    fn own_beside_wrap(&self) -> Option<Position> {
        self.beside_wrap.filter(|(caret, _)| *caret == self.caret).map(|(_, shown)| shown)
    }

    /// Where another caret was put beside a wrap.
    pub(super) fn shown_beside_wrap(&self, caret: Caret) -> Option<Position> {
        self.caret_memory.iter().find(|(known, _)| *known == caret).and_then(|(_, memory)| memory.beside_wrap)
    }

    /// An action starts, or the text changes: after some, Clone Caret begins anew.
    pub(super) fn forget_clones(&mut self, id: &str) {
        if !keeps_clones(id) {
            self.caret_memory.iter_mut().for_each(|(_, memory)| memory.level = 0);
        }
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

    /// `CloneCaretActionHandler`: clones the carets cloned last, or in the other direction takes them back.
    pub(super) fn clone_carets(&mut self, down: bool, cx: &mut Context<Self>) {
        self.column_mode = false;
        let known = |caret| (caret, CaretMemory { beside_wrap: None, ..self.memory_of(caret) });
        let mut carets: Vec<_> = self.carets().into_iter().map(known).collect();
        let level = carets.iter().map(|(_, memory)| memory.level).max_by_key(|level| level.abs()).unwrap_or(0);
        if level > 0 && !down || level < 0 && down {
            carets.retain(|(_, memory)| memory.level != level);
        } else {
            let last: Vec<_> = carets.iter().filter(|(_, memory)| memory.level == level).copied().collect();
            for (caret, memory) in last {
                let mut next = cloned(&self.document, caret, memory, down);
                // Lines without anything to select in those columns are left out.
                while let Some((clone, memory)) = next
                    && caret.0 != caret.1
                    && clone.0 == clone.1
                {
                    next = cloned(&self.document, clone, memory, down);
                }
                let Some((clone, mut memory)) = next else { continue };
                if carets.len() >= MAX_CARET_COUNT {
                    self.max_carets_hint(cx);
                    break;
                }
                memory.level = level + if down { 1 } else { -1 };
                if !carets.iter().any(|(caret, _)| overlap(*caret, clone)) {
                    carets.push((clone, memory));
                }
            }
        }
        let Some((_, memory)) = carets.last() else { return };
        self.preferred_column = memory.column;
        self.put_carets(carets.iter().map(|(caret, _)| *caret).collect(), carets.len() - 1);
        self.caret_memory = carets;
        self.move_caret(self.caret, cx);
    }

    /// Changes made by one caret after the other, the last first if `reverse`, as one. `moved` says where a position in the text
    /// that a change replaces goes, for the other carets.
    fn change_each_caret(
        &mut self,
        reverse: bool,
        change: impl Fn(&Document, Position, Option<Span>) -> Option<Replacement>,
        moved: impl Fn(&Document, &Replacement, Position) -> Position,
        cx: &mut Context<Self>,
    ) {
        let mut carets = self.carets();
        let own = *carets.last().expect("the primary caret");
        carets.sort_by_key(|caret| caret.1);
        let primary = carets.iter().position(|caret| *caret == own).unwrap_or(0);
        let mut doc = (*self.document).clone();
        let (mut start, mut tail) = (usize::MAX, usize::MAX);
        let mut order: Vec<_> = (0..carets.len()).collect();
        if reverse {
            order.reverse();
        }
        for (step, index) in order.into_iter().enumerate() {
            let (anchor, caret) = carets[index];
            let Some(change) = change(&doc, caret, (anchor != caret).then(|| sorted((anchor, caret)))) else {
                // `movementVetoed`: none moves if the first can't.
                if step == 0 {
                    return;
                }
                continue;
            };
            let before = doc.clone();
            start = start.min(change.start);
            tail = tail.min(doc.len_chars() - change.end);
            doc.replace(change.start, change.end, &change.text);
            let added = change.text.chars().count();
            for (other, caret) in carets.iter_mut().enumerate() {
                if other == index {
                    *caret = (change.anchor.unwrap_or(change.caret), change.caret);
                    continue;
                }
                for at in [&mut caret.0, &mut caret.1] {
                    let offset = before.char_index(at.line, at.column);
                    if offset >= change.end && change.end > change.start || offset > change.end {
                        let (line, column) = doc.position_of(offset - change.end + change.start + added);
                        *at = Position { line, column };
                    } else if offset >= change.start && change.end > change.start {
                        *at = moved(&before, &change, *at);
                    }
                }
            }
        }
        if start == usize::MAX {
            return;
        }
        let (mut carets, primary) = merge(carets, primary);
        let own = carets.remove(primary);
        carets.push(own);
        let text = doc.text(start, doc.len_chars() - tail);
        if !self.replace_and_place(start..self.document.len_chars() - tail, text, carets.clone(), false, cx) {
            // Lines that are the same.
            let primary = carets.len() - 1;
            self.put_carets(carets, primary);
            self.move_caret(self.caret, cx);
        }
    }

    /// Complete Current Statement (`SmartEnterAction`), at each caret.
    pub(super) fn complete_statement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer {
            return;
        }
        self.close_completion(cx);
        self.leave_template(cx);
        self.complete_statements(false, window, cx);
    }

    /// Chooses the selected suggestion and completes its statement (`processAfterCompletion`).
    pub(super) fn choose_and_complete_statement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (steps, before, caret) = (self.undo.len(), (*self.document).clone(), (self.caret, self.anchor));
        self.choose_completion(false, window, cx);
        // What is still to be said stays so where only something after it is missing.
        let template = self.end_of_template().map(|end| (end, std::mem::take(&mut self.templates)));
        if let Some((end, _)) = &template {
            self.anchor = None;
            self.caret = self.position_of(*end);
        }
        let between = (*self.document).clone();
        self.complete_statements(true, window, cx);
        if let Some((end, templates)) = template
            && between.rope().slice(..end) == self.document.rope().slice(..end.min(self.document.len_chars()))
        {
            self.templates = templates;
            self.focus_variable(cx);
        }
        if self.secondary.is_empty() && self.undo.len() > steps + 1 {
            let (range, _) = statement_completion::difference(&before, &self.document);
            let changed = (range.start, before.len_chars() - range.end);
            self.join_steps(steps, &before, changed, caret, (self.caret, self.anchor));
        }
    }

    fn complete_statements(&mut self, is_chosen: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.document.parse(Some(PARSE_BUDGET));
        if self.embedded.is_some() || !statement_completion::is_supported(&self.document) {
            if is_chosen {
                return;
            }
            return self.perform_action(&PerformAction { id: "EditorStartNewLine".into() }, window, cx);
        }
        self.block_to_carets();
        let settings = SmartKeysSettings::get(cx);
        self.change_each_caret(
            false,
            |doc, caret, _| {
                doc.parse(Some(PARSE_BUDGET));
                let done = statement_completion::complete(doc, doc.char_index(caret.line, caret.column), is_chosen, settings)?;
                let mut after = doc.clone();
                after.replace(done.range.start, done.range.end, &done.text);
                let (line, column) = after.position_of(done.caret);
                let caret = Position { line, column };
                Some(Replacement { start: done.range.start, end: done.range.end, text: done.text, caret, anchor: None })
            },
            |_, _, at| at,
            cx,
        );
    }

    /// Move Statement and Move Element, at each caret.
    pub(super) fn move_structure(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.viewer || self.one_line {
            return;
        }
        self.block_to_carets();
        let last = std::cell::RefCell::new(None);
        match id {
            "MoveElementLeft" | "MoveElementRight" => {
                let left = id == "MoveElementLeft";
                self.change_each_caret(
                    !left,
                    |doc, caret, selection| statement_moving::element_change(doc, caret, selection, left),
                    |_, _, at| at,
                    cx,
                );
            }
            _ => {
                let down = id == "MoveStatementDown";
                self.change_each_caret(
                    down,
                    |doc, caret, selection| {
                        doc.parse(Some(PARSE_BUDGET));
                        let (replacement, places) = statement_moving::change(doc, caret, selection, down)?.into_parts();
                        *last.borrow_mut() = Some(places);
                        Some(replacement)
                    },
                    |_, _, at| last.borrow().as_ref().map_or(at, |places| places.moved(at)),
                    cx,
                );
            }
        }
    }

    /// Line actions at several carets.
    pub(super) fn change_lines_of_carets(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        if self.secondary.is_empty() || !matches!(id, "MoveLineUp" | "MoveLineDown" | "EditorDuplicate" | "EditorDeleteLine") {
            return false;
        }
        if self.viewer || self.one_line {
            return true;
        }
        match id {
            "EditorDuplicate" => self.change_each_caret(
                true,
                |doc, caret, selection| Some(line_actions::duplicate(doc, caret, selection)),
                |_, _, at| at,
                cx,
            ),
            "EditorDeleteLine" => self.delete_lines_of_carets(cx),
            _ => {
                let down = id == "MoveLineDown";
                self.change_each_caret(
                    down,
                    |doc, caret, selection| line_actions::transform(doc, caret, selection, id),
                    |before, change, at| {
                        let (first, last) = (before.position_of(change.start).0, before.position_of(change.end).0);
                        // The line that the others passed goes to their other side.
                        let line = match (down, at.line) {
                            (true, line) if line == last => first,
                            (true, line) => line + 1,
                            (false, line) if line == first => last,
                            (false, line) => line - 1,
                        };
                        Position { line, ..at }
                    },
                    cx,
                )
            }
        }
        true
    }

    /// `DeleteLineAction`: the lines of carets that touch go together, and their carets to the line after them.
    fn delete_lines_of_carets(&mut self, cx: &mut Context<Self>) {
        let mut carets = self.carets();
        let own = *carets.last().expect("the primary caret");
        carets.sort_by_key(|caret| caret.1);
        // Each group's selection, over its lines, and its carets.
        let mut groups: Vec<(Span, Vec<Caret>)> = Vec::new();
        for caret in carets {
            let (first, last) = line_actions::lines(sorted(caret));
            match groups.last_mut() {
                Some((lines, carets)) if first <= lines.1.line + 1 => {
                    lines.1.line = lines.1.line.max(last);
                    carets.push(caret);
                }
                _ => groups.push(((Position { line: first, column: 0 }, Position { line: last, column: 0 }), vec![caret])),
            }
        }
        let mut removed = 0;
        let (mut edits, mut after, mut primary) = (Vec::new(), Vec::new(), 0);
        for ((first, last), carets) in groups {
            // Past the start of its last line, which would leave it out.
            let selection = (first, Position { line: last.line, column: self.document.line_len(last.line).max(1) });
            for caret in carets {
                let change = line_actions::delete(&self.document, caret.1, Some(selection));
                if caret == own {
                    primary = after.len();
                }
                let at = Position { line: change.caret.line - removed, ..change.caret };
                after.push((at, at));
                edits.push((change.start..change.end, String::new()));
            }
            removed += last.line - first.line + 1;
        }
        edits.dedup();
        let Some((range, text)) = line_actions::merged(&self.document, &edits) else { return };
        let (mut after, primary) = merge(after, primary);
        let own = after.remove(primary);
        after.push(own);
        self.replace_and_place(range, text, after, false, cx);
    }

    /// `AddCaretPerSelectedLineAction`: a caret at the end of each line selected.
    pub(super) fn add_carets_to_line_ends(&mut self, cx: &mut Context<Self>) {
        self.block_to_carets();
        let mut ends = Vec::new();
        let mut carets = self.carets();
        carets.sort_by_key(|caret| caret.1);
        for caret in carets {
            let (first, last) = line_actions::lines(sorted(caret));
            let end = |line| Position { line, column: self.document.line_len(line) };
            let lines = (first..=last).map(|line| (end(line), end(line)));
            // The last one is the primary one, or the first if the caret was at the start.
            if caret.1 < caret.0 { ends.extend(lines.rev()) } else { ends.extend(lines) }
        }
        if ends.len() > MAX_CARET_COUNT {
            return self.max_carets_hint(cx);
        }
        let primary = ends.len() - 1;
        let (carets, primary) = merge(ends, primary);
        self.put_carets(carets, primary);
        self.move_caret(self.caret, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(column: usize) -> Position {
        Position { line: 0, column }
    }

    #[test]
    fn carets_that_overlap_become_one() {
        let merged = |carets: &[(usize, usize)], primary| {
            let (carets, primary) = merge(carets.iter().map(|(a, b)| (at(*a), at(*b))).collect(), primary);
            (carets.into_iter().map(|(a, b)| (a.column, b.column)).collect::<Vec<_>>(), primary)
        };
        assert_eq!(merged(&[(5, 5), (1, 1), (1, 1)], 0), (vec![(5, 5), (1, 1)], 0));
        assert_eq!(merged(&[(1, 4), (3, 6)], 1), (vec![(1, 6)], 0));
        assert_eq!(merged(&[(4, 1), (6, 3)], 0), (vec![(6, 1)], 0));
        // Selections that only touch stay.
        assert_eq!(merged(&[(1, 3), (3, 6)], 0), (vec![(1, 3), (3, 6)], 0));
    }
}
