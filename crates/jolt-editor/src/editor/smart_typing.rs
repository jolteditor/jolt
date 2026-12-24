// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/TypedHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/TabOutScopesTrackerImpl.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/EndHandler.java

//! Makes the edits of `smart_keys` at the carets.

use std::ops::Range;

use super::carets::Change;
use super::*;
use crate::auto_indent;
use crate::comments;
use crate::settings::SmartKeysSettings;
use crate::smart_keys::{Code, Edit as SmartEdit};

/// A bracket or quote that closed by itself, for Tab to go past: what it ends, and its length.
pub(super) struct TabOut {
    range: Range<usize>,
    length: usize,
}

impl Editor {
    /// For the debug port: types keys at an offset.
    pub fn type_at(&mut self, offset: usize, anchor: Option<usize>, keys: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.secondary.clear();
        self.anchor = None;
        self.move_caret(self.position_of(offset), cx);
        self.anchor = anchor.map(|anchor| self.position_of(anchor));
        for key in keys.chars() {
            self.document.parse(None);
            let id = match key {
                '\n' => "EditorEnter",
                '\u{8}' => "EditorBackSpace",
                '\t' => "EditorTab",
                '\u{5}' => "EditorLineEnd",
                '\u{19}' => "EditorUnindentSelection",
                '\u{1a}' => "EditorIndentSelection",
                '\u{18}' => "EditorIndentLineOrSelection",
                '\u{1d}' => "EditorMatchBrace",
                '\u{1c}' => "EditorCodeBlockStart",
                '\u{1b}' => "EditorCodeBlockEnd",
                '\u{1f}' => "CommentByLineComment",
                '\u{1e}' => "CommentByBlockComment",
                '\u{1}' => "EditorLineStart",
                '\u{6}' => "EditorNextWord",
                '\u{2}' => "EditorPreviousWord",
                '\u{e}' => "EditorNextWordInDifferentHumpsMode",
                '\u{10}' => "EditorPreviousWordInDifferentHumpsMode",
                '\u{12}' => "EditorDeleteToWordEndInDifferentHumpsMode",
                '\u{11}' => "EditorDeleteToWordStartInDifferentHumpsMode",
                // The rest are private use characters, in this order.
                '\u{e000}'..='\u{e01f}' => {
                    const MORE: &[&str] = &[
                        "EditorTranspose",
                        "EditorStartNewLineBefore",
                        "EditorCutLineEnd",
                        "EditorCutLineBackward",
                        "EditorDeleteToLineStart",
                        "EditorDeleteToLineEnd",
                        "EditorKillToWordStart",
                        "EditorKillToWordEnd",
                        "EditorHungryBackSpace",
                        "ConvertIndentsToSpaces",
                        "ConvertIndentsToTabs",
                        "FillParagraph",
                        "EditorSelectLine",
                        "EditorSelectSingleLineAtCaret",
                        "EditorForwardParagraph",
                        "EditorBackwardParagraph",
                        "EditorForwardParagraphWithSelection",
                        "EditorBackwardParagraphWithSelection",
                        "EditorUniqueLines",
                        "EditorDuplicateLines",
                        "EditorStartNewLine",
                        "EditorJoinLines",
                        "EditorSplitLine",
                        "EditorToggleCase",
                        "EditorDuplicate",
                        "EditorDeleteLine",
                        "MoveLineUp",
                        "MoveLineDown",
                        "EditorSelectWord",
                        "EditorSortLines",
                        "EditorUnSelectWord",
                        "EditorCloneCaretBelow",
                        "MoveStatementUp",
                        "MoveStatementDown",
                        "MoveElementLeft",
                        "MoveElementRight",
                        "EditorCompleteStatement",
                        "AutoIndentLines",
                    ];
                    match MORE.get(key as usize - 0xe000) {
                        Some(id) => id,
                        None => continue,
                    }
                }
                _ => {
                    self.type_text(&key.to_string(), window, cx);
                    continue;
                }
            };
            self.perform_action(&PerformAction { id: id.into() }, window, cx);
        }
    }

    /// For the debug port: performs actions, and gives every caret with its selection's other end, by offset, the primary one last.
    pub fn perform_all(&mut self, ids: &[String], window: &mut Window, cx: &mut Context<Self>) -> Vec<(usize, usize)> {
        for id in ids {
            self.document.parse(None);
            self.perform(&PerformAction { id: id.clone().into() }, window, cx);
        }
        let mut carets: Vec<_> = self.secondary.iter().map(|(a, b)| (self.char_index(*a), self.char_index(*b))).collect();
        carets.push((self.anchor.map_or(self.caret_offset(), |anchor| self.char_index(anchor)), self.caret_offset()));
        carets
    }

    /// For the debug port: each caret's row and column, by offset, and how many rows there are.
    pub fn shown_carets(&self, cx: &App) -> String {
        let view = self.projection(cx);
        let own = [(self.caret, self.shown_caret(view.as_deref()))];
        let mut carets: Vec<_> =
            self.secondary.iter().map(|caret| (caret.1, self.shown_place(*caret, view.as_deref()))).chain(own).collect();
        carets.sort();
        let carets: Vec<_> = carets.iter().map(|(_, shown)| format!("{}:{}", shown.line, shown.column)).collect();
        format!("{} of {}", carets.join(" "), view.map_or(self.document.line_count(), |view| view.doc.line_count()))
    }

    /// For the debug port: how far the view is scrolled, where the caret is, where the text starts, a line's height and a space's width.
    pub fn view_state(&self, cx: &App) -> String {
        let (scroll, caret) = (self.scroll_target(), self.caret);
        let (bounds, _) = self.painted.get();
        let left = self.text_left(bounds, &self.gutter(cx), cx);
        format!(
            "offset={} x={} caret={}:{} text={} {} line={} space={} at={}",
            f32::from(scroll.y),
            f32::from(scroll.x),
            caret.line,
            caret.column,
            f32::from(left),
            f32::from(bounds.origin.y),
            self.metrics(cx).line_height,
            self.metrics(cx).space_width,
            f32::from(self.scroll.y)
        )
    }

    /// What the keys' rules say for each caret; none if they have nothing for any.
    fn smart_edits(&mut self, rule: impl Fn(&Code, Range<usize>, bool) -> Option<SmartEdit>, cx: &App) -> Option<Vec<Option<SmartEdit>>> {
        if self.one_line || self.viewer || self.block().is_some() {
            return None;
        }
        self.document.parse(Some(highlighting::PARSE_BUDGET));
        let selections: Vec<_> = self.ranges().into_iter().map(|(a, b)| self.char_index(a)..self.char_index(b)).collect();
        let carets = selections.first()?.start..selections.last()?.end;
        let code = Code::new(&self.document, carets, SmartKeysSettings::get(cx));
        // Several selections all have their carets at the end.
        let forward = !self.secondary.is_empty() || self.anchor.is_none_or(|anchor| anchor <= self.caret);
        let edits: Vec<_> = selections.into_iter().map(|selection| rule(&code, selection, forward)).collect();
        edits.iter().any(Option::is_some).then_some(edits)
    }

    /// Types a character with what comes with it; whether there was more to do than to insert it.
    pub(super) fn type_smartly(&mut self, character: char, cx: &mut Context<Self>) -> bool {
        let quoted = std::mem::take(&mut self.quoted_at);
        let may_be_tags = || self.document.syntax().is_some_and(|syntax| syntax.language().has_tags());
        let is_smart = matches!(character, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '"' | '\'' | '`')
            || matches!(character, '>' | '/' | '=' | '?') && may_be_tags()
            // An item of a YAML list.
            || character == ' ' && self.document.syntax().is_some_and(|syntax| syntax.language().name == "yaml");
        if !is_smart || self.marked.is_some() {
            return false;
        }
        // The quotes that came with `=`.
        let is_html = || self.document.syntax().is_some_and(|syntax| syntax.language().name == "html");
        if (character == '"' || character == '\'' && is_html()) && !quoted.is_empty() && self.caret_offsets() == quoted {
            return true;
        }
        let Some(edits) = self.smart_edits(|code, selection, forward| code.typed(selection, forward, character), cx) else { return false };
        self.make_smart_edits(edits, &character.to_string(), true, cx);
        true
    }

    /// Every caret without a selection.
    fn caret_offsets(&self) -> Vec<usize> {
        self.ranges().into_iter().filter(|(a, b)| a == b).map(|(at, _)| self.char_index(at)).collect()
    }

    /// Enter, Backspace, Tab, End and Start New Line, where there is more to them; whether there was.
    pub(super) fn smart_action(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let edits = match id {
            "EditorEnter" => self.smart_edits(|code, selection, _| Some(code.enter(selection)), cx),
            "EditorStartNewLine" => {
                let ends: Vec<_> =
                    self.ranges().iter().map(|(_, b)| self.document.char_index(b.line, self.document.line_len(b.line))).collect();
                self.smart_edits(
                    |code, selection, _| {
                        let end = *ends.iter().find(|end| **end >= selection.end)?;
                        Some(code.enter(end..end))
                    },
                    cx,
                )
            }
            "EditorBackSpace" => self.smart_edits(|code, selection, _| code.backspace(Some(selection).filter(Range::is_empty)?.start), cx),
            "EditorTab" => return self.tab_out(cx),
            "EditorLineEnd" if self.secondary.is_empty() && SmartKeysSettings::get(cx).smart_end => {
                let caret = self.caret_offset();
                self.smart_edits(|code, _, _| code.line_end(caret), cx)
            }
            _ => None,
        };
        let Some(edits) = edits else { return false };
        self.make_smart_edits(edits, "", false, cx);
        true
    }

    /// `typed` goes in where the rules have nothing, or with no `typed` the character before goes.
    fn make_smart_edits(&mut self, edits: Vec<Option<SmartEdit>>, typed: &str, typing: bool, cx: &mut Context<Self>) {
        let selections = self.ranges();
        let edits: Vec<SmartEdit> = edits
            .into_iter()
            .zip(selections)
            .map(|(edit, (a, b))| {
                edit.unwrap_or_else(|| {
                    let (start, end) = (self.char_index(a), self.char_index(b));
                    let start = if typed.is_empty() && start == end { start.saturating_sub(1) } else { start };
                    SmartEdit {
                        range: start..end,
                        text: typed.to_owned(),
                        caret: typed.chars().count(),
                        anchor: None,
                        closes: false,
                        quotes: false,
                    }
                })
            })
            .collect();
        // Only over what is there.
        if edits.iter().all(|edit| edit.range.is_empty() && edit.text.is_empty()) {
            let mut carets: Vec<_> = edits.iter().map(|edit| self.position_of(edit.range.start + edit.caret)).collect();
            self.anchor = None;
            let Some(caret) = carets.pop() else { return };
            self.secondary = carets.into_iter().map(|caret| (caret, caret)).collect();
            return self.move_caret(caret, cx);
        }
        let brings_quotes = edits.iter().all(|edit| edit.quotes);
        let mut shift = 0_isize;
        let mut closed = Vec::new();
        for edit in &edits {
            let caret = (edit.range.start + edit.caret).saturating_add_signed(shift);
            let length = edit.text.chars().count();
            if edit.closes {
                closed.push(TabOut { range: caret..caret, length: length - edit.caret });
            }
            shift += length as isize - edit.range.len() as isize;
        }
        match <[SmartEdit; 1]>::try_from(edits) {
            Ok([edit]) => {
                let mut after = (*self.document).clone();
                after.replace(edit.range.start, edit.range.end, &edit.text);
                let position = |offset: usize| {
                    let (line, column) = after.position_of(edit.range.start + offset);
                    Position { line, column }
                };
                let after = (position(edit.caret), edit.anchor.map(position).filter(|_| edit.anchor != Some(edit.caret)));
                self.edit_with_caret(edit.range.start, edit.range.end, edit.text, typing, Some(after), cx);
            }
            Err(edits) => {
                let change = |edit: SmartEdit| Change { range: edit.range, text: edit.text, caret: Some(edit.caret), anchor: edit.anchor };
                self.replace_at_carets(edits.into_iter().map(change).collect(), typing, cx);
            }
        }
        if SmartKeysSettings::get(cx).tab_exits {
            self.tab_outs.extend(closed);
        }
        if brings_quotes {
            self.quoted_at = self.caret_offsets();
        }
    }

    /// `AutoIndentLinesHandler`: the selected lines, or the caret's, which goes on to the next then.
    pub(super) fn auto_indent(&mut self, cx: &mut Context<Self>) {
        if self.viewer || self.one_line || self.embedded.is_some() || !auto_indent::is_supported(&self.document) {
            return;
        }
        self.document.parse(Some(highlighting::PARSE_BUDGET));
        self.secondary.clear();
        let selected = {
            let (start, end) = self.selected_chars();
            start..end
        };
        let lines = if selected.is_empty() {
            self.caret.line..self.caret.line + 1
        } else {
            self.position_of(selected.start).line..self.position_of(selected.end - 1).line + 1
        };
        let edits = auto_indent::indented(&self.document, (lines, selected.is_empty()), SmartKeysSettings::get(cx));
        let caret = self.caret;
        self.change_indents(&edits, cx);
        if selected.is_empty() && caret.line + 1 < self.document.line_count() {
            let line = caret.line + 1;
            self.anchor = None;
            self.move_caret(Position { line, column: caret.column.min(self.document.line_len(line)) }, cx);
        }
    }

    /// `CodeStyleManager.adjustLineIndent` for the whole file, with its language's indentation whatever its text has.
    pub fn reindent_file(&mut self, cx: &mut Context<Self>) {
        if self.viewer || !auto_indent::is_supported(&self.document) {
            return;
        }
        self.document.parse(None);
        self.secondary.clear();
        let document = self.document.without_found_indents();
        let edits = auto_indent::indented(&document, (0..document.line_count(), false), SmartKeysSettings::get(cx));
        self.change_indents(&edits, cx);
    }

    /// Replaces the lines' blanks. What is selected stays so, and a caret stays with its text.
    fn change_indents(&mut self, edits: &[(Range<usize>, String)], cx: &mut Context<Self>) {
        if let Some((whole, text)) = crate::line_actions::merged(&self.document, edits) {
            let mut after = (*self.document).clone();
            after.replace(whole.start, whole.end, &text);
            let moved = |at: Position| {
                let offset = self.char_index(at);
                let mut shift = 0_isize;
                for (range, text) in edits {
                    let length = text.chars().count();
                    if range.end <= offset {
                        shift += length as isize - range.len() as isize;
                    } else if range.start < offset {
                        shift -= (offset - range.start).saturating_sub(length) as isize;
                    }
                }
                let (line, column) = after.position_of(offset.saturating_add_signed(shift));
                Position { line, column }
            };
            let anchor = self.anchor.map(moved);
            let caret = moved(self.caret);
            self.replace_and_place(whole, text, vec![(anchor.unwrap_or(caret), caret)], false, cx);
        }
    }

    /// Comment with Line Comment and with Block Comment.
    pub(super) fn toggle_comments(&mut self, lines: bool, again: bool, cx: &mut Context<Self>) {
        self.document.parse(None);
        let selections: Vec<_> = self.ranges().into_iter().map(|(a, b)| self.char_index(a)..self.char_index(b)).collect();
        let backward = self.secondary.is_empty() && self.anchor.is_some_and(|anchor| anchor > self.caret);
        let commented = if lines {
            comments::toggle_lines(&self.document, &selections, again)
        } else {
            comments::toggle_blocks(&self.document, &selections)
        };
        let Some(comments::Commented { mut edits, places, warning }) = commented else { return };
        edits.sort_by_key(|(range, _)| range.start);
        if let Some((whole, value)) = crate::line_actions::merged(&self.document, &edits) {
            let mut after = (*self.document).clone();
            after.replace(whole.start, whole.end, &value);
            let position = |offset: usize| {
                let (line, column) = after.position_of(offset.min(after.len_chars()));
                Position { line, column }
            };
            let carets = places.into_iter().map(|place| match place {
                comments::Place::Below(offset) => {
                    let caret = position(offset);
                    let line = caret.line + 1;
                    let below =
                        Position { line, column: caret.column.min(if line < after.line_count() { after.line_len(line) } else { 0 }) };
                    let caret = if line < after.line_count() { below } else { caret };
                    (caret, caret)
                }
                comments::Place::Selection(range) if backward => (position(range.end), position(range.start)),
                comments::Place::Selection(range) => (position(range.start), position(range.end)),
            });
            let carets = carets.collect();
            self.replace_and_place(whole, value, carets, false, cx);
        }
        if let Some((warning, place)) = warning {
            let (key, count) = match warning {
                comments::Warning::IntersectsComment => ("block.comment.intersects.existing.comment", 0),
                comments::Warning::WrapsSuffix => ("block.comment.wrapping.suffix", 0),
                comments::Warning::Nested(count) => ("block.comment.nested.comment", count),
            };
            let text = jolt_ui::popup_menu::ActionTexts::message("messages.CodeInsightBundle", key, &[&count.to_string()], cx);
            self.scroll_to_caret(cx);
            let offset = place.filter(|offset| self.is_in_view(*offset, cx)).unwrap_or_else(|| self.caret_offset());
            self.show_hint(EditorHint::new(text.unwrap_or_default(), HintPosition::Above), offset, cx);
        }
    }

    /// Goes past what closed by itself (`TabOutScopesTracker.removeScopeEndingAt`).
    fn tab_out(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.secondary.is_empty() || self.selection().is_some() || !SmartKeysSettings::get(cx).tab_exits {
            return false;
        }
        let caret = self.caret_offset();
        let Some(index) = self.tab_outs.iter().position(|scope| scope.range.end == caret) else { return false };
        let scope = self.tab_outs.remove(index);
        self.move_caret(self.position_of(caret + scope.length), cx);
        true
    }

    /// Follows a change about to be made (`beforeDocumentChange` and the range markers).
    pub(super) fn tab_outs_changed(&mut self, start: usize, end: usize, inserted: usize) {
        if self.tab_outs.is_empty() {
            return;
        }
        let caret = self.caret_offset();
        self.tab_outs.retain_mut(|TabOut { range, .. }| {
            let inside = range.start <= start && end <= range.end;
            let around_caret = (range.start..=range.end).contains(&caret);
            if !inside && (!around_caret || end >= range.start && start <= range.end) {
                return false;
            }
            let moved = |offset: usize| offset + inserted - (end - start);
            if inside {
                range.end = moved(range.end);
            } else if end < range.start {
                *range = moved(range.start)..moved(range.end);
            }
            true
        });
    }
}
