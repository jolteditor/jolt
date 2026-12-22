// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/documentSync/LspDocumentSyncManager.kt
// - platform/lsp-impl/src/impl/documentSync/LspDidChangeUtil.kt
// - platform/lsp-impl/src/impl/features/highlighting/LspPublishDiagnosticsCache.kt
// - platform/lsp-impl/src/impl/features/highlightingCommon/LspCachedHighlighting.kt

//! The files open in a server: their text as the server knows it, and what it said about them.

use std::ops::Range;

use lsp_types::{Diagnostic, TextDocumentContentChangeEvent};
use ropey::Rope;

use crate::position::{to_position, to_range};

/// Something a server said about a part of a file (`LspCachedHighlighting`), at character offsets
/// that follow the edits since.
#[derive(Debug, Clone, PartialEq)]
pub struct Highlighting<T> {
    pub range: Range<usize>,
    pub info: T,
}

pub(crate) struct OpenDocument {
    pub text: Rope,
    pub version: i32,
    /// The version last saved, if any.
    pub saved_version: Option<i32>,
    pub diagnostics: Vec<Highlighting<Diagnostic>>,
}

impl OpenDocument {
    pub fn new(text: Rope) -> Self {
        Self { text, version: 0, saved_version: Some(0), diagnostics: Vec::new() }
    }

    /// Replaces `range` with `text`, and returns the change to send.
    pub fn change(&mut self, range: Range<usize>, text: &str) -> TextDocumentContentChangeEvent {
        let end = range.end.min(self.text.len_chars());
        let range = range.start.min(end)..end;
        let positions = lsp_types::Range::new(to_position(&self.text, range.start), to_position(&self.text, range.end));
        self.version += 1;
        self.text.remove(range.clone());
        self.text.insert(range.start, text);
        apply_edit(&mut self.diagnostics, &range, text.chars().count());
        TextDocumentContentChangeEvent { range: Some(positions), range_length: None, text: text.to_string() }
    }

    /// Takes a file's published diagnostics, unless they are for another version of its text.
    pub fn diagnostics_received(&mut self, version: Option<i32>, diagnostics: Vec<Diagnostic>) -> bool {
        if version.is_some_and(|version| version != self.version) {
            return false;
        }
        let place = |info: Diagnostic| Some(Highlighting { range: to_range(&self.text, info.range)?, info });
        self.diagnostics = diagnostics.into_iter().filter_map(place).collect();
        true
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
        let mut highlightings = vec![Highlighting { range, info: () }];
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
        let change = document.change(1..5, "x\ny");
        assert_eq!(change.range, Some(lsp_types::Range::new(Position::new(0, 2), Position::new(1, 1))));
        assert_eq!(document.text, "𝄞x\nyd");
        assert_eq!(document.version, 1);
    }

    #[test]
    fn diagnostics_of_another_version_are_ignored() {
        let mut document = OpenDocument::new(Rope::from_str("ab"));
        let diagnostic = || {
            let range = lsp_types::Range::new(Position::new(0, 0), Position::new(0, 1));
            vec![Diagnostic { range, ..Diagnostic::default() }]
        };
        document.change(0..0, "x");
        assert!(!document.diagnostics_received(Some(0), diagnostic()));
        assert!(document.diagnostics.is_empty());
        assert!(document.diagnostics_received(Some(1), diagnostic()));
        assert_eq!(document.diagnostics[0].range, 0..1);
        assert!(document.diagnostics_received(None, Vec::new()));
        assert!(document.diagnostics.is_empty());
    }
}
