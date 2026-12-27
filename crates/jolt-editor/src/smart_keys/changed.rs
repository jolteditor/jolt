//! Several changes of a text made into one.

use std::ops::Range;

use super::Edit;
use crate::Document;

/// A text with changes, and how much of it is still the same.
pub(super) struct Changed {
    pub document: Document,
    /// The characters before the first change, and after the last.
    before: usize,
    after: usize,
}

impl Changed {
    pub fn new(document: &Document) -> Self {
        Self { document: document.clone(), before: usize::MAX, after: usize::MAX }
    }

    pub fn replace(&mut self, range: Range<usize>, text: &str) {
        self.before = self.before.min(range.start);
        self.after = self.after.min(self.document.len_chars() - range.end);
        self.document.replace(range.start, range.end, text);
    }

    /// The changes as one, with the caret at a place in the new text.
    pub fn edit(self, original: &Document, caret: usize) -> Edit {
        let (before, after) = (self.before.min(caret), self.after);
        let text = self.document.text(before, self.document.len_chars() - after);
        Edit::new(before..original.len_chars() - after, text, caret - before)
    }
}
