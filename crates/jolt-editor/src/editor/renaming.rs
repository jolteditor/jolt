// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/refactoring/rename/inplace/InplaceRefactoring.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/editorActions/EscapeHandler.java
// - platform/analysis-impl/src/com/intellij/codeInsight/template/impl/TemplateState.java
// - platform/lsp-impl/src/impl/features/rename/LspRenameHandler.kt

//! Typing a new name over an old one (`startInlineRename`), which the name's other places in the
//! file show too. Once it is typed the text is put back, and the provider renames everywhere.

use std::ops::Range;

use super::context_actions::offset_after;
use super::*;

/// The actions that change code by what it means.
pub const REFACTORINGS: [&str; 9] = [
    "ReformatCode",
    "ShowReformatFileDialog",
    "RenameElement",
    "OptimizeImports",
    "IntroduceVariable",
    "IntroduceConstant",
    "IntroduceField",
    "ExtractMethod",
    "Inline",
];

/// A refactoring's name without the word its menu already says, in the main menu and the floating toolbar
/// (`ExtractSuperActionBase.removeFirstWordInMainMenu`).
pub fn refactoring_in_menu(text: &str) -> &str {
    let known = ["Extract", "Introduce"].iter().any(|prefix| text.starts_with(prefix));
    text.split_once(' ').filter(|_| known).map_or(text, |(_, rest)| rest)
}

/// Which of [`REFACTORINGS`] can be done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Refactorings([bool; REFACTORINGS.len()]);

impl Refactorings {
    /// None if `action` isn't one of them.
    pub fn enabled(&self, action: &str) -> Option<bool> {
        REFACTORINGS.iter().position(|known| *known == action).map(|index| self.0[index])
    }
}

/// With more places to change at once they change as one: each change takes its time, but one over
/// all of them loses the problems shown between them until the server's next answer.
const MOST_APART: usize = 30;

/// Changes code by what it means.
pub trait RefactoringProvider {
    /// Whether there is anyone to do an action of [`REFACTORINGS`] in the file.
    fn can_do(&self, action: &str, cx: &App) -> bool;

    /// Does an action of [`REFACTORINGS`]. To rename, it calls [`Editor::start_renaming`].
    fn refactor(&self, action: &'static str, editor: Entity<Editor>, window: &mut Window, cx: &mut App);

    /// Puts right what surrounds a character that was just typed before the caret, or Enter (`performOnTypeFormatting`),
    /// if that is still wanted by then ([`Editor::can_format_typed`]).
    fn format_typed(&self, character: char, editor: Entity<Editor>, window: &mut Window, cx: &mut App);

    /// Gives the thing at `offset`, which is called `name`, a new name.
    fn rename(&self, offset: usize, name: String, new_name: String, editor: Entity<Editor>, window: &mut Window, cx: &mut App);
}

/// A name being typed.
pub(super) struct Renaming {
    /// Where the provider was asked.
    offset: usize,
    /// What it is called, and the text it is written as.
    name: String,
    original: String,
    /// The name's places in order, with the one typed in among them.
    places: Vec<Range<usize>>,
    typed_in: usize,
    before: Arc<Document>,
    caret_before: Position,
    /// The steps to undo that were there before.
    steps: usize,
}

impl Renaming {
    fn place(&self) -> &Range<usize> {
        &self.places[self.typed_in]
    }

    /// Follows a change of the text; text typed at a place's edges is in it (`setGreedyToLeft` and `setGreedyToRight`).
    fn changed(&mut self, start: usize, end: usize, inserted: usize) {
        let moved = |offset: usize| offset + inserted - (end - start);
        for place in &mut self.places {
            if place.start <= start && end <= place.end {
                place.end = moved(place.end);
            } else if end <= place.start {
                *place = moved(place.start)..moved(place.end);
            }
        }
    }
}

impl Editor {
    pub fn set_refactoring_provider(&mut self, provider: Option<Rc<dyn RefactoringProvider>>) {
        self.refactoring = provider;
    }

    /// Whether an action of [`REFACTORINGS`] can be done here.
    pub fn can_refactor(&self, action: &str, cx: &App) -> bool {
        !self.viewer && self.secondary.is_empty() && self.refactoring.as_ref().is_some_and(|provider| provider.can_do(action, cx))
    }

    pub fn refactorings(&self, cx: &App) -> Refactorings {
        Refactorings(REFACTORINGS.map(|action| self.can_refactor(action, cx)))
    }

    pub(super) fn refactor(&mut self, action: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.is_some() || !self.can_refactor(action, cx) {
            return;
        }
        if let Some(provider) = self.refactoring.clone() {
            let editor = cx.entity();
            window.defer(cx, move |window, cx| provider.refactor(action, editor, window, cx));
        }
    }

    /// Asks for a new name for what is at the caret.
    pub fn rename_at_caret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refactor("RenameElement", window, cx);
    }

    /// Not with several carets, a selection, suggestions or places to fill in (`shouldPerformOnTypeFormatting`).
    pub fn can_format_typed(&self) -> bool {
        !self.viewer
            && !self.one_line
            && self.secondary.is_empty()
            && self.selection().is_none()
            && !self.fills_in()
            && self.completion_state().is_none()
    }

    pub(super) fn format_typed(&self, character: char, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(provider) = self.refactoring.clone() {
            let editor = cx.entity();
            window.defer(cx, move |window, cx| provider.format_typed(character, editor, window, cx));
        }
    }

    /// Whether a snippet's places or a new name are being filled in.
    pub(super) fn fills_in(&self) -> bool {
        !self.templates.is_empty() || self.renaming.is_some()
    }

    /// Lets the user type a new name over `place` for the thing at `offset` called `name`; `others`
    /// are its other places in the file.
    pub fn start_renaming(&mut self, offset: usize, place: Range<usize>, name: String, others: Vec<Range<usize>>, cx: &mut Context<Self>) {
        if self.renaming.is_some() || place.end > self.document.len_chars() {
            return;
        }
        let text = self.document.text(place.start, place.end);
        let mut places = vec![place.clone()];
        for other in others {
            let is_apart = places.iter().all(|place| other.end < place.start || place.end < other.start);
            if is_apart && other.end <= self.document.len_chars() && self.document.text(other.start, other.end) == text {
                places.push(other);
            }
        }
        places.sort_by_key(|place| place.start);
        let typed_in = places.iter().position(|other| *other == place).unwrap_or_default();
        // What is typed now is a step of its own, which is taken back later.
        if let Some(last) = self.undo.last_mut() {
            last.typing = false;
        }
        self.templates.clear();
        let (before, caret_before, steps) = (self.document.clone(), self.caret, self.undo.len());
        self.renaming =
            Some(Renaming { offset, name: name.clone(), original: text.clone(), places, typed_in, before, caret_before, steps });
        if text != name {
            // RefactoringBundle `renaming.command.name`.
            self.in_named_command(Some(format!("Renaming {text}").into()), |this| this.edit(place.start, place.end, &name, false, cx));
        }
        self.anchor = (!name.is_empty()).then(|| self.position_of(place.start));
        self.move_caret(self.position_of(place.start + name.chars().count()), cx);
        self.update_stripe_marks(cx);
        cx.notify();
    }

    pub(super) fn renaming_changed(&mut self, start: usize, end: usize, inserted: usize) {
        if let Some(renaming) = &mut self.renaming {
            renaming.changed(start, end, inserted);
        }
    }

    /// Before an edit: one outside of the name ends the renaming, and what was typed stays
    /// (`myDocumentChangesTerminateTemplate`), as one step to undo.
    pub(super) fn leave_renaming(&mut self, start: usize, end: usize, cx: &mut Context<Self>) {
        let is_outside = |renaming: &Renaming| start < renaming.place().start || end > renaming.place().end;
        if !self.renaming.as_ref().is_some_and(is_outside) {
            return;
        }
        let Some(renaming) = self.renaming.take() else { return };
        self.update_stripe_marks(cx);
        cx.notify();
        if self.undo.len() <= renaming.steps {
            return;
        }
        let (Some(first), Some(last)) = (renaming.places.first(), renaming.places.last()) else { return };
        let changed = (first.start, self.document.len_chars() - last.end);
        let after = self.undo.last().and_then(|step| step.after).unwrap_or(self.own_caret());
        self.join_steps(renaming.steps, &renaming.before, changed, CaretState::at(renaming.caret_before), after);
    }

    /// Makes what was done since there were `steps` to undo, when the text was `before`, one step. It changed the text from
    /// `changed.0` on, but for the last `changed.1` characters.
    pub(super) fn join_steps(
        &mut self,
        steps: usize,
        before: &Document,
        changed: (usize, usize),
        caret_before: CaretState,
        after: CaretState,
    ) {
        let (start, rest) = changed;
        let name = self.undo.get(steps).and_then(|step| step.name.clone());
        self.undo.truncate(steps);
        self.undo.push(Edit {
            extra_before: Vec::new(),
            extra_after: Vec::new(),
            start,
            removed: before.text(start, before.len_chars() - rest),
            inserted: self.document.text(start, self.document.len_chars() - rest),
            caret_before,
            after: Some(after),
            typing: false,
            name,
            command: None,
            transparent: false,
            unseen: false,
            asks: false,
        });
    }

    /// After an edit: what is typed is at the name's other places too.
    pub(super) fn repeat_name(&mut self, cx: &mut Context<Self>) {
        let Some(renaming) = &self.renaming else { return };
        let (typed_in, count) = (renaming.typed_in, renaming.places.len());
        let typed = self.document.text(renaming.place().start, renaming.place().end);
        self.write_places((0..count).filter(|index| *index != typed_in), &typed, cx);
    }

    /// Puts `text` at some of the name's places; the caret and what is shown stay where they are.
    fn write_places(&mut self, places: impl Iterator<Item = usize>, text: &str, cx: &mut Context<Self>) {
        let Some(renaming) = &self.renaming else { return };
        let place = |index: usize| renaming.places[index].clone();
        let mut edits: Vec<_> = places.map(place).map(|place| (place, text.to_owned())).collect();
        edits.retain(|(place, text)| self.document.text(place.start, place.end) != *text);
        let own = self.own_caret().moved(|at| offset_after(self.char_index(at), &edits));
        self.without_scrolling(|this| {
            if edits.len() <= MOST_APART {
                for (Range { start, end }, text) in edits.iter().rev() {
                    this.apply(*start, *end, text, None, cx);
                }
            } else {
                this.apply_together(&edits, cx);
            }
        });
        self.put_own_caret(own.moved(|at| self.position_of(at)));
    }

    /// Makes the edits as one change from the first to the last.
    fn apply_together(&mut self, edits: &[(Range<usize>, String)], cx: &mut Context<Self>) {
        let (Some((first, _)), Some((last, _))) = (edits.first(), edits.last()) else { return };
        let (start, end) = (first.start, last.end);
        let mut together = String::new();
        let mut from = start;
        let mut renaming = self.renaming.take();
        for (place, text) in edits {
            together.push_str(&self.document.text(from, place.start));
            together.push_str(text);
            from = place.end;
        }
        // From the last, as each leaves those before it where they are.
        for (place, text) in edits.iter().rev() {
            if let Some(renaming) = &mut renaming {
                renaming.changed(place.start, place.end, text.chars().count());
            }
        }
        self.apply(start, end, &together, None, cx);
        self.renaming = renaming;
    }

    /// Puts the text back as it was (`restoreDocument`).
    pub(super) fn restore_name(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(renaming) = &self.renaming else { return false };
        let count = renaming.places.len();
        let original = renaming.original.clone();
        self.write_places(0..count, &original, cx);
        if let Some(renaming) = self.renaming.take() {
            self.undo.truncate(renaming.steps);
            self.redo.clear();
        }
        self.update_stripe_marks(cx);
        cx.notify();
        true
    }

    /// The keys while a name is typed; whether the action was one.
    pub(super) fn renaming_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(renaming) = &self.renaming else { return false };
        match id {
            "EditorEnter" | "EditorTab" => {
                let (place, caret) = (renaming.place(), self.caret_offset());
                if !(place.start..=place.end).contains(&caret) {
                    return false;
                }
                let new_name = self.document.text(place.start, place.end);
                let (offset, name) = (renaming.offset, renaming.name.clone());
                self.anchor = None;
                self.restore_name(cx);
                if let Some(provider) = self.refactoring.clone().filter(|_| !new_name.trim().is_empty() && new_name != name) {
                    // Whoever is asked hears first that the text is as it was, which takes some steps.
                    cx.spawn_in(window, async move |this, cx| {
                        let Some(editor) = this.upgrade() else { return };
                        cx.update(|window, cx| provider.rename(offset, name, new_name, editor, window, cx)).ok();
                    })
                    .detach();
                }
                true
            }
            // `EscapeHandler`: the selection goes first.
            "EditorEscape" => {
                if self.anchor.take().is_none() {
                    self.restore_name(cx);
                }
                cx.notify();
                true
            }
            "$Undo" | "$Redo" => self.restore_name(cx),
            _ => false,
        }
    }

    /// The place typed in, to outline.
    pub(super) fn renamed_place(&self) -> Option<Range<usize>> {
        self.renaming.as_ref().map(|renaming| renaming.place().clone())
    }

    /// The name's places, and whether each is the one typed in (`variableHighlights`).
    pub(super) fn renamed_places(&self) -> impl Iterator<Item = (&Range<usize>, bool)> {
        let places = self
            .renaming
            .iter()
            .flat_map(|renaming| renaming.places.iter().enumerate().map(|(index, place)| (place, index == renaming.typed_in)));
        places.filter(|(place, _)| !place.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_follow_the_text() {
        let mut renaming = Renaming {
            offset: 6,
            name: "abc".into(),
            original: "abc".into(),
            places: vec![0..3, 5..8, 10..13],
            typed_in: 1,
            before: Arc::new(Document::from_text("abc, abc, abc")),
            caret_before: Position::default(),
            steps: 0,
        };
        // Typed over, then at its end.
        renaming.changed(5, 8, 1);
        renaming.changed(6, 6, 1);
        assert_eq!(renaming.places, [0..3, 5..7, 9..12]);
        renaming.changed(0, 3, 2);
        assert_eq!(renaming.places, [0..2, 4..6, 8..11]);
        // Emptied, then typed into.
        renaming.changed(4, 6, 0);
        assert_eq!(*renaming.place(), 4..4);
        renaming.changed(4, 4, 2);
        assert_eq!(renaming.places, [0..2, 4..6, 8..11]);
    }
}
