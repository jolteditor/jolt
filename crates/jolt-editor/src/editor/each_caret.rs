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

use super::caret_state::{Caret, merge};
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

/// What a caret keeps from one action to the next, for as long as it is where the first left it.
#[derive(Clone, Copy, Default)]
pub(super) struct CaretMemory {
    /// What up and down moves keep to (`myDesiredX`).
    desired_x: Option<caret_moves::DesiredX>,
    /// How often it was cloned, less than 0 upwards (`CloneCaretActionHandler.LEVEL`).
    level: i32,
    /// Where it is shown in the space beside a wrap.
    beside_wrap: Option<Position>,
    /// How many columns it is into the tab at its place.
    in_tab: usize,
    /// The columns of the first caret, and of its selection's ends, for lines that are shorter.
    cloned: Option<(usize, Option<(usize, usize)>)>,
}

/// The actions between which Clone Caret goes on, or takes its clones back (`OUR_ACTIONS`).
fn keeps_clones(id: &str) -> bool {
    let selecting = id.strip_suffix("WithSelection");
    id.starts_with("EditorCloneCaret") || selecting.is_some_and(|id| MOVES[..10].contains(&id))
}

/// `CaretImpl.clone`: a caret on the next or the previous line.
fn cloned(
    doc: &Document,
    own: CaretState,
    memory: CaretMemory,
    down: bool,
    freedom: caret_moves::Freedom,
) -> Option<(CaretState, CaretMemory)> {
    let count = doc.line_count();
    // By the columns that tabs take: also how far it is into one.
    let place = |line: usize, column: usize| match if down { Some(line + 1) } else { line.checked_sub(1) } {
        None => (Position::default(), 0),
        Some(line) if line >= count => (Position { line: count - 1, column: doc.line_len(count - 1) }, 0),
        Some(line) => {
            let after = crate::column::position(doc, line, column);
            if crate::column::logical(doc, after) == column {
                return (after, 0);
            }
            let at = Position { column: after.column - 1, ..after };
            (at, column - crate::column::logical(doc, at))
        }
    };
    let clamped = |at: Position| Position { column: at.column.min(doc.line_len(at.line)), ..at };
    let line = own.caret.line;
    if if down { line + 1 >= count } else { line == 0 } {
        return None;
    }
    let column_of = |at: Position| crate::column::logical(doc, at);
    let (column, selected) = memory.cloned.unwrap_or((column_of(own.caret) + memory.in_tab, None));
    let (start, end) = own.selection();
    let selected = selected.or(own.selects().then_some((column_of(start), column_of(end))));
    let (to, mut in_tab) = place(line, column);
    let mut to = CaretState::at(if freedom.past_end { to } else { clamped(to) });
    if let Some((first, last)) = selected {
        // `leanToNextLogicalPosition`: the right one of the two takes in the tab it is in, with the caret if that is there.
        let edge = |line: usize, column: usize, other: usize| {
            let (at, in_tab) = place(line, column);
            let leans = column > other && in_tab > 0;
            (clamped(Position { column: at.column + usize::from(leans), ..at }), leans)
        };
        let ((from, from_leans), (until, until_leans)) = (edge(start.line, first, last), edge(end.line, last, first));
        let leaned = if own.lead == end { from_leans.then_some(from) } else { until_leans.then_some(until) };
        if leaned.is_some() {
            in_tab = 0;
        }
        to = CaretState::selecting((from, until), leaned.unwrap_or(to.caret));
        // Between the ends, as in a tab above, the first one stays.
        to = if to.is_inside() { to.restored() } else { to.staying_as(own) };
    }
    Some((
        to,
        CaretMemory {
            desired_x: memory.desired_x.or(Some(caret_moves::DesiredX::Of(own.caret))),
            level: memory.level,
            beside_wrap: None,
            in_tab: if freedom.inside_tabs { in_tab } else { 0 },
            cloned: Some((column, selected)),
        },
    ))
}

impl Editor {
    /// Moves every caret, if `base` is a move. The view follows the primary one.
    pub(super) fn move_each_caret(&mut self, base: &str, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.secondary.is_empty() || !(MOVES.contains(&base) || action.id.ends_with("WithSelection") && SELECTING_MOVES.contains(&base))
        {
            return false;
        }
        if action.id == "EditorLineEnd" {
            self.indent_blank_lines(cx);
        }
        let carets = self.carets();
        let mut memories: Vec<_> = carets.iter().map(|caret| self.memory_of(caret.pair())).collect();
        self.secondary.clear();
        self.for_each_caret = true;
        let mut moved = Vec::new();
        for (index, (state, memory)) in carets.iter().copied().zip(&mut memories).enumerate() {
            let last = index + 1 == carets.len();
            let mut step = |this: &mut Self| {
                this.put_own_caret(state);
                this.beside_wrap = memory.beside_wrap.map(|shown| (state.caret, shown));
                this.in_tab = Some((state.caret, memory.in_tab)).filter(|(_, columns)| *columns > 0);
                this.desired_x = memory.desired_x;
                this.perform_action(action, window, cx);
            };
            if last {
                step(self)
            } else {
                self.without_scrolling(step)
            }
            moved.push(self.own_caret());
            *memory = CaretMemory {
                desired_x: self.desired_x,
                level: memory.level,
                beside_wrap: self.own_beside_wrap(),
                in_tab: self.in_tab(),
                cloned: None,
            };
        }
        self.for_each_caret = false;
        self.beside_wrap = None;
        self.caret_memory = moved.iter().map(|caret| caret.pair()).zip(memories).collect();
        let primary = moved.len() - 1;
        let (moved, primary) = merge(moved, primary);
        self.put_carets(moved, primary);
        let shown = self.shown_beside_wrap((self.anchor.unwrap_or(self.caret), self.caret));
        self.beside_wrap = shown.map(|shown| (self.caret, shown));
        let in_tab = self.columns_into_tab((self.anchor.unwrap_or(self.caret), self.caret));
        self.set_in_tab(in_tab);
        cx.notify();
        true
    }

    fn memory_of(&self, caret: Caret) -> CaretMemory {
        let known = self.caret_memory.iter().find(|(known, _)| *known == caret).map(|(_, memory)| *memory).unwrap_or_default();
        // The primary one's column is always known.
        if caret.1 == self.caret {
            CaretMemory { desired_x: self.desired_x, beside_wrap: self.own_beside_wrap(), in_tab: self.in_tab(), ..known }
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

    /// How far into a tab another caret was put.
    pub(super) fn columns_into_tab(&self, caret: Caret) -> usize {
        self.caret_memory.iter().find(|(known, _)| *known == caret).map_or(0, |(_, memory)| memory.in_tab)
    }

    /// An action starts, or the text changes: after some, Clone Caret begins anew.
    pub(super) fn forget_clones(&mut self, id: &str) {
        if !keeps_clones(id) {
            self.caret_memory.iter_mut().for_each(|(_, memory)| (memory.level, memory.cloned) = (0, None));
        }
        // The text changed.
        if id.is_empty() {
            self.caret_memory.iter_mut().for_each(|(_, memory)| memory.in_tab = 0);
        }
    }

    /// `CloneCaretActionHandler`: clones the carets cloned last, or in the other direction takes them back.
    pub(super) fn clone_carets(&mut self, down: bool, cx: &mut Context<Self>) {
        self.column_mode = false;
        let freedom = self.freedom(cx);
        let known = |caret: CaretState| (caret, CaretMemory { beside_wrap: None, ..self.memory_of(caret.pair()) });
        let mut carets: Vec<_> = self.carets().into_iter().map(known).collect();
        let level = carets.iter().map(|(_, memory)| memory.level).max_by_key(|level| level.abs()).unwrap_or(0);
        if level > 0 && !down || level < 0 && down {
            carets.retain(|(_, memory)| memory.level != level);
        } else {
            let last: Vec<_> = carets.iter().filter(|(_, memory)| memory.level == level).copied().collect();
            for (caret, memory) in last {
                let mut next = cloned(&self.document, caret, memory, down, freedom);
                // Lines without anything to select in those columns are left out.
                while let Some((clone, memory)) = next
                    && caret.selects()
                    && !clone.selects()
                {
                    next = cloned(&self.document, clone, memory, down, freedom);
                }
                let Some((clone, mut memory)) = next else { continue };
                if carets.len() >= MAX_CARET_COUNT {
                    self.max_carets_hint(cx);
                    break;
                }
                memory.level = level + if down { 1 } else { -1 };
                if !carets.iter().any(|(caret, _)| caret.overlaps(clone)) {
                    carets.push((clone, memory));
                }
            }
        }
        let Some((_, memory)) = carets.last() else { return };
        self.desired_x = memory.desired_x;
        let in_tab = memory.in_tab;
        self.put_carets(carets.iter().map(|(caret, _)| *caret).collect(), carets.len() - 1);
        self.caret_memory = carets.into_iter().map(|(caret, memory)| (caret.pair(), memory)).collect();
        self.move_caret(self.caret, cx);
        self.set_in_tab(in_tab);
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
        carets.sort_by_key(|caret| caret.caret);
        let primary = carets.iter().position(|caret| *caret == own).unwrap_or(0);
        let mut doc = (*self.document).clone();
        let (mut start, mut tail) = (usize::MAX, usize::MAX);
        let mut order: Vec<_> = (0..carets.len()).collect();
        if reverse {
            order.reverse();
        }
        for (step, index) in order.into_iter().enumerate() {
            let Some(change) = change(&doc, carets[index].caret, carets[index].span()) else {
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
                    *caret = change.after.staying_as(*caret);
                    continue;
                }
                *caret = caret.moved(|at| {
                    let offset = before.char_index(at.line, at.column);
                    if offset >= change.end && change.end > change.start || offset > change.end {
                        let (line, column) = doc.position_of(offset - change.end + change.start + added);
                        Position { line, column }
                    } else if offset >= change.start && change.end > change.start {
                        moved(&before, &change, at)
                    } else {
                        at
                    }
                });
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
        let (steps, before, caret) = (self.undo.len(), (*self.document).clone(), self.own_caret());
        self.choose_completion(None, window, cx);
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
            self.join_steps(steps, &before, changed, caret, self.own_caret());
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
        let (steps, enters) = (self.undo.len(), std::cell::Cell::new(false));
        self.change_each_caret(
            false,
            |doc, caret, _| {
                doc.parse(Some(PARSE_BUDGET));
                let done = statement_completion::complete(doc, doc.char_index(caret.line, caret.column), is_chosen, settings)?;
                enters.set(enters.get() || done.enters);
                let mut after = doc.clone();
                after.replace(done.range.start, done.range.end, &done.text);
                let (line, column) = after.position_of(done.caret);
                let caret = Position { line, column };
                Some(Replacement { start: done.range.start, end: done.range.end, text: done.text, after: CaretState::at(caret) })
            },
            |_, _, at| at,
            cx,
        );
        // `EnterAction` names what it is a part of.
        if enters.get()
            && let Some(step) = self.undo.get_mut(steps)
        {
            step.name = undoing::name_of_typing(cx);
        }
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
            "EditorDuplicate" => {
                // From the last one, so that the lines of the others are as they were.
                let (before, folds) = (self.document.clone(), self.layout.folds.clone());
                self.change_each_caret(
                    true,
                    |doc, caret, selection| {
                        let lines = folds.joined_lines(&before, (caret.line, caret.line));
                        let caret = if selection.is_none() { line_actions::at_declared_name(&before, caret, lines) } else { caret };
                        Some(line_actions::duplicate(doc, caret, selection, lines))
                    },
                    |_, _, at| at,
                    cx,
                )
            }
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
        carets.sort_by_key(|caret| caret.caret);
        // The first and the last line of each group, and its carets.
        let mut groups: Vec<((usize, usize), Vec<CaretState>)> = Vec::new();
        for caret in carets {
            let (first, last) = self.layout.folds.joined_lines(&self.document, line_actions::lines(caret.selection()));
            match groups.last_mut() {
                Some((lines, carets)) if first <= lines.1 + 1 => {
                    lines.1 = lines.1.max(last);
                    carets.push(caret);
                }
                _ => groups.push(((first, last), vec![caret])),
            }
        }
        let mut removed = 0;
        let (mut edits, mut after, mut primary) = (Vec::new(), Vec::new(), 0);
        for ((first, last), carets) in groups {
            for caret in carets {
                let change = line_actions::delete(&self.document, (first, last), self.shown_column(caret.caret, cx));
                if caret == own {
                    primary = after.len();
                }
                after.push(change.after.moved(|at| Position { line: at.line - removed, ..at }));
                edits.push((change.start..change.end, String::new()));
            }
            removed += last - first + 1;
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
        carets.sort_by_key(|caret| caret.caret);
        for caret in carets {
            let (first, last) = line_actions::lines(caret.selection());
            let end = |line| Position { line, column: self.document.line_len(line) };
            let lines = (first..=last).map(|line| CaretState::at(end(line)));
            // The last one is the primary one, or the first if the caret was at the start.
            if caret.selects() && caret.caret == caret.selection().0 { ends.extend(lines.rev()) } else { ends.extend(lines) }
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
