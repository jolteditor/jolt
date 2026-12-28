// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsLogApplicationSettings.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/CommonUiProperties.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/MainVcsLogUiProperties.java

//! The options that Git's log has in all projects.

use gpui::{App, Global};

use crate::AppProperties;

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

impl LogOption {
    const ALL: [Self; 8] = [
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
        match Self::ALL.into_iter().find(|option| option.action() == action) {
            Some(Self::PreviewAtTheBottom) => Self::PreviewAtTheBottom.set(true, cx),
            None if action == "Vcs.Log.MoveDiffPreviewToRight" => Self::PreviewAtTheBottom.set(false, cx),
            Some(option) => option.toggle(cx),
            None => return false,
        }
        true
    }

    /// Whether it is on unless it was turned off (`VcsLogApplicationSettings.State`).
    fn is_on_at_first(self) -> bool {
        matches!(self, Self::CompactReferences | Self::PreviewAtTheBottom | Self::IssuePreview)
    }

    pub fn is_on(self, cx: &App) -> bool {
        cx.try_global::<LogOptions>().copied().unwrap_or_default().0[self as usize]
    }

    pub fn set(self, on: bool, cx: &mut App) {
        let mut options = cx.try_global::<LogOptions>().copied().unwrap_or_default();
        options.0[self as usize] = on;
        cx.set_global(options);
    }

    pub fn toggle(self, cx: &mut App) {
        self.set(!self.is_on(cx), cx);
    }
}

/// Every [`LogOption`], for those that follow them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogOptions([bool; LogOption::ALL.len()]);

impl Default for LogOptions {
    fn default() -> Self {
        Self(LogOption::ALL.map(LogOption::is_on_at_first))
    }
}

impl Global for LogOptions {}

/// `CommonUiProperties.SHOW_ISSUE_PREVIEW_ON_HOVER_DELAY`, in milliseconds.
const ISSUE_PREVIEW_DELAY: &str = "Vcs.Log.SHOW_ISSUE_PREVIEW_ON_HOVER_DELAY";

pub(crate) fn issue_preview_delay() -> u32 {
    AppProperties::get(ISSUE_PREVIEW_DELAY).and_then(|value| value.as_u64()?.try_into().ok()).unwrap_or(500)
}

pub(crate) fn set_issue_preview_delay(delay: u32) {
    AppProperties::set(ISSUE_PREVIEW_DELAY, delay.into());
}

/// Reads the options, and stores them when they change.
pub(crate) fn load(cx: &mut App) {
    let stored = |option: LogOption| AppProperties::get(option.key()).and_then(|value| value.as_bool()).unwrap_or(option.is_on_at_first());
    let mut known = LogOptions(LogOption::ALL.map(stored));
    cx.set_global(known);
    cx.observe_global::<LogOptions>(move |cx| {
        let options = *cx.global::<LogOptions>();
        for option in LogOption::ALL {
            let on = options.0[option as usize];
            if on != known.0[option as usize] {
                AppProperties::set(option.key(), on.into());
            }
        }
        known = options;
    })
    .detach();
}
