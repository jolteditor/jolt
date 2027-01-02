// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/markdown/core/src/org/intellij/plugins/markdown/lang/parser/at/MarkdownAtPathLexer.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/lang/parser/testlink/TestLinkSequentialParser.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/MarkdownActionUtil.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/BaseToggleStateAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/CreateOrChangeListActionGroup.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/MarkdownCreateLinkAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/SetHeaderLevelAction.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/SetHeaderLevelImpl.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/ToggleBoldAction.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/ToggleCodeSpanAction.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/ToggleItalicAction.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/actions/styling/ToggleStrikethroughAction.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/ui/floating/MarkdownFloatingToolbar.kt

//! Bold and other emphasis, code, links, lists and headings for the selected text of a Markdown file. All of it goes by the text, so
//! it needs nobody who knows the language.

pub(crate) mod client;
#[cfg(test)]
mod emphasis;
#[cfg(test)]
mod link;
use jolt_markdown::tree;

use std::ops::Range;

pub(crate) use jolt_markdown::{KINDS as LIST_KINDS, ListKind};
pub(crate) use jolt_markdown::{State, Style};
use tree::{Kind, Tree};

use crate::Document;
use crate::editor::caret_state::CaretState;
use crate::editor::following::follow_edits;

/// What can be done with the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Styling {
    Style(Style),
    Link,
    List(ListKind),
    /// With its level, 0 for text.
    Heading(u8),
}

/// A text with its carets while it changes.
pub(crate) struct Draft {
    pub document: Document,
    pub carets: Vec<CaretState<usize>>,
}

impl Draft {
    pub fn new(document: &Document, carets: Vec<CaretState<usize>>) -> Self {
        // Without its language: what has changed isn't parsed again after every step.
        Self { document: Document::from_text(&document.contents()), carets }
    }

    fn selection(&self, caret: usize) -> Range<usize> {
        let (start, end) = self.carets[caret].selection();
        start..end
    }

    #[cfg(test)]
    fn chars(&self) -> Vec<char> {
        self.document.contents().chars().collect()
    }

    fn move_caret(&mut self, caret: usize, place: usize) {
        self.carets[caret] = CaretState::at(place);
    }

    /// `replaceString`, which the carets follow.
    fn replace(&mut self, range: Range<usize>, text: &str) {
        let old = self.document.text(range.start, range.end);
        // What stays the same at the ends isn't touched (`DocumentMutatorImpl.replaceString`).
        let (same, removed, inserted) = crate::editor::commands::difference(&old, text);
        let start = range.start + same;
        let edit = [(start..start + removed.chars().count(), inserted)];
        for caret in &mut self.carets {
            *caret = follow_edits(&self.document, *caret, &edit);
        }
        let [(range, text)] = &edit;
        self.document.replace(range.start, range.end, text);
    }

    /// The same, where a selection that begins at what is only put there takes it in (`RangeMarkerImpl.applyChange`: "handle
    /// replaceString that was minimized and resulted in insertString at the range start").
    fn replace_lines(&mut self, range: Range<usize>, text: &str) {
        let old = self.document.text(range.start, range.end);
        let (same, removed, inserted) = crate::editor::commands::difference(&old, text);
        let (start, length) = (range.start + same, inserted.chars().count());
        let is_put = removed.is_empty() && start < range.end;
        let before = self.carets.clone();
        self.replace(range, text);
        for (caret, own) in self.carets.iter_mut().zip(before) {
            let (from, to) = own.selection();
            if is_put && own.selects() && from == start {
                *caret = if own.caret == from { (to + length, from).into() } else { (from, to + length).into() };
            }
        }
    }

    /// Each caret from the last (`runForEachCaret` in reverse order).
    fn from_last(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.carets.len()).collect();
        order.sort_by_key(|caret| std::cmp::Reverse(self.carets[*caret].caret));
        order
    }
}

/// `hasIgnoredParent`: whether a selection starts or ends in code, HTML or an address, where there is no toolbar.
pub fn is_ignored(document: &Document, selection: &Range<usize>) -> bool {
    let tree = Tree::parse(&document.contents());
    let is_ignored = |kind| matches!(kind, Kind::Fence | Kind::IndentedCode | Kind::CodeSpan | Kind::Html | Kind::LinkDestination);
    let at = |offset: usize| tree.leaf(offset);
    [at(selection.start), at(selection.end)].into_iter().any(|at| tree.around(at, at, is_ignored).is_some())
}

#[cfg(test)]
impl Styling {
    // Original inline handlers for differential tests.
    fn native_state(self, draft: &Draft) -> State {
        let tree = Tree::parse(&draft.document.contents());
        match self {
            Self::Link => link::state(&tree, &draft.carets),
            Self::Style(style) => style.state(&tree, &(0..draft.carets.len()).map(|i| draft.selection(i)).collect::<Vec<_>>()),
            _ => unreachable!(),
        }
    }
    fn perform(self, draft: &mut Draft, copied: Option<&str>) {
        let on = !self.native_state(draft).on;
        match self {
            Self::Link if on => (0..draft.carets.len()).for_each(|caret| link::wrap(draft, caret, copied)),
            Self::Link => link::unwrap_all(draft),
            Self::Style(style) => {
                for caret in draft.from_last() {
                    emphasis::toggle(style, draft, caret, on)
                }
            }
            _ => unreachable!(),
        }
    }
}
#[cfg(test)]
mod tests;
