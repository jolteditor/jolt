// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/TrailingSpacesStripper.java
// - platform/platform-api/src/com/intellij/openapi/fileEditor/TrailingSpacesOptionsProvider.java
// - platform/core-impl/src/com/intellij/openapi/editor/impl/StripTrailingSpacesUtil.java
// - platform/core-impl/src/com/intellij/openapi/editor/impl/LineSet.java (the flags of modified lines)

//! What saving a file does to its text first: trailing spaces, blank lines and a line break at its end.

use std::ops::Range;

use jolt_ui::popup_menu::ActionTexts;

use super::*;
use crate::settings::{GeneralSettings, OnSaveSettings, StripSpaces};

/// The lines changed since the last save, as ranges in order that don't touch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ChangedLines(Vec<Range<usize>>);

impl ChangedLines {
    /// The lines `first..=last` became `inserted` line breaks' worth of lines.
    pub fn changed(&mut self, first: usize, last: usize, inserted: usize) {
        let end = first + inserted + 1;
        let moved = |line: usize| line - (last + 1) + end;
        let mut lines = Vec::with_capacity(self.0.len() + 1);
        for range in &self.0 {
            if range.start < first {
                lines.push(range.start..range.end.min(first));
            }
            if range.end > last + 1 {
                lines.push(moved(range.start.max(last + 1))..moved(range.end));
            }
        }
        lines.push(first..end);
        lines.sort_unstable_by_key(|range| range.start);
        self.0.clear();
        for range in lines {
            match self.0.last_mut().filter(|before| before.end >= range.start) {
                Some(before) => before.end = before.end.max(range.end),
                None => self.0.push(range),
            }
        }
    }

    pub fn contains(&self, line: usize) -> bool {
        let at = self.0.partition_point(|range| range.end <= line);
        self.0.get(at).is_some_and(|range| range.contains(&line))
    }

    /// `clearLineModificationFlagsExcept`.
    fn keep(&mut self, lines: &[usize]) {
        let mut kept: Vec<_> = lines.iter().copied().filter(|line| self.contains(*line)).map(|line| line..line + 1).collect();
        kept.sort_unstable_by_key(|range| range.start);
        kept.dedup();
        self.0 = kept;
    }
}

/// The trailing spaces of the lines that `strips`, but not those before a caret on the line, nor those in a string that goes
/// on unless `in_strings`.
fn trailing_spaces(
    document: &Document,
    strips: impl Fn(usize) -> bool,
    in_strings: bool,
    carets: &[Position],
) -> Vec<(Range<usize>, String)> {
    let mut found = Vec::new();
    for line in (0..document.line_count()).filter(|line| strips(*line)) {
        let text = document.line(line);
        let start = text.trim_end_matches([' ', '\t']).chars().count();
        let end = document.line_len(line);
        if start == end || carets.iter().any(|caret| caret.line == line && caret.column > start) {
            continue;
        }
        let range = document.char_index(line, start)..document.char_index(line, end);
        let in_string = || {
            // Only for this, as many files may be saved at once.
            document.parse(None);
            let literals = document.literals(range.end..(range.end + 1).min(document.len_chars()));
            let is_around = |literal: &Range<usize>| literal.start < range.end && range.end < literal.end;
            literals.iter().any(|(literal, kind)| *kind == jolt_syntax::Literal::String && is_around(literal))
        };
        if in_strings || !in_string() {
            found.push((range, String::new()));
        }
    }
    found
}

/// `removeTrailngBlankLines`: all but the first line break, or that and the last one, after the text.
fn blank_lines(document: &Document, keep_last: bool) -> Option<Range<usize>> {
    let (text, length) = (document.rope(), document.len_chars());
    let mut after = length;
    while after > 0 && matches!(text.char(after - 1), ' ' | '\t' | '\r' | '\n') {
        after -= 1;
    }
    let first = (after..length).find(|at| text.char(*at) == '\n').filter(|at| *at > 0)?;
    let last = (first..length).rev().find(|at| text.char(*at) == '\n').filter(|_| keep_last).unwrap_or(length);
    Some(first..last)
}

impl Editor {
    /// Whether a save has something to do to a text that isn't changed otherwise: spaces kept because of the caret.
    pub fn has_spaces_to_strip(&self) -> bool {
        self.strip_later
    }

    /// What is asked for the file goes over the settings (`TrailingSpacesStripper.getOptions`).
    fn on_save(&self, cx: &App) -> OnSaveSettings {
        let (settings, style) = (GeneralSettings::get(cx).on_save, self.document.code_style());
        OnSaveSettings {
            strip: match style.strips_spaces {
                Some(true) => StripSpaces::Whole,
                Some(false) => StripSpaces::None,
                None => settings.strip,
            },
            ensure_line_break: style.ensures_line_break.unwrap_or(settings.ensure_line_break),
            ..settings
        }
    }

    /// Changes the text as the options say before it is saved. `active`: a caret keeps the spaces before it.
    pub fn prepare_to_save(&mut self, active: bool, cx: &mut Context<Self>) {
        let settings = self.on_save(cx);
        self.strip_later = false;
        let carets: Vec<_> = if active && settings.keep_spaces_on_caret_line { self.all_carets().collect() } else { Vec::new() };
        // `ENFORCED_REMOVAL` where it is asked for the file.
        let enforced = self.document.code_style().strips_spaces == Some(true);
        // Two spaces are a line break in Markdown (`MarkdownSettings.isStripTrailingSpacesOnSave`, off).
        let markdown = self.document.syntax().is_some_and(|syntax| syntax.language().name == "markdown");
        let strips = settings.strip != StripSpaces::None && (enforced || !markdown);
        if strips {
            let all = settings.strip == StripSpaces::Whole;
            let spaces = trailing_spaces(&self.document, |line| all || self.changed_lines.contains(line), enforced, &carets);
            self.edit_transparently(spaces, cx);
        }
        if settings.remove_blank_lines
            && let Some(range) = blank_lines(&self.document, settings.ensure_line_break)
        {
            self.edit_transparently(vec![(range, String::new())], cx);
        }
        let line = self.document.line_count() - 1;
        let length = self.document.line_len(line);
        if settings.ensure_line_break && length > 0 {
            let (start, end) = (self.document.char_index(line, 0), self.document.char_index(line, length));
            let blank = self.document.line(line).trim().is_empty() && strips && !carets.iter().any(|caret| caret.line == line);
            self.edit_transparently(vec![if blank { (start..end, String::new()) } else { (end..end, "\n".into()) }], cx);
        }
    }

    /// The text is what the file has now.
    pub fn saved(&mut self, active: bool, cx: &App) {
        // The lines whose spaces a caret kept are stripped the next time.
        let kept = active && self.on_save(cx).strip == StripSpaces::Changed && !self.has_virtual_space(cx);
        let lines: Vec<_> = if kept { self.all_carets().map(|caret| caret.line).collect() } else { Vec::new() };
        let trailing = |line: &usize| self.document.line(*line).ends_with([' ', '\t']);
        let lines: Vec<_> = lines.into_iter().filter(trailing).collect();
        self.changed_lines.keep(&lines);
        self.strip_later = !lines.is_empty();
    }

    fn all_carets(&self) -> impl Iterator<Item = Position> + '_ {
        self.secondary.iter().map(|span| span.1).chain([self.caret])
    }

    /// `runUndoTransparentAction`: a change that is undone together with the one before it. Neither the carets nor the
    /// view move.
    fn edit_transparently(&mut self, edits: Vec<(Range<usize>, String)>, cx: &mut Context<Self>) {
        let Some((range, text)) = crate::line_actions::merged(&self.document, &edits) else { return };
        self.edit_beneath(range, text, |line| line, true, cx);
    }

    /// What changes next is undone together with the last change.
    pub fn join_next_step(&mut self) {
        self.joins_step = Some(self.undo.len());
    }

    /// `reloadFromDisk`: takes the text that the file has now, as a change that can be undone. The carets stay on their
    /// lines, wherever these went (`CaretImpl`'s `translateLineViaDiff`), and the view where it is.
    pub fn reload(&mut self, new: &Document, cx: &mut Context<Self>) {
        let name = ActionTexts::message("messages.UIBundle", "file.cache.conflict.action", &[], cx);
        let is_changed = !self.document.same_text(new);
        self.in_named_command(name, |this| this.take_contents(new, cx));
        if is_changed && let Some(step) = self.undo.last_mut() {
            step.asks = true;
        }
    }

    /// Has the text of `new`, and what is known of its file; the carets stay on their lines, wherever these went.
    pub fn take_contents(&mut self, new: &Document, cx: &mut Context<Self>) {
        let document = std::sync::Arc::make_mut(&mut self.document);
        (document.format, document.detected, document.misread) = (new.format, new.detected, new.misread.clone());
        self.take_text(&new.contents(), cx);
        self.changed_lines.keep(&[]);
        self.strip_later = false;
        cx.notify();
    }

    /// Has the text `new`, of which only the part that differs is a change; the carets stay on their lines, too.
    pub fn take_text(&mut self, new: &str, cx: &mut Context<Self>) {
        let old = self.document.contents();
        if old != new {
            let hunks = crate::line_status::compute(&old, new);
            let (range, text) = difference(&old, new);
            self.edit_beneath(range, text.to_owned(), |line| line_after(line, &hunks), false, cx);
        }
    }

    /// `Document.setText`: the whole text as one change. The carets stay on their lines, wherever these went, and the view
    /// where it is.
    pub(super) fn replace_whole_text(&mut self, new: &str, cx: &mut Context<Self>) {
        let hunks = crate::line_status::compute(&self.document.contents(), new);
        self.edit_beneath(0..self.document.len_chars(), new.to_owned(), |line| line_after(line, &hunks), false, cx);
    }

    /// Changes the text without moving the view; `line_after` says where the carets' lines are afterwards.
    fn edit_beneath(
        &mut self,
        range: Range<usize>,
        text: String,
        line_after: impl Fn(usize) -> usize,
        transparent: bool,
        cx: &mut Context<Self>,
    ) {
        let mut after = (*self.document).clone();
        after.replace(range.start, range.end, &text);
        let past_end = self.has_virtual_space(cx);
        let stay = |at: Position| {
            let was = at;
            let at = Position { line: line_after(at.line), ..at };
            let line = at.line.min(after.line_count() - 1);
            let end = after.line_len(line);
            // Spaces that are stripped leave the caret in its column where it may be past the line's end.
            let column =
                if past_end { crate::column::position(&after, line, crate::column::logical(&self.document, was)).column } else { end };
            Position { line, column: if line < at.line { end } else { at.column.min(end.max(column)) } }
        };
        let others: Vec<_> = self.other_carets().into_iter().map(|own| own.moved(stay)).collect();
        let own = self.own_caret().moved(stay);
        let (scroll, preferred, reveal) = (self.scroll, self.desired_x, self.reveal_column);
        let (steps, programmatic) = (self.undo.len(), std::mem::replace(&mut self.programmatic, true));
        let before = self.undo.last().and_then(|edit| edit.command);
        self.edit_with_caret(range.start, range.end, text, false, Some(own), cx);
        self.programmatic = programmatic;
        self.put_other_carets(others);
        if let Some(edit) = self.undo.get_mut(steps..).and_then(|edits| edits.last_mut()) {
            if transparent {
                edit.transparent = steps > 0;
                edit.command = before;
            }
        }
        (self.scroll, self.desired_x, self.reveal_column) = (scroll, preferred, reveal);
        self.clamp_scroll(cx);
    }
}

/// The part of the old text that differs, in characters, and what is there in the new one.
fn difference<'a>(old: &str, new: &'a str) -> (Range<usize>, &'a str) {
    let same = |pair: &(char, char)| pair.0 == pair.1;
    let prefix: usize = old.chars().zip(new.chars()).take_while(same).map(|(char, _)| char.len_utf8()).sum();
    let start = old[..prefix].chars().count();
    let (old, new) = (&old[prefix..], &new[prefix..]);
    let suffix: usize = old.chars().rev().zip(new.chars().rev()).take_while(same).map(|(char, _)| char.len_utf8()).sum();
    (start..start + old[..old.len() - suffix].chars().count(), &new[..new.len() - suffix])
}

/// `DocumentLineDiff.translateLine`.
fn line_after(line: usize, hunks: &[crate::line_status::LineStatusRange]) -> usize {
    crate::line_status::translate_line(line, hunks).unwrap_or_else(|hunk| (hunk.line1 + line - hunk.vcs_line1).min(hunk.line2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn undoing_a_reload_asks(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let document = std::sync::Arc::new(Document::from_text("one\n"));
        let window = cx.add_window(|window, cx| Editor::new(document, window, cx));
        let run = |editor: &mut Editor, window: &mut gpui::Window, cx: &mut Context<Editor>| {
            editor.reload(&Document::from_text("two\n"), cx);
            editor.type_text("x", window, cx);
            editor.undo(cx);
            assert_eq!(editor.text(), "two\n");
            // This one waits for an answer.
            editor.undo(cx);
            assert_eq!((editor.text(), editor.asks_to_undo_reload(false, cx)), ("two\n".to_owned(), true));
            editor.undo_or_redo(false, cx);
            assert_eq!((editor.text(), editor.asks_to_undo_reload(true, cx)), ("one\n".to_owned(), true));
        };
        window.update(cx, run).unwrap();
    }

    #[test]
    fn lines_after_a_reload() {
        assert_eq!(difference("aébc", "aéXc"), (2..3, "X"));
        assert_eq!(difference("aa", "aaa"), (2..2, "a"));
        assert_eq!(difference("", "x"), (0..0, "x"));
        let hunks = crate::line_status::compute("a\nb\nc\nd\ne\n", "x\ny\na\nb\nd\nE\n");
        assert_eq!([0, 1, 2, 3, 4].map(|line| line_after(line, &hunks)), [2, 3, 4, 4, 5]);
    }

    #[test]
    fn changed_lines_follow_the_text() {
        let mut lines = ChangedLines::default();
        lines.changed(2, 2, 0);
        lines.changed(5, 5, 1);
        assert_eq!(lines.0, [2..3, 5..7]);
        // A line break above moves them, and joins what touches.
        lines.changed(0, 0, 1);
        assert_eq!(lines.0, [0..2, 3..4, 6..8]);
        lines.changed(3, 6, 0);
        assert_eq!(lines.0, [0..2, 3..5]);
        assert!(lines.contains(4) && !lines.contains(2) && !lines.contains(5));
        lines.keep(&[4, 2]);
        assert_eq!(lines.0, [4..5]);
    }

    #[test]
    fn only_blanks_at_the_end_of_lines_are_stripped() {
        let mut document = Document::from_text("a  \nlet b = \"  \n\"; \t\n    \n c ");
        document.set_language(jolt_util::machine_path::MachinePath::new("a.rs"));
        document.parse(None);
        let at = |line, column| Position { line, column };
        let ranges = |carets: &[Position]| {
            let spaces = trailing_spaces(&document, |line| line != 0, false, carets);
            spaces.into_iter().map(|(range, _)| range).collect::<Vec<_>>()
        };
        assert_eq!(ranges(&[]), [18..20, 21..25, 28..29]);
        // Spaces only after the caret go.
        assert_eq!(ranges(&[at(3, 2), at(2, 2), at(4, 2)]), [18..20, 28..29]);
    }

    #[test]
    fn blank_lines_at_the_end_go() {
        let range = |text, keep| blank_lines(&Document::from_text(text), keep);
        assert_eq!(range("a\n\n \n", false), Some(1..5));
        assert_eq!(range("a\n\n \n", true), Some(1..4));
        assert_eq!(range("a", true), None);
    }
}
