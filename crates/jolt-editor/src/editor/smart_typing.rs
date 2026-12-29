// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/TypedHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/TabOutScopesTrackerImpl.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/EndHandler.java

//! Makes the edits of `smart_keys` at the carets.

use std::cmp::Ordering;
use std::ops::Range;

use super::carets::Change;
use super::*;
use crate::auto_indent;
use crate::comments;
use crate::settings::{ListNumbers, SmartKeysSettings};
use crate::smart_keys::{self, Code, Edit as SmartEdit};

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
        self.type_keys(keys, window, cx);
    }

    /// For the debug port: types keys at the carets there are.
    pub fn type_keys(&mut self, keys: &str, window: &mut Window, cx: &mut Context<Self>) {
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
            self.start_command();
            self.perform_and_note(&PerformAction { id: id.into() }, window, cx);
        }
    }

    /// For the debug port: performs actions, and gives every caret by offset, the primary one last: its selection's end that
    /// stays, its place, and its selection's start and end.
    pub fn perform_all(&mut self, ids: &[String], window: &mut Window, cx: &mut Context<Self>) -> Vec<[usize; 4]> {
        for id in ids {
            self.document.parse(None);
            self.perform(&PerformAction { id: id.clone().into() }, window, cx);
        }
        let offsets = |own: CaretState| {
            let (own, (start, end)) = (own.moved(|at| self.char_index(at)), own.selection());
            [own.lead, own.caret, self.char_index(start), self.char_index(end)]
        };
        self.carets().into_iter().map(offsets).collect()
    }

    /// For the debug port: each caret's row and column, by offset, and how many rows there are.
    pub fn shown_carets(&self, cx: &App) -> String {
        let view = self.projection(cx);
        let document = view.as_ref().map_or(&self.document, |view| &view.doc);
        let column = |shown: Position, in_tab: usize| crate::column::logical(document, shown) + in_tab;
        let own = [(self.caret, self.shown_caret(view.as_deref()), self.in_tab())];
        let mut carets: Vec<_> = self
            .secondary
            .iter()
            .map(|caret| (caret.1, self.shown_place(*caret, view.as_deref()), self.columns_into_tab(*caret)))
            .chain(own)
            .collect();
        carets.sort();
        let carets: Vec<_> = carets.iter().map(|&(_, shown, in_tab)| format!("{}:{}", shown.line, column(shown, in_tab))).collect();
        format!("{} of {}", carets.join(" "), view.map_or(self.document.line_count(), |view| view.doc.line_count()))
    }

    /// For the debug port: how far the view is scrolled, where the caret is, where the text starts, a line's height and a space's width.
    pub fn view_state(&self, cx: &App) -> String {
        let (scroll, caret) = (self.scroll_target(), self.caret);
        let bounds = self.painted.get();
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
        let selections = self.ranges().into_iter().map(|(a, b)| self.char_index(a)..self.char_index(b)).collect();
        self.smart_edits_at(selections, rule, cx)
    }

    /// [`Self::smart_edits`] as if the carets selected the ranges.
    fn smart_edits_at(
        &mut self,
        selections: Vec<Range<usize>>,
        rule: impl Fn(&Code, Range<usize>, bool) -> Option<SmartEdit>,
        cx: &App,
    ) -> Option<Vec<Option<SmartEdit>>> {
        if self.one_line || self.viewer || self.block().is_some() {
            return None;
        }
        self.document.parse(Some(highlighting::PARSE_BUDGET));
        let carets = selections.first()?.start..selections.last()?.end;
        let code = Code::new(&self.document, carets, SmartKeysSettings::get(cx));
        // From their ends that stay (`ltrSelection`).
        let backward: Vec<_> = self.carets().into_iter().filter(|own| own.selects() && own.lead != own.selection().0).collect();
        let backward: Vec<_> = backward.into_iter().map(|own| self.char_index(own.selection().0)).collect();
        let edits: Vec<_> = selections
            .into_iter()
            .map(|selection| {
                let forward = selection.is_empty() || !backward.contains(&selection.start);
                rule(&code, selection, forward)
            })
            .collect();
        // Two carets can ask for the same place, such as a value's end.
        let mut ends = edits.iter().flatten().scan(0, |end, edit| Some(std::mem::replace(end, edit.range.end) <= edit.range.start));
        (edits.iter().any(Option::is_some) && ends.all(|fits| fits)).then_some(edits)
    }

    /// Types a character with what comes with it; whether there was more to do than to insert it.
    pub(super) fn type_smartly(&mut self, character: char, cx: &mut Context<Self>) -> bool {
        let quoted = std::mem::take(&mut self.quoted_at);
        let spaced = std::mem::take(&mut self.spaced_at);
        // `removeRedundantWhitespaceIfAfterColon`
        if character == ' ' && !spaced.is_empty() && self.caret_offsets() == spaced {
            return true;
        }
        let may_be_tags = || self.document.syntax().is_some_and(|syntax| syntax.language().has_tags());
        let is_smart = matches!(character, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '"' | '\'' | '`')
            || matches!(character, '>' | '/' | '=' | '?') && may_be_tags()
            // An item of a YAML list.
            || character == ' ' && self.document.syntax().is_some_and(|syntax| syntax.language().name == "yaml")
            || matches!(character, ':' | ',') && self.document.syntax().is_some_and(|syntax| syntax.language().name == "json")
            // `end` and what else ends a block.
            || matches!(character, 'd' | 'e' | 'f' | ' ') && self.document.syntax().is_some_and(|syntax| syntax.language().name == "ruby");
        if !is_smart || self.marked.is_some() {
            return false;
        }
        // The quotes that came with `=`.
        let is_html = || self.document.syntax().is_some_and(|syntax| syntax.language().name == "html");
        if (character == '"' || character == '\'' && is_html()) && !quoted.is_empty() && self.caret_offsets() == quoted {
            return true;
        }
        let Some(edits) = self.smart_edits(|code, selection, forward| code.typed(selection, forward, character), cx) else { return false };
        let sticks = self.sticky_start.is_some();
        self.make_smart_edits(edits, &character.to_string(), true, cx);
        // `restoreStickySelection`, between the quotes or brackets.
        self.sticky_start = self.anchor.filter(|_| sticks);
        true
    }

    /// Gives the blank lines with one of the carets the indentation that End goes to, in one step.
    pub(super) fn indent_blank_lines(&mut self, cx: &mut Context<Self>) {
        if !SmartKeysSettings::get(cx).smart_end || self.has_virtual_space(cx) {
            return;
        }
        // Each line for the first caret on it.
        let mut lines: Vec<_> = self.carets().into_iter().filter(|own| !own.selects()).map(|own| own.caret).collect();
        lines.sort_unstable();
        lines.dedup_by_key(|at| at.line);
        let first: Vec<_> = lines.into_iter().map(|at| self.char_index(at)).collect();
        let rule = |code: &Code, selection: Range<usize>, _| code.line_end(selection.start).filter(|_| first.contains(&selection.start));
        let Some(edits) = self.smart_edits(rule, cx) else { return };
        if edits.iter().flatten().all(|edit| edit.range.is_empty() && edit.text.is_empty()) {
            return;
        }
        let ends: Vec<_> = self.ranges().into_iter().map(|(_, end)| self.char_index(end)).collect();
        let edits = edits.into_iter().zip(ends).map(|(edit, end)| edit.or_else(|| Some(SmartEdit::new(end..end, String::new(), 0))));
        self.make_smart_edits(edits.collect(), "", false, cx);
    }

    /// Every caret without a selection.
    fn caret_offsets(&self) -> Vec<usize> {
        self.ranges().into_iter().filter(|(a, b)| a == b).map(|(at, _)| self.char_index(at)).collect()
    }

    /// Enter, Backspace, Tab, End and Start New Line, where there is more to them; whether there was.
    pub(super) fn smart_action(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let is_markdown = self.is_markdown();
        let edits = match id {
            "EditorEnter" if is_markdown => return self.enter_in_markdown(cx),
            "EditorTab" | "EditorIndentSelection" | "EditorUnindentSelection" if is_markdown => {
                let back = id == "EditorUnindentSelection";
                return id == "EditorTab" && self.tab_out(cx) || self.to_next_cell(back, cx) || self.indent_items(back, cx);
            }
            "EditorEnter" => self.smart_edits(|code, selection, _| Some(code.enter(selection)), cx),
            "EditorStartNewLine" => {
                // At the end of each caret's line, whatever is selected.
                let mut ends: Vec<_> =
                    self.carets().iter().map(|own| crate::line_actions::line_end(&self.document, own.caret.line)).collect();
                ends.sort_unstable();
                self.smart_edits_at(ends.into_iter().map(|end| end..end).collect(), |code, end, _| Some(code.start_new_line(end.end)), cx)
            }
            "EditorBackSpace" => self.smart_edits(|code, selection, _| code.backspace(Some(selection).filter(Range::is_empty)?.start), cx),
            "EditorTab" => return self.tab_out(cx),
            "EditorLineEnd" if SmartKeysSettings::get(cx).smart_end && self.end_at_indent(cx) => return true,
            "EditorLineEnd" if SmartKeysSettings::get(cx).smart_end => {
                let caret = self.caret_offset();
                self.smart_edits(|code, _, _| code.line_end(caret), cx)
            }
            _ => None,
        };
        let Some(edits) = edits else { return false };
        let is_backspace = is_markdown && id == "EditorBackSpace";
        let removed = if is_backspace { self.lines_after_removed(false, cx) } else { Vec::new() };
        self.make_smart_edits(edits, "", false, cx);
        self.renumber_lists(removed, None, false, cx);
        true
    }

    pub(super) fn is_markdown(&self) -> bool {
        self.document.syntax().is_some_and(|syntax| syntax.language().name == "markdown")
    }

    /// Enter, which breaks the line in a table's cell first, and the table itself when pressed again (`MarkdownTableEnterHandler`).
    fn enter_in_markdown(&mut self, cx: &mut Context<Self>) -> bool {
        let broken = std::mem::take(&mut self.broken_at);
        let is_again = !broken.is_empty() && self.caret_offsets() == broken;
        let rule = |code: &Code, selection: Range<usize>, _: bool| {
            Some(if is_again { code.enter_again(selection.start) } else { code.enter(selection) })
        };
        let Some(edits) = self.smart_edits(rule, cx) else { return false };
        let removed = self.lines_after_removed(true, cx);
        let count = self.document.line_count();
        self.make_smart_edits(edits, "", false, cx);
        let numbers = SmartKeysSettings::get(cx).markdown.numbers;
        match self.document.line_count().cmp(&count) {
            // Only the cell's text is another.
            Ordering::Equal if !self.broken_at.is_empty() => {}
            Ordering::Equal if removed.is_empty() => self.renumber_lists(self.caret_lines(), Some(true), false, cx),
            Ordering::Equal => self.renumber_lists(removed, None, false, cx),
            Ordering::Greater if numbers != ListNumbers::Previous => {
                // Not for an item that only went down a line.
                let is_new = |own: &CaretState| {
                    let start = self.document.char_index(own.caret.line, 0);
                    !self.document.text(start, self.char_index(own.caret)).trim().is_empty()
                };
                let lines = self.carets().iter().filter(|own| is_new(own)).map(|own| own.caret.line).collect();
                self.renumber_lists(lines, None, numbers == ListNumbers::Ones, cx);
            }
            _ => {}
        }
        true
    }

    /// Tab and ⇧Tab from one cell of a table to the next (`MarkdownTableTabHandler`).
    fn to_next_cell(&mut self, back: bool, cx: &mut Context<Self>) -> bool {
        if self.one_line
            || !self.secondary.is_empty()
            || self.selection().is_some()
            || !SmartKeysSettings::get(cx).markdown.goes_through_cells
        {
            return false;
        }
        let Some(next) = smart_keys::next_cell(&self.document, self.caret_offset(), back) else { return false };
        self.move_caret(self.position_of(next), cx);
        true
    }

    /// Tab and ⇧Tab move the items at the carets in and out (`ListItemIndentUnindentHandlerBase`).
    fn indent_items(&mut self, back: bool, cx: &mut Context<Self>) -> bool {
        if self.one_line || self.viewer || self.block().is_some() || !SmartKeysSettings::get(cx).markdown.indents_items {
            return false;
        }
        let selections: Vec<_> = self.ranges().into_iter().map(|(a, b)| self.char_index(a)..self.char_index(b)).collect();
        let Some(changes) = smart_keys::indented_items(&self.document, &selections, back) else { return false };
        self.change_indents(&changes, cx);
        self.renumber_lists(self.caret_lines(), Some(back), false, cx);
        true
    }

    /// After the blank that makes an item of its line.
    pub(super) fn renumber_started_list(&mut self, cx: &mut Context<Self>) {
        let is_asked = SmartKeysSettings::get(cx).markdown.renumbers && self.secondary.is_empty() && self.is_markdown();
        if is_asked && smart_keys::starts_item(&self.document, self.caret_offset()) {
            self.renumber_lists(self.caret_lines(), None, false, cx);
        }
    }

    fn caret_lines(&self) -> Vec<usize> {
        self.carets().iter().map(|own| own.caret.line).collect()
    }

    /// The items whose lists get new numbers once Backspace or Enter has taken the markers at the carets away.
    fn lines_after_removed(&self, by_enter: bool, cx: &App) -> Vec<usize> {
        if !SmartKeysSettings::get(cx).markdown.renumbers {
            return Vec::new();
        }
        let after = |caret: usize| smart_keys::line_after_removed(&self.document, caret, by_enter);
        self.caret_offsets().into_iter().filter_map(after).collect()
    }

    /// Gives the lists at some lines new numbers, if that is asked for, in the step before.
    fn renumber_lists(&mut self, mut lines: Vec<usize>, moved: Option<bool>, ones: bool, cx: &mut Context<Self>) {
        if !SmartKeysSettings::get(cx).markdown.renumbers {
            return;
        }
        lines.dedup();
        for line in lines {
            let changes = smart_keys::renumbered(&self.document, line, moved, ones);
            if !changes.is_empty() {
                self.join_next_step();
                self.change_indents(&changes, cx);
            }
        }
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
                        after: 0,
                        quotes: false,
                        spaced: false,
                        breaks: false,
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
        let brings_blanks = edits.iter().all(|edit| edit.spaced);
        let breaks = edits.iter().all(|edit| edit.breaks);
        let mut shift = 0_isize;
        let mut closed = Vec::new();
        for edit in &edits {
            let caret = (edit.range.start + edit.caret).saturating_add_signed(shift);
            let length = edit.text.chars().count();
            if edit.closes {
                closed.push(TabOut { range: caret..caret, length: length - edit.caret - edit.after });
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
                let after = (position(edit.anchor.unwrap_or(edit.caret)), position(edit.caret)).into();
                self.edit_with_caret(edit.range.start, edit.range.end, edit.text, typing, Some(after), cx);
            }
            Err(edits) => {
                let change = |edit: SmartEdit| {
                    let selects = edit.anchor.map(|anchor| (anchor.min(edit.caret) as isize, anchor.max(edit.caret) as isize));
                    Change { range: edit.range, text: edit.text, caret: Some(edit.caret), selects }
                };
                self.replace_at_carets(edits.into_iter().map(change).collect(), typing, cx);
            }
        }
        if SmartKeysSettings::get(cx).tab_exits {
            self.tab_outs.extend(closed);
        }
        if brings_quotes {
            self.quoted_at = self.caret_offsets();
        }
        if brings_blanks {
            self.spaced_at = self.caret_offsets();
        }
        if breaks {
            self.broken_at = self.caret_offsets();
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
            let carets = self.carets().into_iter().map(|own| own.moved(moved)).collect();
            self.replace_and_place(whole, text, carets, false, cx);
        }
    }

    /// Comment with Line Comment and with Block Comment.
    pub(super) fn toggle_comments(&mut self, lines: bool, again: bool, cx: &mut Context<Self>) {
        self.document.parse(None);
        let mut carets = self.carets();
        carets.sort_by_key(|own| own.selection());
        carets.dedup_by_key(|own| own.selection());
        let offsets = |(a, b)| self.char_index(a)..self.char_index(b);
        let selections: Vec<_> = carets.iter().map(|own| offsets(own.selection())).collect();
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
            let on_line = |line: usize, column: usize| Position { line, column: column.min(after.line_len(line)) };
            let selected = |range: Range<usize>, caret| CaretState::selecting((position(range.start), position(range.end)), caret);
            let carets = carets.into_iter().zip(places).map(|(own, place)| match place {
                comments::Place::Below(offset) => {
                    let caret = position(offset);
                    let below = caret.line + 1;
                    CaretState::at(if below < after.line_count() { on_line(below, caret.column) } else { caret })
                }
                comments::Place::Selection(range) if range.is_empty() => CaretState::at(position(range.end)),
                comments::Place::Selection(range) => {
                    selected(range, position(comments::follow(&edits, self.char_index(own.caret), false))).staying_as(own)
                }
                comments::Place::Wrapped(range, (lines, columns)) => {
                    selected(range, on_line(own.caret.line + lines, own.caret.column + columns))
                }
            });
            let carets = self.in_own_order(carets.collect());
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

    /// Tab goes past the next `length` characters from here on (`TabOutScopesTracker.registerScopeRange`).
    pub(super) fn close_by_tab(&mut self, length: usize, cx: &App) {
        if SmartKeysSettings::get(cx).tab_exits {
            let caret = self.caret_offset();
            self.tab_outs.push(TabOut { range: caret..caret, length });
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
