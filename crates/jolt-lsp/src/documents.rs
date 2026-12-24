// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/documentSync/LspDocumentSyncManager.kt
// - platform/lsp-impl/src/impl/documentSync/LspDidChangeUtil.kt
// - platform/lsp-impl/src/impl/features/highlighting/LspPublishDiagnosticsCache.kt
// - platform/lsp-impl/src/impl/features/highlightingCommon/LspCachedHighlighting.kt

//! The files open in a server: their text as the server knows it, and what it said about them.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use lsp_types::{Diagnostic, DiagnosticSeverity, TextDocumentContentChangeEvent};
use ropey::Rope;

use crate::checked_text::CheckedText;
use crate::position::{to_position, to_range};

/// Something a server said about a part of a file (`LspCachedHighlighting`), at character offsets
/// that follow the edits since.
#[derive(Debug, Clone, PartialEq)]
pub struct Highlighting<T> {
    pub range: Range<usize>,
    pub info: T,
    /// Whether `info` is about the file as last saved, so that places in it are of that text.
    pub is_of_saved_text: bool,
}

/// How many answers about a file's text are kept: one for each letter typed after a dot, and more.
const MOST_RECEIVED: usize = 12;

/// The diagnostics that a server had for a text: those it sent, and those it was asked for.
struct Received {
    text: Rope,
    diagnostics: Vec<Highlighting<Diagnostic>>,
    pulled: Vec<Highlighting<Diagnostic>>,
}

#[derive(Clone)]
pub(crate) struct OpenDocument {
    pub text: Rope,
    pub version: i32,
    pub diagnostics: Vec<Highlighting<Diagnostic>>,
    /// Those that the server was asked for, which are about the current text.
    pub pulled: Vec<Highlighting<Diagnostic>>,
    /// The same as they came.
    report: Vec<Diagnostic>,
    /// What the server calls that report, to be told if it is still right (`fileToResultIds`).
    pub result_id: Option<String>,
    /// The text last saved.
    saved: CheckedText,
    /// The text that the diagnostics of a check of the saved files are for: the one last saved, or
    /// the one before until the new check has answered.
    checked: CheckedText,
    /// Whether a check that runs has sent what was known already. That may be the last check's, sent
    /// again, or its own answer, which only its end tells.
    maybe_answered: bool,
    /// The last check's diagnostics as they were sent.
    of_check: Vec<Diagnostic>,
    /// Those of them that a fix has solved, each with the text before it.
    solved: Vec<(Diagnostic, Rope)>,
    /// The last diagnostics that came, for when the text is one of theirs again.
    received: VecDeque<Arc<Received>>,
}

impl OpenDocument {
    pub fn new(text: Rope) -> Self {
        let saved = CheckedText::new(text.clone());
        Self {
            text,
            version: 0,
            diagnostics: Vec::new(),
            pulled: Vec::new(),
            report: Vec::new(),
            result_id: None,
            checked: saved.clone(),
            saved,
            maybe_answered: false,
            of_check: Vec::new(),
            solved: Vec::new(),
            received: VecDeque::new(),
        }
    }

    /// The file on the disk has another text.
    pub fn set_saved_text(&mut self, saved: Rope) {
        self.saved = CheckedText::replaced(saved, &self.text);
        self.checked = self.saved.clone();
    }

    /// The text is now the file's on the disk.
    pub fn saved(&mut self) {
        self.maybe_answered = false;
        self.saved = CheckedText::new(self.text.clone());
        if self.of_check.is_empty() {
            self.checked = self.saved.clone();
        }
    }

    /// The last check that ran has ended. Returns whether that changed the diagnostics.
    pub fn check_ended(&mut self) -> bool {
        if !std::mem::take(&mut self.maybe_answered) {
            return false;
        }
        self.checked = self.saved.clone();
        let had_solved = !std::mem::take(&mut self.solved).is_empty();
        let before = std::mem::take(&mut self.diagnostics);
        self.diagnostics = before.iter().filter_map(|found| self.placed(found.info.clone(), found.is_of_saved_text)).collect();
        had_solved || self.diagnostics != before
    }

    /// The diagnostics to show: without those that a fix has solved, as a check tells only after the
    /// next save, and the hints about them.
    pub fn unsolved(&self) -> Vec<Highlighting<Diagnostic>> {
        let is_solved = |found: &Highlighting<Diagnostic>| {
            let range = found.info.range;
            found.is_of_saved_text
                && self.solved.iter().any(|(solved, _)| {
                    solved == &found.info
                        || found.info.severity == Some(DiagnosticSeverity::HINT)
                            && (range.start < solved.range.end && solved.range.start < range.end
                                || found.info.related_information.iter().flatten().any(|related| related.location.range == solved.range))
                })
        };
        let sent = self.diagnostics.iter().filter(|found| !is_solved(found));
        // `getPulledDiagnosticsAndQuickFixes`
        let is_sent =
            |pulled: &Highlighting<Diagnostic>| self.diagnostics.iter().any(|sent| sent.range == pulled.range && sent.info == pulled.info);
        sent.chain(self.pulled.iter().filter(|pulled| !is_sent(pulled))).cloned().collect()
    }

    /// A diagnostic with its place in the current text.
    pub fn at_its_place(&self, found: Highlighting<Diagnostic>) -> Diagnostic {
        let at = |offset| crate::to_position(&self.text, offset);
        Diagnostic { range: lsp_types::Range::new(at(found.range.start), at(found.range.end)), ..found.info }
    }

    /// A fix that has changed the text `before` has solved a problem.
    pub fn solved(&mut self, problem: Diagnostic, before: Rope) {
        self.solved.push((problem, before));
    }

    fn placed(&self, info: Diagnostic, is_of_saved_text: bool) -> Option<Highlighting<Diagnostic>> {
        let range = if is_of_saved_text {
            self.checked.current_range(&to_range(self.checked.text(), info.range)?)?
        } else {
            to_range(&self.text, info.range)?
        };
        Some(Highlighting { range, info, is_of_saved_text })
    }

    /// Where a range of the text that a check of the saved files saw is now, to replace it; none if it
    /// is no longer the same.
    pub fn current_range(&self, range: lsp_types::Range) -> Option<lsp_types::Range> {
        let range = self.checked.range_to_replace(&to_range(self.checked.text(), range)?, &self.text)?;
        Some(lsp_types::Range::new(to_position(&self.text, range.start), to_position(&self.text, range.end)))
    }

    /// Replaces `range` with `text`, and returns the change to send, and whether it undid a fix, so
    /// that its problem is back.
    pub fn change(&mut self, range: Range<usize>, text: &str) -> (TextDocumentContentChangeEvent, bool) {
        let end = range.end.min(self.text.len_chars());
        let range = range.start.min(end)..end;
        let positions = lsp_types::Range::new(to_position(&self.text, range.start), to_position(&self.text, range.end));
        self.version += 1;
        self.text.remove(range.clone());
        self.text.insert(range.start, text);
        self.saved.change(&range, text.chars().count(), &self.text);
        self.checked.change(&range, text.chars().count(), &self.text);
        apply_edit(&mut self.diagnostics, &range, text.chars().count());
        apply_edit(&mut self.pulled, &range, text.chars().count());
        let solved = self.solved.len();
        self.solved.retain(|(_, before)| before.len_bytes() != self.text.len_bytes() || *before != self.text);
        let change = TextDocumentContentChangeEvent { range: Some(positions), range_length: None, text: text.to_string() };
        (change, self.solved.len() < solved)
    }

    /// Leaves out some characters, and returns the change to send. The diagnostics are those of that text if the server has sent
    /// them, else the ones that aren't about these characters.
    pub fn leave_out(&mut self, without: Range<usize>) -> TextDocumentContentChangeEvent {
        for found in [&mut self.diagnostics, &mut self.pulled] {
            found.retain(|found| found.range.end <= without.start || without.end <= found.range.start);
        }
        let (change, _) = self.change(without, "");
        let is_of_text = |received: &&Arc<Received>| received.text.len_bytes() == self.text.len_bytes() && received.text == self.text;
        if let Some(received) = self.received.iter().rev().find(is_of_text) {
            self.diagnostics = received.diagnostics.clone();
            self.pulled = received.pulled.clone();
        }
        change
    }

    /// Takes a file's published diagnostics, unless they are for another version of its text.
    ///
    /// Those with one of `saved_text_sources` are for the saved text, whatever version they come with.
    pub fn diagnostics_received(
        &mut self,
        version: Option<i32>,
        diagnostics: Vec<Diagnostic>,
        saved_text_sources: &[String],
        checking: bool,
    ) -> bool {
        if version.is_some_and(|version| version != self.version) {
            return false;
        }
        let is_of_saved_text = |info: &Diagnostic| info.source.as_ref().is_some_and(|source| saved_text_sources.contains(source));
        // The server repeats the last check's until the next one is done.
        let of_check: Vec<_> = diagnostics.iter().filter(|info| is_of_saved_text(info)).cloned().collect();
        if of_check.iter().any(|info| !self.of_check.contains(info)) {
            self.solved.clear();
            self.checked = self.saved.clone();
            self.maybe_answered = false;
        } else if checking {
            self.maybe_answered = true;
        }
        self.of_check = of_check;
        let place = |info| {
            let is_of_saved_text = is_of_saved_text(&info);
            self.placed(info, is_of_saved_text)
        };
        self.diagnostics = diagnostics.into_iter().filter_map(place).collect();
        self.remember_received();
        true
    }

    /// Takes the diagnostics that the server was asked for, which are of the current text; none if they are those of the last
    /// report. IntelliJ then keeps what is left of them, without those that an edit undone since took away.
    pub fn diagnostics_pulled(&mut self, report: Option<Vec<Diagnostic>>, result_id: Option<String>) {
        if let Some(report) = report {
            self.report = report;
        }
        self.result_id = result_id;
        self.pulled = self.report.iter().filter_map(|info| self.placed(info.clone(), false)).collect();
        self.remember_received();
    }

    fn remember_received(&mut self) {
        let received = Received { text: self.text.clone(), diagnostics: self.diagnostics.clone(), pulled: self.pulled.clone() };
        self.received.push_back(Arc::new(received));
        if self.received.len() > MOST_RECEIVED {
            self.received.pop_front();
        }
    }
}

/// `applyPendingEdit`: moves or resizes the ranges that an edit is before or in, and drops those
/// it only partly covers.
fn apply_edit<T>(highlightings: &mut Vec<Highlighting<T>>, edit: &Range<usize>, inserted: usize) {
    highlightings.retain_mut(|Highlighting { range, .. }| {
        let moved = |offset: usize| offset + inserted - edit.len();
        if edit.start >= range.end {
            true
        } else if edit.end <= range.start {
            *range = moved(range.start)..moved(range.end);
            true
        } else if edit.start >= range.start && edit.end <= range.end {
            range.end = moved(range.end);
            true
        } else {
            false
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::Position;

    fn after(range: Range<usize>, edit: Range<usize>, inserted: usize) -> Option<Range<usize>> {
        let mut highlightings = vec![Highlighting { range, info: (), is_of_saved_text: false }];
        apply_edit(&mut highlightings, &edit, inserted);
        highlightings.pop().map(|highlighting| highlighting.range)
    }

    #[test]
    fn ranges_follow_edits() {
        assert_eq!(after(5..10, 10..12, 0), Some(5..10));
        assert_eq!(after(5..10, 2..5, 1), Some(3..8));
        assert_eq!(after(5..10, 5..5, 2), Some(7..12));
        assert_eq!(after(5..10, 6..8, 5), Some(5..13));
        assert_eq!(after(5..10, 5..10, 0), Some(5..5));
        assert_eq!(after(5..10, 4..6, 0), None);
        assert_eq!(after(5..10, 9..11, 3), None);
    }

    #[test]
    fn changes_use_the_text_before_them() {
        let mut document = OpenDocument::new(Rope::from_str("𝄞ab\ncd"));
        let (change, _) = document.change(1..5, "x\ny");
        assert_eq!(change.range, Some(lsp_types::Range::new(Position::new(0, 2), Position::new(1, 1))));
        assert_eq!(document.text, "𝄞x\nyd");
        assert_eq!(document.version, 1);
    }

    #[test]
    fn problems_of_the_saved_text_keep_their_places() {
        let sources = ["rustc".to_string()];
        let at = |line: u32, source: &str| {
            let range = lsp_types::Range::new(Position::new(line, 0), Position::new(line, 1));
            Diagnostic { range, source: Some(source.into()), message: "m".into(), ..Diagnostic::default() }
        };
        let starts = |document: &OpenDocument| document.diagnostics.iter().map(|found| found.range.start).collect::<Vec<_>>();
        let mut document = OpenDocument::new(Rope::from_str("a\nb\nc\n"));
        document.diagnostics_received(Some(0), vec![at(1, "rustc")], &sources, false);
        document.change(0..0, "\n\n");
        // Sent again for the new version, with the old place.
        document.diagnostics_received(Some(1), vec![at(1, "rustc"), at(1, "server")], &sources, false);
        assert_eq!(starts(&document), [4, 1]);
        // Again after a save, before the new check is done, and during it an edit.
        document.saved();
        document.change(0..0, "\n");
        document.diagnostics_received(Some(2), vec![at(1, "rustc")], &sources, false);
        assert_eq!(starts(&document), [5]);
        document.diagnostics_received(Some(2), vec![at(3, "rustc")], &sources, false);
        assert_eq!(starts(&document), [5]);
        // One more of the same above it: the first one is new, though it is where the last one was.
        document.saved();
        document.change(5..5, "b\n");
        document.saved();
        document.diagnostics_received(Some(3), vec![at(3, "rustc")], &sources, false);
        assert_eq!(starts(&document), [7]);
        document.diagnostics_received(Some(3), vec![at(4, "rustc"), at(5, "rustc")], &sources, false);
        assert_eq!(starts(&document), [5, 7]);
        // A file with other text on the disk.
        document.set_saved_text(Rope::from_str("b\nc\n"));
        document.diagnostics_received(None, vec![at(0, "rustc"), at(1, "rustc")], &sources, false);
        assert_eq!(starts(&document), [7, 9]);
    }

    #[test]
    fn a_check_may_answer_what_is_known_already() {
        let sources = ["rustc".to_string()];
        let range = lsp_types::Range::new(Position::new(1, 0), Position::new(1, 1));
        let found = || vec![Diagnostic { range, source: Some("rustc".into()), ..Diagnostic::default() }];
        let mut document = OpenDocument::new(Rope::from_str("a\nb\n"));
        document.diagnostics_received(None, found(), &sources, true);
        assert!(!document.check_ended());
        // The problem moves down and is solved, and the line that is now in its place has it.
        document.change(0..0, "\n");
        document.change(3..4, "z");
        document.saved();
        // A check that another save ended says nothing.
        assert!(!document.check_ended());
        document.diagnostics_received(None, found(), &sources, true);
        assert_eq!(document.diagnostics[0].range, 3..4);
        assert!(document.check_ended());
        assert_eq!(document.diagnostics[0].range, 1..2);
        assert!(!document.check_ended());
    }

    #[test]
    fn a_solved_problem_is_gone_until_the_fix_is_undone() {
        let sources = ["rustc".to_string()];
        let range = |end| lsp_types::Range::new(Position::new(0, 0), Position::new(0, end));
        let at = |end, severity| Diagnostic {
            range: range(end),
            severity: Some(severity),
            source: Some("rustc".into()),
            ..Diagnostic::default()
        };
        let problem = at(5, DiagnosticSeverity::WARNING);
        let sent = || vec![problem.clone(), at(4, DiagnosticSeverity::HINT), at(1, DiagnosticSeverity::ERROR)];
        let mut document = OpenDocument::new(Rope::from_str("mut a;"));
        document.diagnostics_received(None, sent(), &sources, false);
        document.solved(problem.clone(), document.text.clone());
        assert!(!document.change(0..4, "").1);
        assert_eq!(document.unsolved().len(), 0);
        assert!(!document.change(2..2, "b").1 && !document.change(2..3, "").1);
        // Sent again, but not checked again.
        document.diagnostics_received(None, sent(), &sources, false);
        assert!(!document.unsolved().iter().any(|found| found.info == problem));
        assert!(document.change(0..0, "mut ").1);
        document.diagnostics_received(None, sent(), &sources, false);
        assert_eq!(document.unsolved().len(), 3);
        // The next check has it still.
        document.solved(problem.clone(), document.text.clone());
        document.change(5..5, " ");
        document.saved();
        document.diagnostics_received(None, sent(), &sources, true);
        assert_eq!(document.unsolved().len(), 1);
        assert!(document.check_ended());
        assert_eq!(document.unsolved().len(), 3);
    }

    #[test]
    fn a_text_without_some_characters_has_its_own_problems() {
        let at = |start, end| {
            let range = lsp_types::Range::new(Position::new(0, start), Position::new(0, end));
            Diagnostic { range, ..Diagnostic::default() }
        };
        let ranges = |document: &OpenDocument| document.diagnostics.iter().map(|found| found.range.clone()).collect::<Vec<_>>();
        let supposed = |document: &OpenDocument| {
            let mut document = document.clone();
            document.leave_out(4..6);
            assert_eq!(document.text, "a(b) c");
            ranges(&document)
        };
        let mut document = OpenDocument::new(Rope::from_str("a(b) c"));
        document.change(4..4, "..");
        document.diagnostics_received(None, vec![at(0, 1), at(0, 5), at(4, 6), at(7, 8)], &[], false);
        assert_eq!(supposed(&document), [0..1, 5..6]);
        document.change(4..6, "");
        document.diagnostics_received(None, vec![at(2, 3)], &[], false);
        document.change(4..4, "..");
        document.diagnostics_received(None, vec![at(0, 8)], &[], false);
        assert_eq!((ranges(&document), supposed(&document)), (vec![0..8], vec![2..3]));
    }

    #[test]
    fn diagnostics_of_another_version_are_ignored() {
        let mut document = OpenDocument::new(Rope::from_str("ab"));
        let diagnostic = || {
            let range = lsp_types::Range::new(Position::new(0, 0), Position::new(0, 1));
            vec![Diagnostic { range, ..Diagnostic::default() }]
        };
        document.change(0..0, "x");
        assert!(!document.diagnostics_received(Some(0), diagnostic(), &[], false));
        assert!(document.diagnostics.is_empty());
        assert!(document.diagnostics_received(Some(1), diagnostic(), &[], false));
        assert_eq!(document.diagnostics[0].range, 0..1);
        assert!(document.diagnostics_received(None, Vec::new(), &[], false));
        assert!(document.diagnostics.is_empty());
    }
}
