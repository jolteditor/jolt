// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/highlighting/BackgroundHighlightingUtil.java
// - platform/lang-impl/src/com/intellij/codeInsight/highlighting/BraceHighlightingHandler.kt
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/MatchBraceAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/CodeBlockUtil.java

//! Matching brackets in the editor: their highlighting, and moving between them.

use std::ops::Range;

use super::*;
use crate::braces::{self, Highlighted};
use crate::settings::CodeEditingSettings;

/// The last answer, for the text and caret it was asked for.
pub(super) type Cache = std::cell::RefCell<Option<(ropey::Rope, usize, [bool; 2], Rc<Highlighted>)>>;

impl Editor {
    /// The brackets highlighted now (`BackgroundHighlightingUtil.needMatching`): none while something is selected or a
    /// snippet is filled in, or for a caret beside a wrap. Nor by a bracket in folded text (`doHighlight`, `highlightScope`).
    pub(super) fn highlighted_braces(&self, cx: &App) -> Rc<Highlighted> {
        // A console has no `PsiFile`.
        let has_braces = self.highlights_at_caret() && self.kind != EditorKind::Console;
        let kept = has_braces && self.selection().is_none() && !self.fills_in();
        let settings = CodeEditingSettings::get(cx);
        if !kept || !settings.matched_brace || self.document.needs_parsing() {
            return Rc::default();
        }
        // `SoftWrapModel.isInsideOrBeforeSoftWrap`.
        if let Some(view) = self.projection(cx).filter(|view| view.wraps_at(self.caret))
            && self.shown_caret(Some(&view)) != view.visual(self.caret)
        {
            return Rc::default();
        }
        let (caret, options) = (self.char_index(self.caret), [EditorSettings::get(cx).block_caret, settings.current_scope]);
        let shown = |found: &Rc<Highlighted>| match self.layout.folds.collapsed_at(found.at.unwrap_or(caret)) {
            Some(_) => Rc::default(),
            None => found.clone(),
        };
        let mut cache = self.braces.borrow_mut();
        if let Some((rope, at, had, found)) = &*cache
            && rope.is_instance(self.document.rope())
            && (*at, *had) == (caret, options)
        {
            return shown(found);
        }
        let mut found = braces::highlighted(&self.document, caret, options[0]);
        if settings.current_scope
            && let Some(scope) = braces::scope(&self.document, caret, found.at)
        {
            found.pair = Some(scope);
        }
        let found = Rc::new(found);
        *cache = Some((self.document.rope().clone(), caret, options, found.clone()));
        shown(&found)
    }

    /// The pair over the text, below everything else that is above the problems.
    pub(super) fn painted_braces(&self, place: diagnostics::Place, cx: &App) -> Vec<diagnostics::PaintedDiagnostic> {
        let theme = cx.theme();
        let paint = |(range, matched): &(Range<usize>, bool)| {
            let key = if *matched { "MATCHED_BRACE_ATTRIBUTES" } else { "UNMATCHED_BRACE_ATTRIBUTES" };
            diagnostics::PaintedDiagnostic::new(range, diagnostics::Folded::Hidden, theme.scheme_attributes(key)?, place)
        };
        self.highlighted_braces(cx).braces.iter().filter_map(paint).collect()
    }

    /// Match Brace, for every caret.
    pub(super) fn match_brace(&mut self, cx: &mut Context<Self>) {
        self.document.parse(None);
        let block = EditorSettings::get(cx).block_caret;
        let target = |editor: &Self, caret: Position| {
            let target = braces::match_target(&editor.document, editor.char_index(caret), block);
            target.map(|target| editor.position_of(target))
        };
        let others = self.other_carets().into_iter().map(|own| target(self, own.caret).map_or(own, caret_state::CaretState::at));
        let others: Vec<_> = others.collect();
        if let Some(to) = target(self, self.caret) {
            self.desired_x = None;
            self.set_caret(to, false, cx);
        }
        self.put_other_carets(others);
        cx.notify();
    }

    /// Move Caret to Code Block Start and End: along the indent guide the caret is at, or to the block's bracket.
    pub(super) fn move_to_block_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        self.document.parse(None);
        let caret = self.caret;
        let level = self.document.visual_column(caret.line, caret.column);
        let guides = if level > 0 { indent_guides(&self.document, caret.line, self.document.line_count()) } else { Vec::new() };
        let guide = guides.iter().find(|guide| guide.level == level && (guide.opening..guide.end).contains(&caret.line));
        let line = guide.map(|guide| if end { guide.end } else { guide.opening }).filter(|line| *line != caret.line);
        let target = match line {
            Some(line) => {
                let line = line.min(self.document.line_count() - 1);
                let column = (0..self.document.line_len(line)).find(|column| self.document.visual_column(line, *column) >= level);
                Some(Position { line, column: column.unwrap_or(self.document.line_len(line)) })
            }
            None => braces::block_edge(&self.document, self.char_index(caret), end).map(|target| self.position_of(target)),
        };
        self.desired_x = None;
        match target {
            Some(target) => self.set_caret(target, extend, cx),
            // Only the way to the start ends before what is selected goes.
            None if !extend && end => self.set_caret(caret, false, cx),
            None => {}
        }
    }
}
