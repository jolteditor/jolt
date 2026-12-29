// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-api/shared/src/com/intellij/openapi/vcs/VcsApplicationSettings.java
// - platform/vcs-impl/resources/META-INF/VcsExtensions.xml
// - plugins/git4idea/backend/src/index/ui/GitStageUiSettings.kt

//! The options that version control has in all projects.

use gpui::App;

use crate::app_flags::{self, AppFlag};

/// An option that is on or off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VcsAppOption {
    /// `VcsApplicationSettings.SHOW_EDITOR_PREVIEW_ON_DOUBLE_CLICK`: a double click on a changed file compares it rather than
    /// opening it.
    CompareOnDoubleClick,
    /// `GitStageUiApplicationSettings.isCommitAllEnabled`: a commit with nothing staged takes all changes.
    CommitAll,
    /// `CloseWindowedFloatingTwOnCommit`: a commit hides the Commit tool window that is a window of its own.
    HideWindowOnCommit,
}

impl AppFlag for VcsAppOption {
    const ALL: &'static [Self] = &[Self::CompareOnDoubleClick, Self::CommitAll, Self::HideWindowOnCommit];

    fn key(self) -> &'static str {
        match self {
            Self::CompareOnDoubleClick => "SHOW_EDITOR_PREVIEW_ON_DOUBLE_CLICK",
            Self::CommitAll => "Git.Stage.isCommitAllEnabled",
            Self::HideWindowOnCommit => "vcs.non.modal.commit.close.in.windowed.mode",
        }
    }

    fn is_on_at_first(self) -> bool {
        true
    }
}

impl VcsAppOption {
    pub fn is_on(self, cx: &App) -> bool {
        app_flags::is_on(self, cx)
    }

    pub fn set(self, on: bool, cx: &mut App) {
        app_flags::set(self, on, cx);
    }

    pub fn toggle(self, cx: &mut App) {
        self.set(!self.is_on(cx), cx);
    }
}
