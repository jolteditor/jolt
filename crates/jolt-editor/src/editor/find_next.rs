// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/FindUtil.java (searchAgain, searchBack, findWordAtCaret, doSearch, processNotFound)
// - platform/lang-impl/src/com/intellij/find/impl/FindManagerImpl.java (findWasPerformed, getFindNextModel)
// - platform/lang-impl/src/com/intellij/ide/actions/SearchAgainAction.java
// - platform/lang-impl/src/com/intellij/ide/actions/SearchBackAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/ScrollPositionCalculatorImpl.kt (CENTER_UP, CENTER_DOWN)

use super::*;

/// What Find Next and Find Previous search for, in any editor.
#[derive(Clone, Default)]
pub(crate) enum FindNext {
    /// Nothing was searched for yet: they open the find bar.
    #[default]
    Nothing,
    /// The find bar's last search or a word at the caret's (`setFindWasPerformed`).
    Search(FindModel),
    /// Add Selection for Next Occurrence's (`setSelectNextOccurrenceWasPerformed`), which a find
    /// bar's search doesn't come before.
    Occurrence(FindModel),
}

/// The part of `FindModel` that Find Next uses.
#[derive(Clone)]
pub(crate) struct FindModel {
    query: String,
    options: SearchOptions,
    /// The way Find Next goes (`isForward`): back after Previous Occurrence of the Word at Caret.
    forward: bool,
}

impl FindModel {
    pub fn new(query: String, options: SearchOptions) -> Self {
        Self { query, options, forward: true }
    }
}

impl gpui::Global for FindNext {}

/// `FindUtil`'s `KEY`: a search ended without a match, so the same one goes on from the other end
/// while the caret stays.
pub(super) struct Ended {
    forward: bool,
    caret: Position,
}

impl Editor {
    /// `SearchAgainAction` and `SearchBackAction`.
    pub(super) fn find_next(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        match cx.default_global::<FindNext>().clone() {
            // `findNextUsageInEditor`: the find bar's matches.
            FindNext::Nothing | FindNext::Search(_) if self.search.is_some() => self.search_step(forward, cx),
            FindNext::Nothing => self.open_search(false, window, cx),
            FindNext::Search(model) | FindNext::Occurrence(model) => {
                let forward = forward == model.forward;
                let ended = self.find_ended.take();
                let from = if ended.is_some_and(|ended| ended.forward == forward && ended.caret == self.caret) {
                    if forward { 0 } else { self.document.len_chars() }
                } else if forward {
                    self.selected_chars().1
                } else {
                    self.caret_offset().saturating_sub(1)
                };
                self.search_from(&model, forward, from, cx);
            }
        }
    }

    /// `findWordAtCaret`: the next or previous place of the selection or the word around the caret.
    pub(super) fn find_word_at_caret(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (mut start, mut end) = self.selected_chars();
        if start == end {
            // `Character.isJavaIdentifierPart`.
            let part = |index: &usize| {
                let position = self.position_of(*index);
                self.document.char_at(position.line, position.column).is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
            };
            start = (0..start).rev().take_while(part).last().unwrap_or(start);
            end = (end..self.document.len_chars()).take_while(part).last().map_or(end, |last| last + 1);
        }
        if start == end {
            return;
        }
        let query = self.document.text(start, end);
        crate::FindHistory::remember(window.window_handle().window_id(), 0, query.clone(), cx);
        cx.default_global::<FindSettings>().text = query.clone();
        if let Some(bar) = &self.search_bar {
            bar.update(cx, |bar, cx| bar.set_text(&query, cx));
        }
        let model = FindModel { query, options: SearchOptions { case_sensitive: true, ..Default::default() }, forward };
        cx.set_global(FindNext::Search(model.clone()));
        self.search_from(&model, forward, self.caret_offset(), cx);
    }

    /// `doSearch`: selects the first match after the character `from`, or the last before it.
    fn search_from(&mut self, model: &FindModel, forward: bool, from: usize, cx: &mut Context<Self>) {
        self.hint = None;
        let matches = match Search::new(&model.query, model.options) {
            Some(Ok(search)) => search.find_all(&self.document, usize::MAX),
            _ => Vec::new(),
        };
        let caret = self.char_index(self.caret);
        let (selection_start, selection_end) = self.selected_chars();
        // `FindManagerBase.doFindString`: back only to a match ending before `from`.
        let find = |from| {
            if forward { matches.iter().find(|range| range.0 >= from) } else { matches.iter().rfind(|range| range.1 < from) }
        };
        let Some(&(start, end)) = find(from) else {
            let again = find(if forward { 0 } else { self.document.len_chars() }).is_some();
            if again {
                self.find_ended = Some(Ended { forward, caret: self.caret });
            }
            return self.show_not_found(&model.query, (forward, model.forward), again, caret, cx);
        };
        // The caret keeps its side of a selection as long as the match.
        let at_start = selection_start != selection_end && selection_end - selection_start == end - start && caret == selection_start;
        let (anchor, target) = if at_start { (end, start) } else { (start, end) };
        let (anchor, target) = (self.position_of(anchor), self.position_of(target));
        // Another caret there already: this one stays.
        if self.caret == target || self.secondary.iter().any(|span| span.1 == target) {
            return cx.notify();
        }
        let down = caret < start;
        self.anchor = (anchor != target).then_some(anchor);
        self.caret = target;
        self.preferred_column = None;
        self.layout.reveal(end);
        for offset in [end, start, end] {
            self.scroll_toward(self.position_of(offset), down, cx);
        }
        self.restart_blink(cx);
        cx.notify();
    }

    /// `processNotFound`'s hint at the character `offset`, for a search that went `forward` and the
    /// way Find Next goes; `again` when a search from the other end finds something.
    pub(super) fn show_not_found(
        &mut self,
        query: &str,
        (forward, next_forward): (bool, bool),
        again: bool,
        offset: usize,
        cx: &mut Context<Self>,
    ) {
        let message = |key: &str, args: &[&str], cx: &App| {
            jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", key, args, cx).unwrap_or_default()
        };
        let mut text = message("find.search.string.not.found.message", &[query], cx);
        let mut position = HintPosition::Below;
        if again {
            let side = if forward { "top" } else { "bottom" };
            let action = if forward == next_forward { "FindNext" } else { "FindPrevious" };
            text = match jolt_ui::popup_menu::ActionShortcuts::text(action, cx) {
                Some(shortcut) => message(&format!("find.search.again.from.{side}.hotkey.message"), &[&text, &shortcut], cx),
                None => message(&format!("find.search.again.from.{side}.action.message"), &[&text], cx),
            };
            if !forward {
                position = HintPosition::Above;
            }
        }
        self.scroll_to_caret(cx);
        self.show_hint(EditorHint::new(text, position), offset, cx);
    }

    /// `ScrollPositionCalculatorImpl.getVerticalOffset` for `ScrollType.CENTER_DOWN`, or `CENTER_UP`:
    /// centers `position`'s line unless it is in view past the center.
    pub(super) fn scroll_toward(&mut self, position: Position, down: bool, cx: &App) {
        let line_height = self.metrics(cx).line_height;
        let (before, height) = (self.scroll.y, f32::from(self.painted.get().0.size.height) as i32);
        let y = line_height * self.projection(cx).map_or(position, |p| p.visual(position)).line as i32;
        let margin = VERTICAL_SCROLL_OFFSET * line_height;
        self.scroll_to_center(position, cx);
        let (top, center) = (f32::from(before) as i32, f32::from(self.scroll.y) as i32);
        let hidden = top > (y - margin).max(0) || top + height < y + margin + line_height;
        if !hidden && if down { top >= center } else { top <= center } {
            self.scroll.y = before;
        }
    }
}
