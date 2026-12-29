// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsLogApplicationSettings.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/CommonUiProperties.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/MainVcsLogUiProperties.java

//! The options that Git's log has in all projects.

use gpui::App;

use crate::AppProperties;
use crate::app_flags::{self, AppFlag, AppFlags};

/// An option that is on or off (`VcsLogUiProperty<Boolean>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogOption {
    /// `CommonUiProperties.PREFER_COMMIT_DATE`: when commits were made rather than their changes written, in annotations too.
    CommitDate,
    /// `MainVcsLogUiProperties.SHOW_CHANGES_FROM_PARENTS`: what a merge changed as against each of its parents.
    ChangesToParents,
    /// `CommonUiProperties.COMPACT_REFERENCES_VIEW`: one label for a commit's branches and tags.
    CompactReferences,
    /// `CommonUiProperties.SHOW_TAG_NAMES`.
    TagNames,
    /// `CommonUiProperties.LABELS_LEFT_ALIGNED`: the labels before the commit's message.
    ReferencesOnTheLeft,
    /// `CommonUiProperties.SHOW_DIFF_PREVIEW`: a comparison of the changes selected.
    DiffPreview,
    /// `MainVcsLogUiProperties.DIFF_PREVIEW_VERTICAL_SPLIT`: that below the rest, not beside it.
    PreviewAtTheBottom,
    /// `CommonUiProperties.SHOW_ISSUE_PREVIEW_ON_HOVER`.
    IssuePreview,
}

impl AppFlag for LogOption {
    const ALL: &'static [Self] = &[
        Self::CommitDate,
        Self::ChangesToParents,
        Self::CompactReferences,
        Self::TagNames,
        Self::ReferencesOnTheLeft,
        Self::DiffPreview,
        Self::PreviewAtTheBottom,
        Self::IssuePreview,
    ];

    /// What it is stored under (`VcsLogApplicationSettings.State`).
    fn key(self) -> &'static str {
        match self {
            Self::CommitDate => "Vcs.Log.PREFER_COMMIT_DATE",
            Self::ChangesToParents => "Vcs.Log.SHOW_CHANGES_FROM_PARENTS",
            Self::CompactReferences => "Vcs.Log.COMPACT_REFERENCES_VIEW",
            Self::TagNames => "Vcs.Log.SHOW_TAG_NAMES",
            Self::ReferencesOnTheLeft => "Vcs.Log.LABELS_LEFT_ALIGNED",
            Self::DiffPreview => "Vcs.Log.SHOW_DIFF_PREVIEW",
            Self::PreviewAtTheBottom => "Vcs.Log.DIFF_PREVIEW_VERTICAL_SPLIT",
            Self::IssuePreview => "Vcs.Log.SHOW_ISSUE_PREVIEW_ON_HOVER",
        }
    }

    /// `VcsLogApplicationSettings.State`.
    fn is_on_at_first(self) -> bool {
        matches!(self, Self::CompactReferences | Self::PreviewAtTheBottom | Self::IssuePreview)
    }
}

impl LogOption {
    /// The action that turns it over, or on ([`Self::perform`]).
    pub fn action(self) -> &'static str {
        match self {
            Self::CommitDate => "Vcs.Log.PreferCommitDate",
            Self::ChangesToParents => "Vcs.Log.ShowChangesFromParents",
            Self::CompactReferences => "Vcs.Log.CompactReferencesView",
            Self::TagNames => "Vcs.Log.ShowTagNames",
            Self::ReferencesOnTheLeft => "Vcs.Log.AlignLabels",
            Self::DiffPreview => "Vcs.Log.ShowDiffPreview",
            Self::PreviewAtTheBottom => "Vcs.Log.MoveDiffPreviewToBottom",
            Self::IssuePreview => "Vcs.Log.ShowIssuePreviewOnHover",
        }
    }

    /// Does what an action does with an option, if it is for one.
    pub fn perform(action: &str, cx: &mut App) -> bool {
        match Self::ALL.iter().copied().find(|option| option.action() == action) {
            Some(Self::PreviewAtTheBottom) => Self::PreviewAtTheBottom.set(true, cx),
            None if action == "Vcs.Log.MoveDiffPreviewToRight" => Self::PreviewAtTheBottom.set(false, cx),
            Some(option) => option.toggle(cx),
            None => return false,
        }
        true
    }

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

/// Every [`LogOption`], for those that follow them.
pub type LogOptions = AppFlags<LogOption>;

/// `CommonUiProperties.SHOW_ISSUE_PREVIEW_ON_HOVER_DELAY`, in milliseconds.
const ISSUE_PREVIEW_DELAY: &str = "Vcs.Log.SHOW_ISSUE_PREVIEW_ON_HOVER_DELAY";

pub(crate) fn issue_preview_delay() -> u32 {
    AppProperties::get(ISSUE_PREVIEW_DELAY).and_then(|value| value.as_u64()?.try_into().ok()).unwrap_or(500)
}

pub(crate) fn set_issue_preview_delay(delay: u32) {
    AppProperties::set(ISSUE_PREVIEW_DELAY, delay.into());
}
