// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/lang-impl/src/com/intellij/codeInsight/generation/surroundWith/SurroundWithHandler.java.

//! Surround With in an editor: what can go around the selection or the caret's line, and doing it.

use jolt_ui::popup_menu::ActionTexts;

use super::*;
use crate::surrounding::{Surrounding, surroundings};

/// The mark of what is painted as selected.
pub(super) const SELECTED: &str = "SELECTION";

impl Editor {
    /// Whether anything can go around text of its language.
    pub fn can_surround(&self) -> bool {
        let typing = self.document.syntax().map(|syntax| syntax.language().typing());
        !self.viewer && !self.one_line && typing.is_some_and(|typing| typing.line_comment.is_some() || typing.block_comment.is_some())
    }

    /// What can go around the selection, or the text of the caret's line, which then looks selected until something is done
    /// (`selectLogicalLineContents`).
    pub fn surroundings(&mut self, cx: &mut Context<Self>) -> Vec<Surrounding> {
        if !self.can_surround() || self.embedded.is_some() {
            return Vec::new();
        }
        let is_selected = self.has_selection();
        let (start, end) = self.selected_chars();
        let range = self.selected_line().unwrap_or(start..end);
        let found = surroundings(&self.document, range.clone(), is_selected);
        self.look_selected(cx);
        found
    }

    /// The caret's line looks selected.
    pub fn look_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(line) = self.selected_line().filter(|line| line.start < line.end) {
            self.mark_ranges(vec![(line, SELECTED)], cx);
        }
    }

    /// The caret's line no longer looks selected.
    pub fn forget_surroundings(&mut self, cx: &mut Context<Self>) {
        self.mark_ranges(Vec::new(), cx);
    }

    /// The whole text with something around, for a preview.
    pub fn surrounded(&self, with: &Surrounding) -> String {
        let mut after = (*self.document).clone();
        after.replace(with.range.start, with.range.end, &with.text);
        after.rope().to_string()
    }

    /// `doSurround`.
    pub fn surround(&mut self, with: &Surrounding, cx: &mut Context<Self>) {
        self.mark_ranges(Vec::new(), cx);
        self.secondary.clear();
        let mut after = (*self.document).clone();
        after.replace(with.range.start, with.range.end, &with.text);
        let place = |at: usize| {
            let (line, column) = after.position_of(at);
            Position { line, column }
        };
        // Without a place to go to, the caret stays in its line and column.
        let line = self.caret.line.min(after.line_count() - 1);
        let stays = Position { line, column: self.caret.column.min(after.line_len(line)) };
        let caret = with.places.first().map_or((stays, stays), |first| (place(first.start), place(first.end)));
        let name = ActionTexts::message("messages.CodeInsightBundle", "surround.with.chooser.title", &[], cx);
        self.in_named_command(name, |this| this.replace_and_place(with.range.clone(), with.text.clone(), vec![caret], false, cx));
        if let Some(end) = with.end {
            let at = with.range.start;
            let places = with.places.iter().map(|place| place.start - at..place.end - at).collect();
            self.start_template(at, &snippet::Snippet::with_places(with.text.clone(), places, end - at), cx);
        }
        cx.notify();
    }
}
