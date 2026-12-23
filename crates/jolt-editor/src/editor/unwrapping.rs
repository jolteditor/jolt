// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/unwrap/UnwrapHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/unwrap/ScopeHighlighter.java

//! Unwrap/Remove in an editor: what it can do at the caret, what would go and stay, and doing it.

use super::*;
use crate::unwrapping::{Unwrapping, unwrappings};

impl Editor {
    /// Whether its language has something to unwrap.
    pub fn can_unwrap(&self) -> bool {
        self.document.syntax().is_some_and(|syntax| syntax.can_unwrap())
    }

    /// What can be unwrapped or removed at the caret, from the innermost out.
    pub fn unwrappings(&self) -> Vec<Unwrapping> {
        if self.viewer || self.one_line || self.embedded.is_some() {
            return Vec::new();
        }
        unwrappings(&self.document, self.caret_offset(), self.anchor.map(|anchor| self.char_index(anchor)))
    }

    /// `ScopeHighlighter.highlight`: what goes and what stays, while it is selected in the list; none for `dropHighlight`.
    pub fn show_unwrapping(&mut self, of: Option<&Unwrapping>, cx: &mut Context<Self>) {
        let mut marks = Vec::new();
        if let Some(of) = of {
            marks.extend(of.removed.iter().map(|range| (range.clone(), "DELETED_TEXT_ATTRIBUTES")));
            marks.extend(of.kept.iter().map(|range| (range.clone(), "SEARCH_RESULT_ATTRIBUTES")));
        }
        self.mark_ranges(marks, cx);
    }

    /// `MyUnwrapAction.perform`: what stayed is highlighted until something is done.
    pub fn unwrap(&mut self, of: &Unwrapping, cx: &mut Context<Self>) {
        let scroll = self.scroll;
        self.secondary.clear();
        let mut after = (*self.document).clone();
        after.replace(of.range.start, of.range.end, &of.text);
        let (line, column) = after.position_of(of.caret);
        let caret = Position { line, column };
        self.replace_and_place(of.range.clone(), of.text.clone(), vec![(caret, caret)], false, cx);
        self.scroll = scroll;
        self.mark_ranges(of.shown.iter().map(|range| (range.clone(), "SEARCH_RESULT_ATTRIBUTES")).collect(), cx);
    }
}
