// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/KillRingUtil.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/KillRingSaveAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/KillToWordStartAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/KillToWordEndAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/CutLineBackwardAction.java
// - platform/platform-impl/src/com/intellij/ide/CopyPasteManagerWithHistory.java (merge)
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/TransposeAction.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/StartNewLineBeforeAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ConvertIndentsActionBase.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/SplitLineAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/JoinLinesHandler.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/DuplicateLinesAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ExtendLineSelectionAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/SelectLineAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/SwapSelectionBoundariesAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/HungryBackspaceAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ScrollToCenterAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/EditorActionUtil.java

//! The less common editor actions, most without a shortcut.

use std::ops::Range;

use super::carets::Change;
use super::*;
use crate::settings::SmartKeysSettings;
use crate::smart_keys::Code;
use crate::text_actions;

/// What was last cut or copied to the kill ring, for the next to join it (`KillRingTransferable`).
pub(super) struct Kill {
    range: Range<usize>,
    cut: bool,
    text: String,
}

impl Kill {
    /// `CopyPasteManagerWithHistory.merge`.
    fn merge(self, next: Kill) -> Kill {
        let (old, new) = (self.range, next.range);
        if self.cut && new.start == old.start {
            Kill { range: old.start..new.end, cut: next.cut, text: self.text + &next.text }
        } else if new.start == old.end {
            Kill { range: old.start..new.end, cut: false, text: self.text + &next.text }
        } else if new.end == old.start {
            Kill { range: new.start..old.end, cut: false, text: next.text + &self.text }
        } else {
            Kill { range: new, ..next }
        }
    }
}

impl Editor {
    pub(super) fn text_action(&mut self, id: &str, extend: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.scroll_action(id, extend, window, cx) || self.caret_action(id, extend, cx) {
            return true;
        }
        let edits = matches!(
            id,
            "EditorCutLineEnd"
                | "EditorCutLineBackward"
                | "EditorKillToWordStart"
                | "EditorKillToWordEnd"
                | "EditorKillRegion"
                | "EditorKillRingSave"
                | "EditorDeleteToLineStart"
                | "EditorDeleteToLineEnd"
                | "EditorHungryBackSpace"
                | "EditorTranspose"
                | "EditorStartNewLineBefore"
                | "EditorDuplicateLines"
                | "ConvertIndentsToSpaces"
                | "ConvertIndentsToTabs"
                | "FillParagraph"
                | "EditorJoinLines"
                | "EditorSplitLine"
        );
        if !edits || self.viewer && id != "EditorKillRingSave" {
            return edits;
        }
        self.block_to_carets();
        let caret = self.caret_offset();
        let (start, end) = self.selected_chars();
        match id {
            "EditorCutLineEnd" if self.secondary.is_empty() => {
                self.kill(text_actions::to_line_edge(&self.document, caret, false), true, cx)
            }
            "EditorCutLineEnd" => {
                let carets: Vec<_> = self.ranges().iter().map(|span| self.char_index(span.1)).collect();
                let cuts: Vec<_> = carets.into_iter().map(|caret| text_actions::to_line_edge(&self.document, caret, false)).collect();
                let text = cuts.iter().map(|range| self.document.text(range.start, range.end)).collect::<Vec<_>>().join("\n");
                jolt_ui::clipboard::write(text, cx);
                self.delete_at_carets(cuts, cx);
            }
            "EditorCutLineBackward" => self.kill(self.document.char_index(self.caret.line.saturating_sub(1), 0)..caret, true, cx),
            "EditorKillToWordStart" if caret > 0 => {
                let start = self.word_moves(self.caret.line..self.caret.line + 1, cx).previous_quoted(caret, 0, CaretStop::Start);
                self.kill(start..caret, true, cx);
            }
            "EditorKillToWordEnd" if caret < self.document.len_chars() => {
                let end =
                    self.word_moves(self.caret.line..self.caret.line + 1, cx).next_quoted(caret, self.document.len_chars(), CaretStop::End);
                self.kill(caret..end, true, cx);
            }
            "EditorKillRegion" | "EditorKillRingSave" => self.kill(start..end, id == "EditorKillRegion", cx),
            "EditorDeleteToLineStart" | "EditorDeleteToLineEnd" => {
                let spans: Vec<_> = self.ranges().into_iter().map(|(a, b)| self.char_index(a)..self.char_index(b)).collect();
                let back = id == "EditorDeleteToLineStart";
                let edge =
                    |span: Range<usize>| if span.is_empty() { text_actions::to_line_edge(&self.document, span.start, back) } else { span };
                self.delete_at_carets(spans.into_iter().map(edge).collect(), cx);
            }
            // `HungryBackspaceAction` looks at the caret first, also where text after it is selected.
            "EditorHungryBackSpace" if caret == 0 && self.secondary.is_empty() => {}
            "EditorHungryBackSpace" => {
                let blank = |offset: usize| self.document.rope().get_char(offset).is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
                let all: Vec<_> = self.ranges().into_iter().map(|(a, b)| self.char_index(a)..self.char_index(b)).collect();
                if !all.iter().any(|span| span.is_empty() && span.start > 0 && blank(span.start - 1)) {
                    return self.other_action("EditorBackSpace", cx);
                }
                let back = |span: Range<usize>| {
                    if !span.is_empty() {
                        return span;
                    }
                    let start = (0..span.start).rev().find(|offset| !blank(*offset)).map_or(0, |offset| offset + 1);
                    if start == span.start { start.saturating_sub(1)..start } else { start..span.start }
                };
                self.delete_at_carets(all.into_iter().map(back).collect(), cx);
            }
            "EditorTranspose" => self.transpose(cx),
            "EditorStartNewLineBefore" if !self.one_line => self.start_line_before(cx),
            "EditorJoinLines" if !self.one_line => self.join_lines(cx),
            "EditorSplitLine" if !self.one_line => self.split_line(cx),
            "EditorDuplicateLines" if !self.one_line => self.duplicate_lines(cx),
            "ConvertIndentsToSpaces" | "ConvertIndentsToTabs" => {
                let range = if start == end { 0..self.document.len_chars() } else { start..end };
                self.convert_indents(range, id == "ConvertIndentsToTabs", cx);
            }
            "FillParagraph" if !self.one_line && self.document.syntax().is_none() => {
                if let Some((range, text, wrapped)) = text_actions::fill_paragraph(&self.document, caret, self.document.right_margin()) {
                    let caret = wrapped.unwrap_or_else(|| (caret.max(range.start) - range.start).min(text.chars().count()));
                    self.secondary.clear();
                    self.replace_at_carets(vec![Change { range, text, caret: Some(caret), selects: None }], false, cx);
                }
            }
            _ => {}
        }
        true
    }

    fn other_action(&mut self, id: &'static str, cx: &mut Context<Self>) -> bool {
        self.smart_action(id, cx) || {
            self.many_edit(id, "", cx);
            true
        }
    }

    /// Column mode's selection as one for each line, as they are in IntelliJ.
    pub(super) fn block_to_carets(&mut self) {
        let Some(block) = self.block() else { return };
        let line = self.caret.line;
        let span = |line| {
            [block.left, block.right].map(|column| {
                let at = crate::column::position(&self.document, line, column);
                Position { column: at.column.min(self.document.line_len(line)), ..at }
            })
        };
        let own = span(line);
        self.secondary = (block.first..=block.last).filter(|other| *other != line).map(|line| span(line).into()).collect();
        self.anchor = (own[0] != own[1]).then_some(own[0]);
        self.caret = own[1];
    }

    pub(super) fn delete_at_carets(&mut self, ranges: Vec<Range<usize>>, cx: &mut Context<Self>) {
        let changes = ranges.into_iter().map(|range| Change { range, text: String::new(), caret: Some(0), selects: None }).collect();
        self.replace_at_carets(changes, false, cx);
    }

    /// Puts text in the clipboard, after or before what the last such action put there if they touch, and deletes it.
    fn kill(&mut self, range: Range<usize>, remove: bool, cx: &mut Context<Self>) {
        if range.is_empty() {
            return;
        }
        let last = self.kill.take().filter(|kill| jolt_ui::clipboard::read(cx).as_ref() == Some(&kill.text));
        let text = self.document.text(range.start, range.end).replace("\r\n", "\n");
        // `KillRingSaveAction` doesn't call what it removes cut.
        let next = Kill { range: range.clone(), cut: remove && self.selection().is_none(), text };
        let old = last.as_ref().map(|kill| kill.text.clone());
        let kill = match last {
            Some(last) => last.merge(next),
            None => next,
        };
        let joined = old.filter(|old| kill.text.len() > old.len() && (kill.text.starts_with(old) || kill.text.ends_with(old)));
        jolt_ui::clipboard::write_joined(joined.as_deref(), kill.text.clone(), cx);
        self.end_sticky_selection(cx);
        if remove {
            self.secondary.clear();
            // What is selected stays so, but for what is cut.
            let edit = [(range.clone(), String::new())];
            let own = self.own_caret().moved(|at| crate::comments::follow(&edit, self.char_index(at), false));
            let mut after = (*self.document).clone();
            after.replace(range.start, range.end, "");
            let own = own.with_caret(range.start).moved(|at| {
                let (line, column) = after.position_of(at);
                Position { line, column }
            });
            self.edit_with_caret(range.start, range.end, String::new(), false, Some(own), cx);
        }
        self.kill = Some(kill);
    }

    fn transpose(&mut self, cx: &mut Context<Self>) {
        let spans: Vec<_> = self.ranges().into_iter().map(|(a, b)| self.char_index(a)..self.char_index(b)).collect();
        let changes: Vec<_> = if spans.iter().all(Range::is_empty) {
            let caret = |span: Range<usize>| {
                let (range, text, caret) = text_actions::transpose(&self.document, span.start).unwrap_or((span, String::new(), 0));
                Change { range, text, caret: Some(caret), selects: None }
            };
            spans.into_iter().map(caret).collect()
        } else if spans.len() > 1 && !spans.iter().any(Range::is_empty) {
            // Several selections change places, each going to the next one's.
            let mut texts: Vec<_> = spans.iter().map(|span| self.document.text(span.start, span.end)).collect();
            texts.rotate_right(1);
            let change = |(range, text): (_, String)| Change {
                range,
                caret: Some(text.chars().count()),
                selects: Some((0, text.chars().count() as isize)),
                text,
            };
            spans.into_iter().zip(texts).map(change).collect()
        } else {
            return;
        };
        let carets: Vec<_> = changes.iter().filter_map(|change| Some(change.range.start + change.caret?)).collect();
        if !self.replace_at_carets(changes, false, cx)
            && self.selection().is_none()
            && let Some((last, others)) = carets.split_last()
        {
            // Two equal characters: only the caret moves.
            self.secondary = others.iter().map(|caret| (self.position_of(*caret), self.position_of(*caret))).collect();
            self.set_caret(self.position_of(*last), false, cx);
        }
    }

    /// Each caret's line with the next, or a selection's lines.
    fn join_lines(&mut self, cx: &mut Context<Self>) {
        self.document.parse(Some(highlighting::PARSE_BUDGET));
        let (mut edits, mut carets) = (Vec::new(), Vec::new());
        let mut joined = 0;
        for (a, b) in self.ranges() {
            let selection = self.char_index(a)..self.char_index(b);
            let (first, last) =
                if a == b { (a.line, a.line + 1) } else { (a.line, b.line - usize::from(b.column == 0 && b.line > a.line)) };
            // `endLine >= document.getLineCount()`; and another caret's line may be done already.
            let join = if last > self.document.line_count() - 1 || first < joined {
                Default::default()
            } else {
                joined = last;
                crate::line_joining::join(&self.document, first, last, self.document.right_margin())
            };
            let shift: isize =
                edits.iter().map(|(range, text): &(Range<usize>, String)| text.chars().count() as isize - range.len() as isize).sum();
            // An end of the selection in what a joint replaces: the line break goes first, then the blanks behind it but a space;
            // without any, the space comes before the selection's start and after its end.
            let own = |offset: usize, is_start: bool| {
                let around = join.edits.iter().find(|(range, _)| !range.is_empty() && range.start <= offset && offset <= range.end);
                let Some((range, text)) = around else { return crate::comments::follow(&join.edits, offset, false) };
                let start = crate::comments::follow(&join.edits, range.start, false);
                let blanks =
                    |to: usize| self.document.text(range.start, to).chars().filter(|c| !matches!(c, '\r' | '\n')).collect::<String>();
                let (before, all) = (blanks(offset).chars().count(), blanks(range.end));
                match text.as_str() {
                    " " if all.is_empty() => start + usize::from(is_start),
                    " " if all.starts_with(' ') => start + before.min(1),
                    _ if offset == range.end => crate::comments::follow(&join.edits, offset, false),
                    _ => start,
                }
            };
            let ends = if a == b {
                [join.caret.unwrap_or_else(|| own(selection.start, true)); 2]
            } else {
                [own(selection.start, true), own(selection.end, false)]
            };
            carets.push(ends.map(|at| at.saturating_add_signed(shift)));
            edits.extend(join.edits);
        }
        let mut after = (*self.document).clone();
        for (range, text) in edits.iter().rev() {
            after.replace(range.start, range.end, text);
        }
        let position = |offset| {
            let (line, column) = after.position_of(offset);
            Position { line, column }
        };
        let carets = self.in_own_order(carets.into_iter().map(|[a, b]| (position(a), position(b)).into()).collect());
        let (range, text) = crate::line_actions::merged(&self.document, &edits).unwrap_or_default();
        if !self.replace_and_place(range, text, carets.clone(), false, cx) {
            let primary = carets.len() - 1;
            self.put_carets(carets, primary);
            self.move_caret(self.caret, cx);
        }
    }

    /// Enter with the caret staying where it is; from the indentation, a line before with the same.
    fn split_line(&mut self, cx: &mut Context<Self>) {
        self.document.parse(Some(highlighting::PARSE_BUDGET));
        let mut carets = self.carets();
        carets.sort_by_key(|own| own.selection());
        let settings = SmartKeysSettings::get(cx);
        let change = |own: CaretState| {
            // A caret past the end of its line counts as at the end.
            let at = self.in_text(own.caret);
            let own = own.moved(|at| self.char_index(at));
            let is_blank = self.document.line_slice(at.line, 0, at.column).chars().all(char::is_whitespace);
            // Enter goes to the next line, and the caret comes back.
            if self.overwriting && !is_blank {
                let range = own.selection().0..own.selection().1;
                return Change { range, text: String::new(), caret: Some(0), selects: None };
            }
            let selection = own.selection().0..own.selection().1;
            let before = self.document.line_slice(at.line, 0, at.column);
            if before.chars().all(char::is_whitespace) {
                // What is selected stays so, with its text.
                let start = own.caret - at.column;
                let added = at.column as isize + 1;
                let from = |offset: usize, shifts: bool| offset as isize - start as isize + if shifts { added } else { 0 };
                let selects = own.span().map(|(first, last)| (from(first, first >= start), from(last, last > start)));
                return Change { range: start..start, text: before + "\n", caret: Some(at.column), selects };
            }
            let enter = Code::new(&self.document, selection.clone(), settings).enter(selection.clone());
            // What Enter deletes before the caret, blanks, takes it along.
            let caret = selection.start.max(enter.range.start) - enter.range.start;
            let kept = enter.text.chars().take_while(|c| *c != '\n').count();
            // The marker of a caret that goes with the selection around it still says where it was.
            let caret = if own.is_inside() { own.caret - enter.range.start.min(own.caret) } else { caret.min(kept) };
            Change { range: enter.range, text: enter.text, caret: Some(caret), selects: None }
        };
        let mut changes: Vec<_> = carets.iter().map(|own| change(*own)).collect();
        let last_line = self.document.line_count() - 1;
        if self.overwriting && changes.iter().any(|change| change.text.is_empty() && self.position_of(change.range.end).line == last_line) {
            let end = self.document.len_chars();
            changes.push(Change { range: end..end, text: "\n".to_owned(), caret: None, selects: None });
        }
        if !self.replace_at_carets(changes, false, cx) && self.overwriting {
            let primary = self.own_caret();
            let primary = carets.iter().position(|own| *own == primary).unwrap_or(0);
            self.put_carets(carets.into_iter().map(|own| CaretState::at(own.caret)).collect(), primary);
            cx.notify();
        }
    }

    /// Enter at the line's start, then End on the blank line it leaves.
    fn start_line_before(&mut self, cx: &mut Context<Self>) {
        let settings = SmartKeysSettings::get(cx);
        let mut starts: Vec<_> = self.carets().iter().map(|own| self.document.char_index(own.caret.line, 0)).collect();
        starts.sort_unstable();
        let indent = |start: usize| {
            let mut after = (*self.document).clone();
            after.replace(start, start, "\n");
            after.parse(Some(highlighting::PARSE_BUDGET));
            settings.smart_end.then(|| Code::new(&after, start..start, settings).line_end(start)).flatten().map(|edit| edit.text)
        };
        let changes: Vec<_> = starts
            .into_iter()
            .map(|start| {
                let indent = indent(start).unwrap_or_default();
                let caret = Some(indent.chars().count());
                Change { range: start..start, text: indent + "\n", caret, selects: None }
            })
            .collect();
        self.replace_at_carets(changes, false, cx);
    }

    fn duplicate_lines(&mut self, cx: &mut Context<Self>) {
        let mut carets = self.carets();
        carets.sort_by_key(|caret| caret.selection());
        let changes: Vec<_> = carets
            .into_iter()
            .map(|own| {
                let (a, b) = own.selection();
                let (first, last) = self.layout.folds.joined_lines(&self.document, crate::line_actions::lines((a, b)));
                let (start, ends) = (self.document.char_index(first, 0), last + 1 == self.document.line_count());
                let end = if ends { self.document.len_chars() } else { self.document.char_index(last + 1, 0) };
                let copied = self.document.text(start, end);
                let length = copied.chars().count();
                let first = usize::from(ends);
                // The caret goes as far as the selection.
                let caret = first + self.char_index(own.caret) - start;
                let text = if ends { format!("\n{copied}") } else { copied };
                Change {
                    range: end..end,
                    text,
                    caret: Some(caret),
                    selects: own.selects().then_some((first as isize, (first + length) as isize)),
                }
            })
            .collect();
        self.replace_at_carets(changes, false, cx);
    }

    /// `ToggleCaseAction`: what is selected, or what Extend Selection first selects, at every caret in one direction.
    pub(super) fn toggle_case(&mut self, cx: &mut Context<Self>) {
        self.document.parse(Some(highlighting::PARSE_BUDGET));
        self.block_to_carets();
        let settings = SmartKeysSettings::get(cx);
        let (asides, in_tab) = (self.columns_past_ends(), self.in_tab());
        let mut ranges: Vec<_> = self
            .carets()
            .into_iter()
            .map(|own| {
                let own = own.moved(|at| self.char_index(at));
                let range = own.span().map_or_else(
                    || {
                        let word = crate::extend_selection::extended(&self.document, own.caret, own.caret..own.caret, &settings);
                        self.layout.folds.whole(word)
                    },
                    |(start, end)| start..end,
                );
                (range, own)
            })
            .collect();
        ranges.sort_by_key(|(range, _)| range.start);
        ranges.dedup_by(|next, last| next.0.start < last.0.end);
        let doc = &self.document;
        let lower = ranges.iter().any(|(range, _)| crate::line_actions::in_case(doc, range, true) != doc.text(range.start, range.end));
        let mut carets = Vec::new();
        let mut added = 0isize;
        let edits: Vec<_> = ranges
            .into_iter()
            .map(|(range, own)| {
                let text = crate::line_actions::in_case(doc, &range, lower);
                let start = range.start.saturating_add_signed(added);
                added += text.chars().count() as isize - range.len() as isize;
                let end = range.end.saturating_add_signed(added);
                // The caret stays where it is, also before what is selected.
                carets.push(CaretState::selecting((start, end), (own.caret + start).saturating_sub(range.start).min(end)).staying_as(own));
                (range, text)
            })
            .collect();
        let Some((range, text)) = crate::line_actions::merged(doc, &edits) else { return };
        let mut after = (**doc).clone();
        after.replace(range.start, range.end, &text);
        let position = |offset| {
            let (line, column) = after.position_of(offset);
            Position { line, column }
        };
        let carets = self.in_own_order(carets.into_iter().map(|caret| caret.moved(position)).collect());
        if !self.replace_and_place(range, text, carets.clone(), false, cx) {
            // Nothing to change is selected all the same.
            let primary = carets.len() - 1;
            self.put_carets(carets, primary);
            self.move_caret(self.caret, cx);
        }
        self.put_past_ends(&asides, cx);
        self.set_in_tab(in_tab);
    }

    fn convert_indents(&mut self, range: Range<usize>, tabs: bool, cx: &mut Context<Self>) {
        let edits = text_actions::convert_indents(&self.document, range, tabs);
        let Some((range, text)) = crate::line_actions::merged(&self.document, &edits) else {
            return self.information_hint("All lines already have requested indentation", cx);
        };
        // A selection's end in what changes of the indentation goes to the start of that, a caret stays where it can.
        let moved = |at: Position, selected: bool| {
            let Some((range, new)) = edits.iter().find(|(range, _)| range.start == self.document.char_index(at.line, 0)) else { return at };
            let old: Vec<char> = self.document.text(range.start, range.end).chars().collect();
            let new: Vec<char> = new.chars().collect();
            // `DocumentImpl.replaceString`: without what both start or end with.
            let same = old.iter().zip(&new).take_while(|(old, new)| old == new).count();
            let rest = old[same..].iter().rev().zip(new[same..].iter().rev()).take_while(|(old, new)| old == new).count();
            let (old_end, new_end) = (old.len() - rest, new.len() - rest);
            Position {
                column: if at.column <= same {
                    at.column
                } else if at.column >= old_end {
                    at.column - old_end + new_end
                } else if selected {
                    same
                } else {
                    at.column.min(new_end)
                },
                ..at
            }
        };
        let follow = |own: CaretState| match own.span() {
            Some((start, end)) => CaretState::selecting((moved(start, true), moved(end, true)), moved(own.caret, false)).staying_as(own),
            None => CaretState::at(moved(own.caret, false)),
        };
        let carets = self.carets().into_iter().map(follow).collect();
        self.replace_and_place(range, text, carets, false, cx);
        // `hint.text.changed.indentation.in`, whose choice leaves the number out.
        self.information_hint(if edits.len() == 1 { "Changed indentation in line" } else { "Changed indentation in lines" }, cx);
    }

    /// The actions that only move carets or change what is selected.
    fn caret_action(&mut self, id: &str, extend: bool, cx: &mut Context<Self>) -> bool {
        match id {
            "EditorForwardParagraph" | "EditorBackwardParagraph" => {
                self.block_to_carets();
                let target = |caret: Position| {
                    self.position_of(if id == "EditorForwardParagraph" {
                        text_actions::next_paragraph(&self.document, caret.line)
                    } else {
                        text_actions::previous_paragraph(&self.document, caret.line, caret.column)
                    })
                };
                let secondary = self.secondary.iter().map(|&(a, b)| {
                    let to = target(b);
                    if extend { (a, to) } else { (to, to) }
                });
                let (secondary, to) = (secondary.collect(), target(self.caret));
                self.secondary = secondary;
                self.set_caret(to, extend, cx);
                self.merge_carets();
            }
            "EditorAddCaretPerSelectedLine" => self.add_carets_to_line_ends(cx),
            // `selectEntireLines`: from the selection's first line through the one it ends in, or only the caret's.
            "EditorSelectLine" | "EditorSelectSingleLineAtCaret" => {
                let single = id == "EditorSelectSingleLineAtCaret";
                let lines = |(a, b): Span| {
                    let first = if single { b.line } else { a.line };
                    (self.line_range(first).0, self.line_range(b.line).1)
                };
                let own = self.selection().filter(|_| !single).unwrap_or((self.caret, self.caret));
                let ((start, end), secondary) = (lines(own), self.secondary.iter().map(|(a, b)| lines((*a.min(b), *a.max(b)))).collect());
                self.secondary = secondary;
                self.anchor = Some(if single { end } else { start });
                self.move_caret(if single { start } else { end }, cx);
                self.merge_carets();
            }
            "EditorSwapSelectionBoundaries" => {
                let own = self.own_caret();
                if let Some((start, end)) = own.span() {
                    // From where the caret was.
                    self.sticky_start = self.sticky_start.map(|_| own.caret);
                    self.move_to(own.with_caret(if own.caret == start { end } else { start }), cx);
                }
            }
            "EditorMoveToPageTop" | "EditorMoveToPageBottom" => {
                let line_height = self.metrics(cx).line_height_px();
                let height = self.painted.get().size.height;
                // The first or last row that is wholly in view.
                let row = if id == "EditorMoveToPageTop" {
                    (self.scroll.y / line_height).ceil()
                } else {
                    ((self.scroll.y + height) / line_height).floor() - 1.
                };
                let to = self.caret_on_row(row.max(0.) as usize, cx);
                // `moveCaretPageTop` doesn't scroll.
                self.without_scrolling(|this| this.set_caret(to, extend, cx));
            }
            _ => return false,
        }
        // Up and Down go on in the new place's column.
        self.desired_x = None;
        true
    }

    /// The caret's column on another row of the view.
    fn caret_on_row(&self, row: usize, cx: &App) -> Position {
        let view = self.projection(cx);
        let (document, caret) = (view.as_ref().map_or(&self.document, |view| &view.doc), self.shown_caret(view.as_deref()));
        let line = row.min(document.line_count() - 1);
        let line = view.as_ref().map_or(line, |view| view.text_row(line));
        let to = Position { line, column: caret.column.min(document.line_len(line)) };
        view.as_ref().map_or(to, |view| view.logical(to))
    }

    fn scroll_action(&mut self, id: &str, extend: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let line_height = self.metrics(cx).line_height_px();
        match id {
            // Also with "minimize editor scrolling", which keeps a visible caret where it is.
            "EditorScrollToCenter" => self.center_caret(cx),
            "EditorScrollTop" => {
                self.begin_scroll();
                self.scroll.y = px(0.);
            }
            "EditorScrollBottom" => self.scroll_to_center(self.position_of(self.document.len_chars()), cx),
            "EditorScrollUp" => self.scroll.y -= line_height,
            "EditorScrollDown" => self.scroll.y += line_height,
            // `getSpaceWidth`.
            "EditorScrollLeft" => self.scroll.x -= px(self.metrics(cx).space_width),
            "EditorScrollRight" => self.scroll.x += px(self.metrics(cx).space_width),
            // `moveCaretRelativelyAndScroll`: the caret stays where it is in the view.
            "EditorMoveUpAndScroll" | "EditorMoveDownAndScroll" => {
                let row = |this: &Self, cx: &App| this.shown_caret(this.projection(cx).as_deref()).line as f32;
                let (from, scroll) = (row(self, cx), self.scroll.y);
                let step = format!(
                    "Editor{}{}",
                    if id == "EditorMoveUpAndScroll" { "Up" } else { "Down" },
                    if extend { "WithSelection" } else { "" }
                );
                self.perform_action(&PerformAction { id: step.into() }, window, cx);
                self.scroll.y = scroll + (row(self, cx) - from) * line_height;
            }
            _ => return false,
        }
        self.clamp_scroll(cx);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kills_that_touch_join() {
        let kill = |range, cut, text: &str| Kill { range, cut, text: text.into() };
        let joined = |a: Kill, b: Kill| a.merge(b).text;
        assert_eq!(joined(kill(3..5, true, "ab"), kill(3..6, true, "cde")), "abcde");
        assert_eq!(joined(kill(3..5, true, "ab"), kill(1..3, true, "xy")), "xyab");
        assert_eq!(joined(kill(3..5, false, "ab"), kill(5..6, false, "c")), "abc");
        assert_eq!(joined(kill(3..5, true, "ab"), kill(9..10, true, "c")), "c");
    }

    /// The reference's text and carets (`CARET:START-END`) after an action, with the caret at the second offset and what is
    /// between them selected.
    #[gpui::test]
    fn leave_what_the_reference_does(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let window = cx.add_window(|window, cx| Editor::new(Arc::new(Document::from_text("")), window, cx));
        let mut after = |id: &str, text: &str, from, to| {
            let perform = |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
                editor.set_text(text, 0, cx);
                editor.select_range(from, to, cx);
                let carets = editor.perform_all(&[id.to_owned()], window, cx);
                let carets: Vec<_> = carets.iter().map(|[_, at, start, end]| format!("{at}:{start}-{end}")).collect();
                (editor.text(), carets.join(" "))
            };
            window.update(cx, perform).unwrap()
        };
        for (id, text, from, to, changed, carets) in [
            ("SelectNextOccurrence", "one two. Three!\n\n\nFour", 3, 3, "one two. Three!\n\n\nFour", "3:0-3"),
            (
                "SelectNextOccurrence",
                "fooBar foo_bar (x [y])\n    foo\n\n        BAR\n\tq\n",
                21,
                21,
                "fooBar foo_bar (x [y])\n    foo\n\n        BAR\n\tq\n",
                "21:21-21",
            ),
            (
                "SelectAllOccurrences",
                "fooBar foo_bar (x [y])\n    foo\n\n        BAR\n\tq\n",
                21,
                21,
                "fooBar foo_bar (x [y])\n    foo\n\n        BAR\n\tq\n",
                "21:21-21",
            ),
            ("EditorNextWord", "é😀 日本\u{301}\n\t😀", 2, 3, "é😀 日本\u{301}\n\t😀", "6:6-6"),
            ("EditorDeleteToWordStart", "é😀 日本\u{301}\n\t😀", 6, 6, "é😀 \n\t😀", "3:3-3"),
            ("EditorToggleCase", "é😀 日本\u{301}\n\t😀", 4, 4, "é😀 日本\u{301}\n\t😀", "4:3-6"),
            ("EditorHungryBackSpace", "one two. Three!\n\n\nFour", 19, 0, "one two. Three!\n\n\nFour", "0:0-19"),
            ("EditorCodeBlockStart", "one two. Three!\n\n\nFour", 17, 18, "one two. Three!\n\n\nFour", "18:17-18"),
            (
                "EditorTranspose",
                "fooBar foo_bar (x [y])\n    foo\n\n        BAR\n\tq\n",
                2,
                2,
                "fooBar foo_bar (x [y])\n    foo\n\n        BAR\n\tq\n",
                "3:3-3",
            ),
            ("EditorJoinLines", "\n\n\n\n    line 1\nl 2\n", 3, 3, "\n\n\nline 1\nl 2\n", "3:3-3"),
            ("EditorJoinLines", "\n\n\n\n    line 1\nl 2\n", 9, 0, "line 1\nl 2\n", "1:0-1"),
            (
                "EditorJoinLines",
                "fooBar foo_bar (x [y])\n    foo\n\n        BAR\n\tq\n",
                24,
                0,
                "fooBar foo_bar (x [y]) foo\n\n        BAR\n\tq\n",
                "23:0-23",
            ),
            ("EditorJoinLines", "one two. Three!\n\n\nFour", 15, 22, "one two. Three! Four", "20:16-20"),
            (
                "ConvertIndentsToTabs",
                "fooBar foo_bar (x [y])\n    foo\n\n        BAR\n\tq\n",
                27,
                34,
                "fooBar foo_bar (x [y])\n    foo\n\n\t\tBAR\n\tq\n",
                "34:27-32",
            ),
            ("EditorUnSelectWord", "one two. Three!\n\n\nFour", 8, 15, "one two. Three!\n\n\nFour", "15:15-15"),
            ("EditorUnSelectWord", "b\na\nb\nb\nc\na", 5, 11, "b\na\nb\nb\nc\na", "11:11-11"),
        ] {
            assert_eq!(after(id, text, from, to), (changed.into(), carets.into()), "{id} in {text:?} at {from}-{to}");
        }
        // In IntelliJ the first throws an exception, and the second selects two lines more.
        assert_eq!(after("EditorUniqueLines", "a\nb\na\nb", 0, 7), ("a\nb".into(), "3:0-3".into()));
        assert_eq!(after("EditorUniqueLines", "a\na\na\nb\nc\nd", 0, 5), ("a\nb\nc\nd".into(), "2:0-2".into()));
        let mut both = |text: &str, from, to| {
            let perform = |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
                editor.set_text(text, 0, cx);
                editor.select_range(from, to, cx);
                editor.perform_all(&["EditorSplitLine".to_owned(), "EditorToggleCase".to_owned()], window, cx);
                (editor.text(), editor.caret_offset())
            };
            window.update(cx, perform).unwrap()
        };
        // Split Line leaves the caret before what is selected, and changing the case leaves it there.
        assert_eq!(both("foo\nb", 5, 0), ("\nFOO\nB".into(), 0));
    }
}
