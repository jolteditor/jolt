// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/DaemonTooltipActionProvider.kt
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/tooltips/TooltipActionProvider.java
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/ShowIntentionActionsHandler.kt

//! What can be done at a place in the text: the quick fixes of its problems, and other actions.

use std::ops::Range;

use jolt_ui::highlight_hover_popup::SHOW_ACTIONS;

use super::*;
use crate::Severity;

/// Something to do (`IntentionAction`).
#[derive(Clone)]
pub struct ContextAction {
    pub text: SharedString,
    /// The severity of the problem that it fixes, if it fixes one.
    pub fixes: Option<Severity>,
    pub run: Rc<dyn Fn(&mut Window, &mut App)>,
    pub changed: Option<ChangedText>,
}

/// Finds what an action would make of the file's text, if it changes it.
pub type ChangedText = Rc<dyn Fn(&mut App) -> gpui::Task<Option<String>>>;

/// Which actions to find.
#[derive(Clone, Debug, PartialEq)]
pub enum ActionRequest {
    /// The fixes of one problem, by its characters and message.
    Problem(Range<usize>, SharedString),
    /// The fixes of the problems at an offset.
    Fixes(usize),
    /// All that can be done at the caret, with the selection or an empty range there.
    All(usize, Range<usize>),
}

/// Finds actions, if there is anyone to ask.
pub type ActionProvider = Rc<dyn Fn(ActionRequest, &mut App) -> Option<gpui::Task<Vec<ContextAction>>>>;

/// `TooltipActionProvider.isShowActions`: whether a problem's popup shows its quick fix.
pub struct ShowQuickFixes {
    pub shown: bool,
    /// Keeps the choice.
    pub save: fn(bool),
}

impl gpui::Global for ShowQuickFixes {}

impl ShowQuickFixes {
    pub(super) fn get(cx: &App) -> bool {
        cx.try_global::<Self>().is_none_or(|setting| setting.shown)
    }

    pub(super) fn set(shown: bool, cx: &mut App) {
        if cx.has_global::<Self>() {
            let setting = cx.global_mut::<Self>();
            setting.shown = shown;
            (setting.save)(shown);
        } else {
            cx.set_global(Self { shown, save: |_| {} });
        }
    }
}

impl Editor {
    /// Asks `provider` for what can be done in the text.
    pub fn set_action_provider(&mut self, provider: Option<ActionProvider>) {
        self.action_provider = provider;
    }

    /// Asks for all that can be done at the caret.
    pub fn context_actions(&self, cx: &mut App) -> Option<gpui::Task<Vec<ContextAction>>> {
        let caret = self.caret_offset();
        let selected = self.selection().map(|(start, end)| self.char_index(start)..self.char_index(end));
        self.action_provider.clone()?(ActionRequest::All(caret, selected.unwrap_or(caret..caret)), cx)
    }

    /// Asks for the fixes of a problem.
    pub fn problem_fixes(&self, problem: &crate::Diagnostic, cx: &mut App) -> Option<gpui::Task<Vec<ContextAction>>> {
        self.action_provider.clone()?(ActionRequest::Problem(problem.range.clone(), problem.message.clone()), cx)
    }

    /// Asks for the first fix of the problem at `offset`: of its worst problems, which are the ones a
    /// popup shows.
    pub(super) fn first_fix(&self, offset: usize, cx: &mut App) -> Option<gpui::Task<Option<ContextAction>>> {
        let worst = self.severity_at(offset)?;
        let found = self.action_provider.clone()?(ActionRequest::Fixes(offset), cx)?;
        Some(cx.spawn(async move |_| found.await.into_iter().find(|action| action.fixes == Some(worst))))
    }

    /// `DaemonTooltipAction.execute` and `showAllActions`: the caret goes to the problem unless it is in it.
    pub(super) fn go_to_problem(&mut self, problem: &Range<usize>, cx: &mut Context<Self>) {
        if !(problem.start..=problem.end).contains(&self.caret_offset()) {
            self.secondary.clear();
            self.anchor = None;
            let scroll = self.scroll;
            self.move_caret(self.position_of(problem.start), cx);
            self.scroll = scroll;
        }
        cx.notify();
    }

    /// `showAllActions`.
    pub(super) fn show_all_actions(&mut self, problem: &Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.anchor = None;
        self.go_to_problem(problem, cx);
        window.focus(&self.focus_handle, cx);
        window.dispatch_action(Box::new(PerformAction { id: SHOW_ACTIONS.into() }), cx);
    }

    /// Makes several replacements, in order and apart, as one undoable edit, each as
    /// [`Self::replace_text`] makes one.
    pub fn replace_ranges(&mut self, edits: &[(Range<usize>, String)], cx: &mut Context<Self>) {
        let (Some((first, _)), Some((last, _))) = (edits.first(), edits.last()) else { return };
        let (start, end) = (first.start, last.end);
        let mut text = String::new();
        let mut from = start;
        for (range, replacement) in edits {
            text.push_str(&self.document.text(from, range.start));
            text.push_str(replacement);
            from = range.end;
        }
        let caret = self.follow_edits(self.char_index(self.caret), edits);
        let anchor = self.anchor.map(|anchor| self.follow_edits(self.char_index(anchor), edits));
        self.replace_text(start, end, &text, cx);
        self.caret = self.position_of(caret);
        self.anchor = anchor.map(|anchor| self.position_of(anchor)).filter(|anchor| *anchor != self.caret);
        self.remember_caret();
        cx.notify();
    }

    /// Where an offset is after `edits`. In a part that is replaced it goes by how the texts differ: some servers
    /// replace much more than what changes.
    fn follow_edits(&self, offset: usize, edits: &[(Range<usize>, String)]) -> usize {
        let Some(index) = edits.iter().position(|(range, _)| range.start < offset && offset < range.end) else {
            return offset_after(offset, edits);
        };
        let (range, text) = &edits[index];
        let delta: isize = edits[..index].iter().map(|(range, text)| text.chars().count() as isize - range.len() as isize).sum();
        let within = offset_after(offset - range.start, &differences(&self.document.text(range.start, range.end), text));
        range.start.saturating_add_signed(delta) + within
    }

    /// [`Self::replace_ranges`], then goes through the places of the snippet that one of the texts
    /// came from (`LspLiveSnippet`): `live` has its index and the snippet.
    pub fn replace_ranges_with_snippet(&mut self, edits: &[(Range<usize>, String)], live: Option<(usize, &str)>, cx: &mut Context<Self>) {
        self.replace_ranges(edits, cx);
        if let Some((index, snippet)) = live
            && let Some((range, _)) = edits.get(index)
        {
            let before = &edits[..index];
            let delta: isize = before.iter().map(|(range, text)| text.chars().count() as isize - range.len() as isize).sum();
            self.start_template(range.start.saturating_add_signed(delta), &super::snippet::Snippet::parse(snippet, |_| None), cx);
        }
    }
}

/// What makes one text like another, by characters.
fn differences(old: &str, new: &str) -> Vec<(Range<usize>, String)> {
    let (old, new) = (jolt_diff::Utf16Text::new(old), jolt_diff::Utf16Text::new(new));
    let edit = |fragment: jolt_diff::DiffFragment| {
        let range = old.char_offset(fragment.start_offset1)..old.char_offset(fragment.end_offset1);
        (range, String::from_utf16_lossy(&new.units[fragment.start_offset2..fragment.end_offset2]))
    };
    let whole = |_| vec![(0..old.char_offset(old.units.len()), String::from_utf16_lossy(&new.units))];
    let fragments = jolt_diff::compare_chars(&old.units, &new.units, jolt_diff::ComparisonPolicy::Default);
    fragments.map(|fragments| fragments.into_iter().map(edit).collect()).unwrap_or_else(whole)
}

/// Where an offset is after `edits`, moving as [`Editor::replace_text`] says.
pub(super) fn offset_after(offset: usize, edits: &[(Range<usize>, String)]) -> usize {
    let mut delta = 0;
    for (range, text) in edits {
        if range.start < offset && offset < range.end {
            return range.start.saturating_add_signed(delta);
        }
        if offset > range.end || (offset == range.end && !range.is_empty()) {
            delta += text.chars().count() as isize - range.len() as isize;
        }
    }
    offset.saturating_add_signed(delta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differences_are_as_small_as_they_can_be() {
        assert_eq!(differences("é a=1;", "é a = 1;"), [(3..3, " ".to_owned()), (4..4, " ".to_owned())]);
        assert_eq!(differences("", "ab"), [(0..0, "ab".to_owned())]);
        assert_eq!(differences("ab", "ab"), []);
    }

    #[test]
    fn an_offset_follows_the_edits() {
        // "ab cd ef" to "Xab  efgh".
        let edits = [(0..0, "X".to_owned()), (3..5, String::new()), (8..8, "gh".to_owned())];
        let after = [0, 1, 4, 5, 8].map(|offset| offset_after(offset, &edits));
        assert_eq!(after, [0, 2, 4, 4, 7]);
        assert_eq!(offset_after(2, &[(0..1, "12".to_owned()), (1..5, "z".to_owned())]), 2);
    }
}
