// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/commit/CommitProgressPanel.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/FixedSizeScrollPanel.kt
// - plugins/git4idea/backend/src/index/ui/GitStageCommitPanel.kt (GitStageCommitProgressPanel)

//! What is missing for a commit, in the error color over the buttons.

use gpui::{App, Entity, FontWeight, IntoElement, ParentElement as _, ScrollHandle, SharedString, Styled as _, div, px};
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::{ActiveTheme as _, FontMetrics, icon};

const VCS: &str = "messages.VcsBundle";
const GIT: &str = "messages.GitBundle";

/// The label's icon (`AllIcons.General.Error`) and `JLabel`'s `iconTextGap`.
const ICON_SIZE: i32 = 16;
const ICON_TEXT_GAP: f32 = 4.;
/// `UISpec.bottomComponentBorder`'s top and bottom.
const INSET_Y: f32 = 4.;

/// What a commit that was asked for lacks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Missing {
    pub message: bool,
    pub changes: bool,
    /// Files with conflicts that aren't resolved, in the staging area.
    pub resolution: bool,
}

impl Missing {
    /// `buildErrorText`: a bundle and the key in it. With the staging area, `commits_all` if it takes what isn't staged.
    fn text_key(self, staging: bool, commits_all: bool) -> Option<(&'static str, &'static str)> {
        Some(match (staging, self.changes, self.message) {
            (true, ..) if self.resolution => (GIT, "error.unresolved.conflicts"),
            (true, true, true) if commits_all => (GIT, "error.no.changed.files.no.commit.message"),
            (true, true, true) => (GIT, "error.no.staged.changes.no.commit.message"),
            (true, true, false) if commits_all => (GIT, "error.no.changed.files.to.commit"),
            (true, true, false) => (GIT, "error.no.staged.changes.to.commit"),
            (false, true, true) => (VCS, "error.no.changes.no.commit.message"),
            (false, true, false) => (VCS, "error.no.changes.to.commit"),
            (_, false, true) => (VCS, "error.no.commit.message"),
            (_, false, false) => return None,
        })
    }

    pub fn text(self, staging: bool, commits_all: bool, cx: &App) -> Option<SharedString> {
        let (bundle, key) = self.text_key(staging, commits_all)?;
        ActionTexts::message(bundle, key, &[], cx)
    }
}

pub(super) struct ProgressPanel {
    pub error: Option<SharedString>,
    scroll: ScrollHandle,
    vertical: Entity<Scrollbar>,
    horizontal: Entity<Scrollbar>,
}

impl ProgressPanel {
    pub fn new(cx: &mut App) -> Self {
        let scroll = ScrollHandle::new();
        let (vertical, horizontal) = (scrollbar::for_handle(&scroll, cx), scrollbar::for_handle_horizontal(&scroll, cx));
        Self { error: None, scroll, vertical, horizontal }
    }

    /// The panel, `inset` from the sides; none with nothing to say. A text too long scrolls.
    pub fn render(&self, inset: f32, cx: &App) -> Option<impl IntoElement> {
        let error = self.error.clone()?;
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let height = metrics.height.max(ICON_SIZE);
        let label = div()
            .flex()
            .flex_none()
            .h(px(height as f32))
            .child(div().flex_none().pt(px((height / 2 - ICON_SIZE / 2) as f32)).child(icon("expui/status/error.svg")))
            .child(
                div()
                    .flex_none()
                    .pl(px(ICON_TEXT_GAP))
                    .pt(metrics.top_for_baseline(metrics.label_baseline(0, height)))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(theme.color_or("Label.errorForeground", 0xF0717A))
                    .child(error),
            );
        let pane = scrollbar::scroll_pane("commit-progress", label, &self.scroll, &self.vertical, &self.horizontal, cx);
        // The border is the scroll pane's own, around its viewport.
        Some(div().flex_none().px(px(inset)).py(px(INSET_Y)).child(pane.h(px(height as f32)).w_full()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_is_missing() {
        let missing = |message, changes, resolution| Missing { message, changes, resolution };
        let key = |missing: Missing, staging, all| missing.text_key(staging, all).map(|(_, key)| key);
        assert_eq!(key(missing(false, false, false), false, false), None);
        assert_eq!(key(missing(true, false, false), false, false), Some("error.no.commit.message"));
        assert_eq!(key(missing(false, true, false), false, false), Some("error.no.changes.to.commit"));
        assert_eq!(key(missing(true, true, false), false, false), Some("error.no.changes.no.commit.message"));
        assert_eq!(key(missing(true, true, true), true, false), Some("error.unresolved.conflicts"));
        assert_eq!(key(missing(true, true, false), true, false), Some("error.no.staged.changes.no.commit.message"));
        assert_eq!(key(missing(false, true, false), true, true), Some("error.no.changed.files.to.commit"));
        assert_eq!(key(missing(true, false, false), true, true), Some("error.no.commit.message"));
    }
}
