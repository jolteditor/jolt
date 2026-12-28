// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/CaretModelImpl.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/CloneCaretActionHandler.java
// - platform/lang-impl/src/com/intellij/openapi/editor/actions/SelectOccurrencesActionHandler.java
// - platform/lang-impl/src/com/intellij/openapi/editor/actions/SelectNextOccurrenceAction.java
// - platform/lang-impl/src/com/intellij/openapi/editor/actions/SelectAllOccurrencesAction.java
// - platform/platform-api/src/com/intellij/openapi/editor/EditorModificationUtil.java

use super::*;

/// One of several replacements made together.
pub(super) struct Change {
    pub range: std::ops::Range<usize>,
    pub text: String,
    /// Where in the text a caret goes, if one does.
    pub caret: Option<usize>,
    /// What it selects, from the text's start on, or before it.
    pub selects: Option<(isize, isize)>,
}

impl Editor {
    pub(super) fn ranges(&self) -> Vec<Span> {
        let mut ranges: Vec<_> = self.carets().into_iter().map(CaretState::selection).collect();
        ranges.sort_unstable();
        ranges.dedup();
        ranges
    }

    pub(super) fn multi_text(&self) -> String {
        self.ranges().into_iter().map(|(a, b)| self.document.text(self.char_index(a), self.char_index(b))).collect::<Vec<_>>().join("\n")
    }

    /// Adds a caret as the primary one.
    pub(super) fn promote(&mut self, caret: impl Into<CaretState>, cx: &mut Context<Self>) {
        let (own, caret) = (self.own_caret(), caret.into());
        self.column_mode = false;
        if own == caret {
            return;
        }
        self.secondary.push(own.pair());
        self.move_to(caret, cx);
    }

    /// Removes the caret at a place, or adds one, unless another one's selection is there. Whether it added one.
    pub(super) fn click_caret(&mut self, p: Position, cx: &mut Context<Self>) -> bool {
        if let Some(i) = self.secondary.iter().position(|&(_, caret)| caret == p) {
            self.secondary.remove(i);
        } else if self.caret == p {
            self.without_scrolling(|this| this.pop_caret(cx));
        } else if self.secondary.len() + 1 >= MAX_CARET_COUNT {
            self.max_carets_hint(cx);
        } else if !self.carets().into_iter().any(|other| CaretState::at(p).overlaps(other)) {
            self.without_scrolling(|this| this.promote((p, p), cx));
            return true;
        }
        cx.notify();
        false
    }

    pub(super) fn pop_caret(&mut self, cx: &mut Context<Self>) {
        if let Some(last) = self.other_carets().pop() {
            self.secondary.pop();
            self.move_to(last, cx);
        }
    }

    fn occurrences(&mut self, all: bool, cx: &mut Context<Self>) {
        let retry = std::mem::take(&mut self.wrap_occurrence);
        if self.selection().is_none() {
            self.whole_occurrence = true;
            // `getSelectionRange`: only a word.
            let (a, b) = self.word_at(self.caret);
            if !self.document.char_at(a.line, a.column).is_some_and(|c| a != b && char_class(c) == CharClass::Identifier) {
                return;
            }
            self.move_to(CaretState::selecting((a, b), self.caret), cx);
            if !all {
                return;
            }
        }
        let (start, end) = self.selected_chars();
        // `selectSearchResultInEditor`: each caret is as far in what it selects as this one.
        let shift = self.caret_offset().clamp(start, end) - start;
        let selecting =
            |this: &Self, (start, end): (usize, usize)| ((this.position_of(start), this.position_of(end)), this.position_of(start + shift));
        let restored = |(selection, caret)| CaretState::selecting(selection, caret).restored();
        let query = self.document.text(start, end);
        let options = SearchOptions { case_sensitive: true, whole_words: self.whole_occurrence, ..Default::default() };
        if !all {
            cx.set_global(find_next::FindNext::Occurrence(find_next::FindModel::new(query.clone(), options)));
        }
        let Some(Ok(search)) = Search::new(&query, options) else {
            return;
        };
        let mut matches = search.find_all(&self.document, MATCHES_LIMIT);
        if all && let Some(last) = matches.pop() {
            let others: Vec<_> = matches.into_iter().map(|found| restored(selecting(self, found))).collect();
            self.put_other_carets(others);
            return self.move_to(restored(selecting(self, last)), cx);
        }
        if !all {
            let from = if retry { 0 } else { end };
            let first = matches.partition_point(|&(a, _)| a < from);
            if first == matches.len() {
                self.wrap_occurrence = true;
                // SelectOccurrencesActionHandler.showHint requests HintManager.UNDER.
                let hint =
                    jolt_ui::editor_hint::EditorHint::new("Not found, try again to search from top", jolt_ui::balloon::Position::Below);
                self.show_hint(hint, end, cx);
                return;
            }
            matches = vec![matches[first]];
        }
        let existing = self.ranges();
        for (a, b) in matches {
            let span = (self.position_of(a), self.position_of(b));
            if existing.iter().any(|&(x, y)| x < span.1 && span.0 < y) {
                if retry {
                    self.wrap_occurrence = true
                }
                continue;
            }
            let (selection, caret) = selecting(self, (a, b));
            self.promote(CaretState::selecting(selection, caret), cx);
            if !all {
                break;
            }
        }
    }

    pub(super) fn many_edit(&mut self, id: &str, text: &str, cx: &mut Context<Self>) {
        let ranges = self.ranges();
        let mut asides = self.columns_past_ends();
        let parts = text.split('\n').collect::<Vec<_>>();
        let mut changes = Vec::new();
        for (i, (a, b)) in ranges.iter().copied().enumerate() {
            let (mut start, mut end) = (self.char_index(a), self.char_index(b));
            let mut insert = if parts.len() == ranges.len() { parts[i].trim_end_matches('\r').to_string() } else { text.to_string() };
            if a == b {
                // Past its line's end a caret has nothing before it, and after it the next line, which comes to where it is.
                let past = a.column.saturating_sub(self.document.line_len(a.line));
                let next = a.line + 1;
                match id {
                    "EditorBackSpace" if past > 0 => {}
                    "EditorDelete" | "$Delete" if past > 0 => {
                        if next < self.document.line_count() {
                            end = self.document.char_index(next, 0);
                            insert = " ".repeat(if self.document.line_len(next) > 0 { past } else { 0 });
                        }
                    }
                    "EditorBackSpace" if a.column == 0 && a.line > 0 => {
                        start = self.document.char_index(a.line - 1, self.document.line_len(a.line - 1))
                    }
                    "EditorBackSpace" => start = start.saturating_sub(1),
                    "EditorDelete" | "$Delete" if b.column == self.document.line_len(b.line) && b.line + 1 < self.document.line_count() => {
                        end = self.document.char_index(b.line + 1, 0)
                    }
                    "EditorDelete" | "$Delete" => end = (end + 1).min(self.document.len_chars()),
                    "EditorDeleteToWordStart" => start = self.word_start_to_delete(a, cx),
                    "EditorDeleteToWordEnd" => end = self.word_end_to_delete(b, cx),
                    _ => {}
                }
            }
            if id == "EditorTab" {
                let in_tab = match a == b {
                    true if b == self.caret => self.in_tab(),
                    true => self.columns_into_tab((a, b)),
                    false => 0,
                };
                insert = self.document.tab_text(crate::column::logical(&self.document, a) + in_tab)
            }
            if matches!(id, "EditorEnter" | "EditorStartNewLine") {
                let row = self.document.line(a.line);
                let indent: String = row.chars().take_while(|c| matches!(c, ' ' | '\t')).collect();
                if id == "EditorStartNewLine" {
                    start = self.document.char_index(a.line, self.document.line_len(a.line));
                    end = start;
                }
                insert = format!("\n{indent}");
            }
            // The spaces that go before the next line go after the caret.
            let fills = end > start && a == b && matches!(id, "EditorDelete" | "$Delete");
            let caret = Some(if fills { 0 } else { insert.chars().count() });
            changes.push(Change { range: start..end, text: insert, caret, selects: None });
        }
        self.replace_at_carets(changes, id == "type" && !text.contains('\n'), cx);
        if id == "EditorBackSpace" {
            asides.iter_mut().for_each(|columns| *columns = columns.saturating_sub(1));
            self.put_past_ends(&asides, cx);
        }
    }

    /// Applies simultaneous changes, in document order, as one undoable replacement. False if they
    /// change nothing.
    pub(super) fn replace_at_carets(&mut self, changes: Vec<Change>, typing: bool, cx: &mut Context<Self>) -> bool {
        let first = changes[0].range.start;
        let mut cursor = first;
        let mut value = String::new();
        let mut offsets = vec![];
        let mut pos = first;
        let mut parts = Vec::new();
        for Change { range: std::ops::Range { start: a, end: b }, text: s, caret, selects } in changes {
            if a < cursor {
                continue;
            }
            value.push_str(&self.document.text(cursor, a));
            value.push_str(&s);
            parts.push((a, b, s.chars().count()));
            pos += a - cursor;
            offsets.extend(caret.map(|caret| {
                let selected = |(start, end)| (pos.saturating_add_signed(start), pos.saturating_add_signed(end));
                selects.map_or(CaretState::at(pos + caret), |selects| CaretState::selecting(selected(selects), pos + caret))
            }));
            pos += s.chars().count();
            cursor = b;
        }
        let mut after = (*self.document).clone();
        after.replace(first, cursor, &value);
        let carets = offsets
            .into_iter()
            .map(|caret| {
                caret.moved(|offset| {
                    let (line, column) = after.position_of(offset.min(after.len_chars()));
                    Position { line, column }
                })
            })
            .collect::<Vec<_>>();
        let carets = self.in_own_order(carets);
        self.parts_changed = Some(parts);
        let changed = self.replace_and_place(first..cursor, value, carets, typing, cx);
        self.parts_changed = None;
        changed
    }

    /// One undoable replacement, with the carets after it, the primary one last.
    pub(super) fn replace_and_place<C: Into<CaretState>>(
        &mut self,
        range: std::ops::Range<usize>,
        value: String,
        carets: Vec<C>,
        typing: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let std::ops::Range { start: first, end: cursor } = range;
        let mut carets: Vec<CaretState> = carets.into_iter().map(Into::into).collect();
        carets.dedup();
        let primary = carets.pop().unwrap();
        if self.document.text(first, cursor) == value || self.refuses_edit(cx) {
            return false;
        }
        let goes_on = typing && self.is_still_typing(self.own_caret());
        self.edit_with_caret(first, cursor, value, false, Some(primary), cx);
        self.put_other_carets(carets);
        let mut edit = self.undo.pop().expect("changed text recorded above");
        edit.typing = typing;
        // Consecutive typing replaces the span from the first through the last caret.
        // Preserve the first edit's original selection and all intervening text for undo.
        if goes_on
            && let Some(last) = self.undo.last_mut()
            && last.extra_after == edit.extra_before
            && !last.extra_after.is_empty()
            && !edit.caret_before.selects()
            && edit.start >= last.start
            && let Some(more) = (edit.start + edit.removed.chars().count()).checked_sub(last.start + last.inserted.chars().count())
            && (more == 0 || self.overwriting)
        {
            // What is typed over goes on after what was typed before.
            last.removed.extend(edit.removed.chars().skip(edit.removed.chars().count() - more));
            last.inserted = self.document.text(last.start, edit.start + edit.inserted.chars().count());
        } else {
            self.undo.push(edit);
        }
        true
    }

    pub(super) fn multi_action(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        match id {
            "SelectNextOccurrence" | "SelectAllOccurrences" => self.occurrences(id == "SelectAllOccurrences", cx),
            "UnselectPreviousOccurrence" => self.pop_caret(cx),
            "EditorCloneCaretAbove" | "EditorCloneCaretBelow" => self.clone_carets(id == "EditorCloneCaretBelow", cx),
            _ if self.secondary.is_empty() => return false,
            // `retainOldestCaret`, with nothing selected.
            "EditorEscape" => {
                self.sticky_start = None;
                let oldest = self.secondary[0].1;
                self.secondary.clear();
                self.desired_x = None;
                self.set_caret(oldest, false, cx);
            }
            "$Copy" | "CopyAsPlainText" | "CopyAsRichText" | "$Cut" => self.copy(id, cx),
            _ if super::paste_text::pastes(id) => self.paste(id, cx),
            "$Delete"
            | "EditorDelete"
            | "EditorBackSpace"
            | "EditorDeleteToWordStart"
            | "EditorDeleteToWordEnd"
            | "EditorTab"
            | "EditorEnter"
            | "EditorStartNewLine" => self.many_edit(id, "", cx),
            "$Undo" | "$Redo" | "CompareClipboard" | "PasteMultiple" | "GotoCustomRegion" => return false,
            // The others are not the editor's.
            _ if ACTIONS.contains(&id) => {
                self.secondary.clear();
                return false;
            }
            _ => return false,
        }
        true
    }
}
