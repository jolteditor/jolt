// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/text/TextEditorState.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/text/TextEditorProvider.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/ex/util/EditorUtil.java (the relative caret position)
// - platform/foldings/src/com/intellij/codeInsight/folding/impl/DocumentFoldingInfo.java

//! How a file was looked at, to show it like that again when it is opened again: its carets, how far it was scrolled and what
//! was folded.

use serde::{Deserialize, Serialize};

use super::caret_state::CaretState;
use super::folding::KeptFold;
use super::*;

/// `TextEditorState`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewState {
    /// The line and column of each caret, and of the start and the end of what it selects. The primary one is last.
    carets: Vec<[(usize, usize); 3]>,
    /// `RELATIVE_CARET_POSITION`: how far the caret's row is below the top of the view.
    from_top: f32,
    /// The regions that weren't as by default.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    folds: Vec<KeptFold>,
}

impl ViewState {
    /// The caret's line and column.
    pub fn caret(&self) -> (usize, usize) {
        self.carets.last().map_or((0, 0), |places| places[0])
    }

    /// `canBeMergedWith`: the same carets, each less than `distance` lines away.
    pub fn is_near(&self, other: &Self, distance: usize) -> bool {
        let is_near = |([(line, _), ..], [(other, _), ..]): (&[(usize, usize); 3], &[(usize, usize); 3])| line.abs_diff(*other) < distance;
        self.carets.len() == other.carets.len() && self.carets.iter().zip(&other.carets).all(is_near)
    }
}

impl Editor {
    /// The state for `FileEditorStateLevel.NAVIGATION`, which has nothing of what is folded.
    pub fn saved_place(&self, cx: &App) -> ViewState {
        ViewState { folds: Vec::new(), ..self.saved_view(cx) }
    }

    /// `TextEditorProvider.getStateImpl`.
    pub fn saved_view(&self, cx: &App) -> ViewState {
        let place = |place: Position| (place.line, place.column);
        let caret = |own: CaretState| {
            let (start, end) = own.selection();
            [own.caret, start, end].map(place)
        };
        let from_top = self.from_top_pending.unwrap_or_else(|| f32::from(self.row_top(self.caret, cx) - self.scroll_target().y));
        ViewState { carets: self.carets().into_iter().map(caret).collect(), from_top, folds: self.folds_to_keep() }
    }

    /// `TextEditorProvider.setStateImpl`, now or once the editor has a size.
    pub fn restore_view(&mut self, state: &ViewState, cx: &mut Context<Self>) {
        self.restore_carets(state, cx);
        self.keep_folds(state.folds.clone(), cx);
        self.scroll_to_view(state, cx);
    }

    /// The same for a place of the navigation history: what is folded stays, but for what hides a caret.
    pub fn restore_place(&mut self, state: &ViewState, cx: &mut Context<Self>) {
        self.start_command();
        // Closes what a caret that moves closes.
        self.move_caret(self.caret, cx);
        self.restore_carets(state, cx);
        for own in self.carets() {
            self.layout.reveal(self.char_index(own.caret));
        }
        self.scroll_to_view(state, cx);
    }

    fn restore_carets(&mut self, state: &ViewState, cx: &mut Context<Self>) {
        let place = |(line, column): (usize, usize)| {
            let line = line.min(self.document.line_count() - 1);
            Position { line, column: column.min(self.document.line_len(line)) }
        };
        let past_end = self.has_virtual_space(cx);
        let carets: Vec<_> = state
            .carets
            .iter()
            .map(|places| {
                let (line, column) = places[0];
                let [caret, start, end] = places.map(place);
                let caret = if past_end && line == caret.line { Position { line, column } } else { caret };
                CaretState::selecting((start, end), caret).restored()
            })
            .collect();
        let primary = carets.len().saturating_sub(1);
        self.column_mode = false;
        self.desired_x = None;
        self.beside_wrap = None;
        self.put_carets(carets, primary);
        self.merge_carets();
    }

    fn scroll_to_view(&mut self, state: &ViewState, cx: &mut Context<Self>) {
        self.center_pending = false;
        self.from_top_pending = Some(state.from_top);
        if self.painted.get().size.height > px(0.) {
            self.scroll_as_before(cx);
        } else {
            // About there, for the first frame.
            self.scroll.y = (self.row_top(self.caret, cx) - px(state.from_top)).max(px(0.));
        }
        cx.notify();
    }

    /// `scrollToCaret` of `TextEditorProvider.kt`: the caret's row is where it was in the view, but shown.
    pub(super) fn scroll_as_before(&mut self, cx: &App) {
        let Some(from_top) = self.from_top_pending.take() else { return };
        self.scroll_at_once();
        self.scroll.y = self.row_top(self.caret, cx) - px(from_top);
        self.clamp_scroll(cx);
        self.scroll_to_caret(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FoldingKind, FoldingRange};

    const TEXT: &str = "one\nfn a() {\n    1\n}\nfn b() {\n    2\n}\nend";

    fn editor(text: &str, cx: &mut gpui::TestAppContext) -> gpui::WindowHandle<Editor> {
        let document = Arc::new(Document::from_text(text));
        cx.add_window(|window, cx| Editor::new(document, window, cx))
    }

    /// The regions between the braces of `text`, of which the first is collapsed by default.
    fn folds(text: &str) -> Vec<FoldingRange> {
        let ends = |sign| text.match_indices(sign).map(|(at, _)| at);
        ends('{')
            .zip(ends('}'))
            .enumerate()
            .map(|(i, (start, end))| FoldingRange {
                range: start..end + 1,
                kind: (i == 0).then_some(FoldingKind::Imports),
                placeholder: None,
            })
            .collect()
    }

    fn collapsed(editor: &Editor) -> Vec<bool> {
        editor.layout.folds.0.iter().map(|region| region.collapsed).collect()
    }

    #[gpui::test]
    fn a_view_comes_back(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let first = editor(TEXT, cx);
        let state = first.update(cx, |editor, _, cx| {
            editor.take_found(folds(TEXT), cx);
            assert_eq!(collapsed(editor), [true, false]);
            // The other way round than by default.
            editor.layout.folds.0.iter_mut().for_each(|region| region.collapsed = !region.collapsed);
            let place = |line, column| Position { line, column };
            editor.put_carets(vec![(place(0, 1), place(0, 3)), (place(7, 2), place(7, 0))], 1);
            editor.saved_view(cx)
        });
        let state = state.unwrap();
        let state: ViewState = serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();

        // With lines more before it, as if changed elsewhere, and with one that is there twice.
        let changed = format!("zero\nzero\nzero\n{TEXT}");
        let twice = format!("{TEXT}\nfn b() {{\n    3\n}}");
        for (text, shown) in [(TEXT, vec![false, true]), (&changed, vec![false, true]), (&twice, vec![false, true, false])] {
            let other = editor(text, cx);
            let check = |editor: &mut Editor, _: &mut Window, cx: &mut Context<Editor>| {
                // One that was never shown tells what it was given.
                editor.painted.set(Default::default());
                editor.restore_view(&state, cx);
                let again = editor.saved_view(cx);
                assert_eq!((again.from_top, again.folds), (state.from_top, state.folds.clone()));
                editor.take_found(folds(text), cx);
                assert_eq!(collapsed(editor), shown, "in {text}");
                let carets: Vec<_> = editor.carets().iter().map(|own| (own.caret.line, own.caret.column, own.selects())).collect();
                // All of the last line but its end is selected.
                assert_eq!(carets, [(0, 3, true), (7, 0, true)]);
            };
            other.update(cx, check).unwrap();
        }

        // A shorter text.
        let other = editor("on", cx);
        other
            .update(cx, |editor, _, cx| {
                editor.restore_view(&state, cx);
                assert_eq!(editor.caret, Position { line: 0, column: 0 });
            })
            .unwrap();
    }

    #[gpui::test]
    fn a_place_leaves_the_folds_but_for_those_over_a_caret(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let window = editor(TEXT, cx);
        window
            .update(cx, |editor, _, cx| {
                let at = |line, column| (Position { line, column }, Position { line, column });
                editor.take_found(folds(TEXT), cx);
                editor.layout.folds.0.iter_mut().for_each(|region| region.collapsed = false);
                editor.put_carets(vec![at(2, 4)], 0);
                let inside = editor.saved_place(cx);
                editor.put_carets(vec![at(7, 1)], 0);
                let below = editor.saved_place(cx);
                assert!(inside.is_near(&below, 6) && !inside.is_near(&below, 5));
                editor.layout.folds.0.iter_mut().for_each(|region| region.collapsed = true);
                editor.restore_place(&below, cx);
                assert_eq!((editor.caret, collapsed(editor)), (Position { line: 7, column: 1 }, vec![true, true]));
                editor.restore_place(&inside, cx);
                assert_eq!((editor.caret, collapsed(editor)), (Position { line: 2, column: 4 }, vec![false, true]));
            })
            .unwrap();
    }
}
