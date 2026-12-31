// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/commit/message/CommitMessageInspectionProfile.java
// - platform/vcs-impl/src/com/intellij/vcs/commit/message/BodyLimitSettings.kt

//! Which rules a project's commit messages are checked by.

use gpui::{App, Global};
use jolt_editor::{FieldMargin, Severity};
use jolt_util::machine_path::MachinePath;
use serde_json::{Value, json};

use crate::ProjectProperties;
use crate::vcs_configuration::{VcsOption, is_on};

const PROPERTY: &str = "CommitMessageInspectionProfile";
const DEFAULT_MARGIN: usize = 72;

/// The checks there are, by their names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MessageInspection {
    SubjectBodySeparation,
    BodyLimit,
    SubjectLimit,
}

impl MessageInspection {
    pub const ALL: [Self; 3] = [Self::SubjectBodySeparation, Self::BodyLimit, Self::SubjectLimit];

    /// `getShortName`.
    fn id(self) -> &'static str {
        match self {
            Self::SubjectBodySeparation => "SubjectBodySeparation",
            Self::BodyLimit => "BodyLimit",
            Self::SubjectLimit => "SubjectLimit",
        }
    }

    /// Whether it has a right margin of its own.
    pub fn has_margin(self) -> bool {
        self != Self::SubjectBodySeparation
    }
}

/// How a check is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InspectionState {
    pub enabled: bool,
    pub severity: Severity,
    /// `RIGHT_MARGIN`.
    pub right_margin: usize,
}

/// All checks of a project's messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InspectionProfile([InspectionState; 3]);

impl Default for InspectionProfile {
    fn default() -> Self {
        Self([InspectionState { enabled: false, severity: Severity::Warning, right_margin: DEFAULT_MARGIN }; 3])
    }
}

/// `ProfileListener.profileChanged`: the profile or an option of some project's messages has changed.
pub struct CommitMessageSettings;

impl Global for CommitMessageSettings {}

impl CommitMessageSettings {
    pub fn changed(cx: &mut App) {
        cx.set_global(Self);
    }
}

impl InspectionProfile {
    pub fn of(&self, inspection: MessageInspection) -> InspectionState {
        self.0[inspection as usize]
    }

    pub fn of_mut(&mut self, inspection: MessageInspection) -> &mut InspectionState {
        &mut self.0[inspection as usize]
    }

    pub fn read(root: &MachinePath) -> Self {
        ProjectProperties::get(root, PROPERTY).map(|saved| Self::from_value(&saved)).unwrap_or_default()
    }

    fn from_value(saved: &Value) -> Self {
        let mut profile = Self::default();
        for inspection in MessageInspection::ALL {
            let (saved, state) = (&saved[inspection.id()], profile.of_mut(inspection));
            state.enabled = saved["enabled"].as_bool().unwrap_or(state.enabled);
            state.severity = saved["level"].as_str().and_then(Severity::of_id).unwrap_or(state.severity);
            state.right_margin = saved["RIGHT_MARGIN"].as_u64().map_or(state.right_margin, |margin| margin as usize);
        }
        profile
    }

    fn to_value(self) -> Value {
        let entries = MessageInspection::ALL.map(|inspection| {
            let state = self.of(inspection);
            let mut saved = json!({ "enabled": state.enabled, "level": state.severity.id() });
            if inspection.has_margin() {
                saved["RIGHT_MARGIN"] = state.right_margin.into();
            }
            (inspection.id().to_owned(), saved)
        });
        Value::Object(entries.into_iter().collect())
    }

    pub fn write(self, root: &MachinePath) {
        if self != Self::read(root) {
            ProjectProperties::set(root, PROPERTY, self.to_value());
        }
    }

    /// `getBodyLimitSettings`: the margin of the message's field.
    pub fn field_margin(&self, root: &MachinePath) -> FieldMargin {
        let body = self.of(MessageInspection::BodyLimit);
        FieldMargin {
            column: body.right_margin,
            shown: body.enabled && is_on(root, VcsOption::ShowsMargin),
            wraps_typing: is_on(root, VcsOption::WrapsTyping),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_kept() {
        let mut profile = InspectionProfile::default();
        *profile.of_mut(MessageInspection::BodyLimit) =
            InspectionState { enabled: true, severity: Severity::WeakWarning, right_margin: 100 };
        assert_eq!(InspectionProfile::from_value(&profile.to_value()), profile);
        assert_eq!(profile.to_value()["BodyLimit"], json!({ "enabled": true, "level": "WEAK WARNING", "RIGHT_MARGIN": 100 }));
        assert_eq!(InspectionProfile::from_value(&json!({ "BodyLimit": { "level": "?" } })), InspectionProfile::default());
    }
}
