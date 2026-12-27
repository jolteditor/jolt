// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/ui/VerticalSeparatorComponent.java
// - plugins/git4idea/backend/src/index/GitStageLineStatusTracker.kt (MyLineStatusMarkerPopupRenderer)
// - plugins/git4idea/backend/src/index/StagePopupVerticalLayout.kt

//! What a marker's popup has with git's staging area: links that stage the change and take it back, and for a change of which only
//! a part is staged, both the staged lines and the last commit's.

use std::ops::Range;
use std::sync::Arc;

use gpui::{App, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div, px};
use jolt_diff::DiffFragment;
use jolt_editor::line_status::StagedLines;
use jolt_ui::ActiveTheme as _;
use jolt_ui::link_label::LinkLabel;
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts};

use super::LineStatusPopup;
use crate::diff_viewer::DiffType;

/// `VerticalSeparatorComponent`: its width, where its line is and how far from its top and bottom the line stays.
const SEPARATOR_WIDTH: f32 = 7.;
const SEPARATOR_LINE_X: f32 = 3.;
const SEPARATOR_GAP: f32 = 2.;
/// `createStageLinksPanel`'s struts and its border at the right.
const GAP_BEFORE_LINKS: f32 = 10.;
const GAP_BETWEEN_LINKS: f32 = 16.;
const GAP_AFTER_LINKS: f32 = 10.;

/// What the index has where the popup's change is.
pub(crate) struct Staging {
    pub lines: StagedLines,
    pub text: Arc<String>,
}

impl Staging {
    /// Whether the staged lines are neither the document's nor the last commit's.
    pub(super) fn has_both(&self) -> bool {
        self.lines.has_staged && self.lines.has_unstaged
    }
}

/// The links beside the toolbar.
pub(super) struct Links {
    /// Whether it stages, its text and how wide that is.
    links: Vec<(bool, SharedString, f32)>,
}

impl Links {
    pub fn new(lines: &StagedLines, window: &Window, cx: &App) -> Self {
        let link = |stages: bool, key: &str| {
            let text = ActionTexts::message("messages.GitBundle", key, &[], cx).unwrap_or_default();
            let width = LinkLabel::size(&text, false, window, cx).0;
            (stages, text, width)
        };
        let stage = lines.has_unstaged.then(|| link(true, "action.label.add.unstaged.range"));
        let unstage = lines.has_staged.then(|| link(false, "action.label.reset.staged.range"));
        Self { links: stage.into_iter().chain(unstage).collect() }
    }

    pub fn width(&self) -> f32 {
        let gaps = self.links.len().saturating_sub(1) as f32 * GAP_BETWEEN_LINKS;
        let texts: f32 = self.links.iter().map(|(_, _, width)| width).sum();
        SEPARATOR_WIDTH + GAP_BEFORE_LINKS + texts + gaps + GAP_AFTER_LINKS
    }

    pub fn render(&self, height: f32, window: &Window, cx: &mut Context<LineStatusPopup>) -> impl IntoElement + use<> {
        // `CustomFrameDecorations.separatorForeground`.
        let color = cx.theme().color_or("Separator.separatorColor", 0x393B40);
        let line =
            div().absolute().left(px(SEPARATOR_LINE_X)).top(px(SEPARATOR_GAP)).w(px(1.)).h(px(height - 2.5 * SEPARATOR_GAP)).bg(color);
        let links = self.links.iter().map(|(stages, text, _)| {
            let stages = *stages;
            let (id, key, action) = if stages {
                ("lst-stage", "action.label.add.unstaged.range.tooltip", "Git.Stage.Add")
            } else {
                ("lst-unstage", "action.label.reset.staged.range.tooltip", "Git.Stage.Reset")
            };
            let link = LinkLabel::new(id, text.clone()).on_click(cx.listener(move |this, _, window, cx| this.stage(stages, window, cx)));
            let tooltip = ActionTexts::message("messages.GitBundle", key, &[], cx).unwrap_or_default();
            jolt_ui::help_tooltip::HelpTooltip::by_place(move |_, _| Some(tooltip.clone()))
                .appendix(ActionShortcuts::text(action, cx))
                .wrap(div().id((id, 0usize)).child(link), (id, 1usize))
        });
        // `BoxLayout` puts them in whole pixels.
        let link_height = LinkLabel::size("", false, window, cx).1;
        let top = ((height - link_height) / 2.).floor();
        div()
            .flex()
            .flex_none()
            .h(px(height))
            .w(px(self.width()))
            .child(div().relative().flex_none().w(px(SEPARATOR_WIDTH)).h_full().child(line))
            .child(div().flex().items_start().pt(px(top)).pl(px(GAP_BEFORE_LINKS)).gap(px(GAP_BETWEEN_LINKS)).children(links))
    }
}

/// `StagePopupVerticalLayout`: how high two panes are that would like to be so high, in `height`.
pub(super) fn pane_heights(preferred: (f32, f32), height: f32) -> (f32, f32) {
    let half = (height / 2.).floor();
    match (preferred.0 > half, preferred.1 > half) {
        (true, true) => (half, height - half),
        (true, false) => (height - preferred.1, preferred.1),
        (false, true) => (preferred.0, height - preferred.0),
        (false, false) => preferred,
    }
}

/// `WordDiffMerger`: the words of the document that differ from the staged lines or the last commit's.
pub(super) fn merged_words(staged: &[DiffFragment], vcs: &[DiffFragment]) -> Vec<(Range<usize>, DiffType)> {
    let mut words: Vec<_> = staged.iter().chain(vcs).collect();
    words.sort_by_key(|word| word.start_offset2);
    let mut merged: Vec<(Range<usize>, DiffType)> = Vec::new();
    for word in words {
        let kind = super::kind_of(word);
        match merged.last_mut().filter(|(last, _)| word.start_offset2 <= last.end) {
            Some((last, last_kind)) => {
                last.end = last.end.max(word.end_offset2);
                if *last_kind != kind {
                    *last_kind = DiffType::Modified;
                }
            }
            None => merged.push((word.start_offset2..word.end_offset2, kind)),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panes_share_a_low_popup() {
        assert_eq!(pane_heights((40., 50.), 200.), (40., 50.));
        assert_eq!(pane_heights((150., 50.), 180.), (130., 50.));
        assert_eq!(pane_heights((50., 150.), 180.), (50., 130.));
        assert_eq!(pane_heights((150., 150.), 181.), (90., 91.));
    }

    #[test]
    fn words_of_both_comparisons_are_one() {
        let word = |start1, end1, start_offset2, end_offset2| DiffFragment {
            start_offset1: start1,
            end_offset1: end1,
            start_offset2,
            end_offset2,
        };
        let merged = merged_words(&[word(0, 0, 2, 4), word(9, 9, 20, 22)], &[word(1, 3, 4, 6), word(5, 5, 20, 21), word(7, 8, 30, 30)]);
        assert_eq!(merged, [(2..6, DiffType::Modified), (20..22, DiffType::Inserted), (30..30, DiffType::Deleted)]);
    }
}
