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
}

impl LogOption {
    const ALL: [Self; 2] = [Self::CommitDate, Self::ChangesToParents];

    /// What it is stored under (`VcsLogApplicationSettings.State`).
    fn key(self) -> &'static str {
        match self {
            Self::CommitDate => "Vcs.Log.PREFER_COMMIT_DATE",
            Self::ChangesToParents => "Vcs.Log.SHOW_CHANGES_FROM_PARENTS",
        }
    }

    /// The action that turns it over.
    pub fn action(self) -> &'static str {
        match self {
            Self::CommitDate => "Vcs.Log.PreferCommitDate",
            Self::ChangesToParents => "Vcs.Log.ShowChangesFromParents",
        }
    }

    pub fn is_on(self, cx: &App) -> bool {
        cx.try_global::<LogOptions>().is_some_and(|options| options.0[self as usize])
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogOptions([bool; LogOption::ALL.len()]);

impl Global for LogOptions {}

/// Reads the options, and stores them when they change.
pub(crate) fn load(cx: &mut App) {
    let stored = |option: LogOption| AppProperties::get(option.key()).and_then(|value| value.as_bool()).unwrap_or(false);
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
