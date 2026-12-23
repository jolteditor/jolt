// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/TypedHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/TabOutScopesTrackerImpl.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/EndHandler.java

//! Makes the edits of `smart_keys` at the carets.

use std::ops::Range;

use super::carets::Change;
use super::*;
use crate::settings::SmartKeysSettings;
use crate::smart_keys::{Code, Edit as SmartEdit};

/// A bracket or quote that closed by itself, for Tab to go past: what it ends, and its length.
pub(super) struct TabOut {
    range: Range<usize>,
    length: usize,
}

impl Editor {
    /// For the debug port: types keys at an offset.
    pub fn type_at(&mut self, offset: usize, keys: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.anchor = None;
        self.secondary.clear();
        self.move_caret(self.position_of(offset), cx);
        for key in keys.chars() {
            self.document.parse(None);
            let id = match key {
                '\n' => "EditorEnter",
                '\u{8}' => "EditorBackSpace",
                '\t' => "EditorTab",
                '\u{5}' => "EditorLineEnd",
                '\u{1}' => "EditorLineStart",
                '\u{6}' => "EditorNextWord",
                '\u{2}' => "EditorPreviousWord",
                '\u{e}' => "EditorNextWordInDifferentHumpsMode",
                '\u{10}' => "EditorPreviousWordInDifferentHumpsMode",
                '\u{12}' => "EditorDeleteToWordEndInDifferentHumpsMode",
                '\u{11}' => "EditorDeleteToWordStartInDifferentHumpsMode",
                _ => {
                    self.type_text(&key.to_string(), window, cx);
                    continue;
                }
            };
            self.perform_action(&PerformAction { id: id.into() }, window, cx);
        }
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
        if !matches!(character, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '"' | '\'' | '`') || self.marked.is_some() {
            return false;
        }
        let Some(edits) = self.smart_edits(|code, selection, forward| code.typed(selection, forward, character), cx) else { return false };
        self.make_smart_edits(edits, &character.to_string(), true, cx);
        true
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
                    SmartEdit { range: start..end, text: typed.to_owned(), caret: typed.chars().count(), anchor: None, closes: false }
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
