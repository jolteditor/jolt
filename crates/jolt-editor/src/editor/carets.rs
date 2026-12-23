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
    /// The other end of its selection.
    pub anchor: Option<usize>,
}

impl Editor {
    pub(super) fn ranges(&self) -> Vec<Span> {
        let mut ranges: Vec<_> = self.secondary.iter().map(|(a, b)| (*a.min(b), *a.max(b))).collect();
        ranges.push(self.selection().unwrap_or((self.caret, self.caret)));
        ranges.sort_unstable();
        ranges.dedup();
        ranges
    }

    pub(super) fn multi_text(&self) -> String {
        self.ranges().into_iter().map(|(a, b)| self.document.text(self.char_index(a), self.char_index(b))).collect::<Vec<_>>().join("\n")
    }

    pub(super) fn promote(&mut self, span: Span, cx: &mut Context<Self>) {
        self.column_mode = false;
        if self.caret == span.1 && self.anchor.unwrap_or(self.caret) == span.0 {
            return;
        }
        self.secondary.push((self.anchor.unwrap_or(self.caret), self.caret));
        self.anchor = (span.0 != span.1).then_some(span.0);
        self.move_caret(span.1, cx);
    }

    /// Removes the caret at a place, or adds one, unless another one's selection is there. Whether it added one.
    pub(super) fn click_caret(&mut self, p: Position, cx: &mut Context<Self>) -> bool {
        if let Some(i) = self.secondary.iter().position(|&(_, caret)| caret == p) {
            self.secondary.remove(i);
        } else if self.caret == p {
            self.without_scrolling(|this| this.pop_caret(cx));
        } else if self.secondary.len() + 1 >= MAX_CARET_COUNT {
            self.max_carets_hint(cx);
        } else if !self.carets().into_iter().any(|other| each_caret::overlap((p, p), other)) {
            self.without_scrolling(|this| this.promote((p, p), cx));
            return true;
        }
        cx.notify();
        false
    }

    pub(super) fn pop_caret(&mut self, cx: &mut Context<Self>) {
        if let Some((a, b)) = self.secondary.pop() {
            self.anchor = (a != b).then_some(a);
            self.move_caret(b, cx);
        }
    }

    fn occurrences(&mut self, all: bool, cx: &mut Context<Self>) {
        let retry = std::mem::take(&mut self.wrap_occurrence);
        if self.selection().is_none() {
            self.whole_occurrence = true;
            let (a, b) = self.word_at(self.caret);
            if a == b {
                return;
            }
            self.anchor = Some(a);
            self.move_caret(b, cx);
            if !all {
                return;
            }
        }
        let (start, end) = self.selected_chars();
        let query = self.document.text(start, end);
        let options = SearchOptions { case_sensitive: true, whole_words: self.whole_occurrence, ..Default::default() };
        if !all {
            cx.set_global(find_next::FindNext::Occurrence(find_next::FindModel::new(query.clone(), options)));
        }
        let Some(Ok(search)) = Search::new(&query, options) else {
            return;
        };
        let mut matches = search.find_all(&self.document, MATCHES_LIMIT);
        if all && let Some((a, b)) = matches.pop() {
            self.secondary = matches.into_iter().map(|(a, b)| (self.position_of(a), self.position_of(b))).collect();
            self.anchor = Some(self.position_of(a));
            self.move_caret(self.position_of(b), cx);
            return;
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
            self.promote(span, cx);
            if !all {
                break;
            }
        }
    }

    pub(super) fn many_edit(&mut self, id: &str, text: &str, cx: &mut Context<Self>) {
        let ranges = self.ranges();
        let parts = text.split('\n').collect::<Vec<_>>();
        let mut changes = Vec::new();
        for (i, (a, b)) in ranges.iter().copied().enumerate() {
            let (mut start, mut end) = (self.char_index(a), self.char_index(b));
            let mut insert = if parts.len() == ranges.len() { parts[i].trim_end_matches('\r').to_string() } else { text.to_string() };
            if a == b {
                match id {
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
                insert = self.document.tab_text(crate::column::logical(&self.document, a))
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
            let caret = Some(insert.chars().count());
            changes.push(Change { range: start..end, text: insert, caret, anchor: None });
        }
        self.replace_at_carets(changes, id == "type" && !text.contains('\n'), cx);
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
        for Change { range: std::ops::Range { start: a, end: b }, text: s, caret, anchor } in changes {
            if a < cursor {
                continue;
            }
            value.push_str(&self.document.text(cursor, a));
            value.push_str(&s);
            parts.push((a, b, s.chars().count()));
            pos += a - cursor;
            offsets.extend(caret.map(|caret| (pos + anchor.unwrap_or(caret), pos + caret)));
            pos += s.chars().count();
            cursor = b;
        }
        let mut after = (*self.document).clone();
        after.replace(first, cursor, &value);
        let carets = offsets
            .into_iter()
            .map(|(anchor, caret)| {
                let position = |offset| {
                    let (line, column) = after.position_of(offset);
                    Position { line, column }
                };
                (position(anchor), position(caret))
            })
            .collect::<Vec<_>>();
        self.parts_changed = Some(parts);
        let changed = self.replace_and_place(first..cursor, value, carets, typing, cx);
        self.parts_changed = None;
        changed
    }

    /// One undoable replacement, with the carets after it, each with its selection's other end before it.
    pub(super) fn replace_and_place(
        &mut self,
        range: std::ops::Range<usize>,
        value: String,
        mut carets: Vec<Span>,
        typing: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let std::ops::Range { start: first, end: cursor } = range;
        carets.dedup();
        let (anchor, primary) = carets.pop().unwrap();
        let anchor = (anchor != primary).then_some(anchor);
        if self.document.text(first, cursor) == value {
            return false;
        }
        self.edit_with_caret(first, cursor, value, false, Some((primary, anchor)), cx);
        self.secondary = carets;
        let mut edit = self.undo.pop().expect("changed text recorded above");
        edit.extra_after = self.secondary.clone();
        edit.typing = typing;
        // Consecutive typing replaces the span from the first through the last caret.
        // Preserve the first edit's original selection and all intervening text for undo.
        if edit.typing
            && let Some(last) = self.undo.last_mut()
            && last.typing
            && last.extra_after == edit.extra_before
            && !last.extra_after.is_empty()
            && last.after == Some((edit.caret_before, None))
            && edit.start >= last.start
            && edit.start + edit.removed.chars().count() == last.start + last.inserted.chars().count()
        {
            last.inserted = self.document.text(last.start, edit.start + edit.inserted.chars().count());
            last.after = edit.after;
            last.extra_after = edit.extra_after;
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
                let oldest = self.secondary[0].1;
                self.secondary.clear();
                self.preferred_column = None;
                self.set_caret(oldest, false, cx);
            }
            "$Copy" | "CopyAsPlainText" | "CopyAsRichText" | "$Cut" => self.copy(id, cx),
            "$Paste" | "EditorPasteSimple" => self.paste(id == "EditorPasteSimple", cx),
            "$Delete"
            | "EditorDelete"
            | "EditorBackSpace"
            | "EditorDeleteToWordStart"
            | "EditorDeleteToWordEnd"
            | "EditorTab"
            | "EditorEnter"
            | "EditorStartNewLine" => self.many_edit(id, "", cx),
            "$Undo" | "$Redo" | "CompareClipboard" | "PasteMultiple" => return false,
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
