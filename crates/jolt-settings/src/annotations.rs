// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ShowHideAspectAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ColorMode.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ShortNameType.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotateDiffOnHoverToggleAction.java
// - plugins/git4idea/backend/src/actions/GitToggleAnnotationOptionsActionProvider.java

//! What "Annotate with Git Blame" shows and how it follows lines, which its own menu chooses.

use gpui::{App, Global};
use jolt_git::{BlameOptions, DetectMovements};
use serde_json::{Map, Value, json};

/// What the lines are colored by (`ColorMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnnotationColors {
    Author,
    #[default]
    Order,
    None,
}

/// How much of an author's name shows (`ShortNameType`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShortNameType {
    Initials,
    #[default]
    LastName,
    FirstName,
    FullName,
    Email,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnnotationSettings {
    pub revision: bool,
    pub date: bool,
    pub author: bool,
    pub commit_number: bool,
    pub colors: AnnotationColors,
    pub names: ShortNameType,
    /// `AnnotateDiffOnHoverToggleAction`: what a line's commit changed in it shows while the mouse is over its annotation.
    pub diff_on_hover: bool,
    /// `CommonUiProperties.PREFER_COMMIT_DATE`: when lines were committed rather than written.
    pub commit_date: bool,
    pub blame: BlameOptions,
}

impl Global for AnnotationSettings {}

impl Default for AnnotationSettings {
    fn default() -> Self {
        Self {
            revision: false,
            date: true,
            author: true,
            commit_number: false,
            colors: AnnotationColors::default(),
            names: ShortNameType::default(),
            diff_on_hover: true,
            commit_date: false,
            blame: BlameOptions::default(),
        }
    }
}

impl AnnotationColors {
    /// All, in the menu's order, with their names in the settings.
    pub const ALL: [(Self, &'static str); 3] = [(Self::Author, "author"), (Self::Order, "order"), (Self::None, "none")];
}

impl ShortNameType {
    pub const ALL: [(Self, &'static str); 5] = [
        (Self::Initials, "initials"),
        (Self::LastName, "lastname"),
        (Self::FirstName, "firstname"),
        (Self::FullName, "full"),
        (Self::Email, "email"),
    ];
}

const MOVEMENTS: [(DetectMovements, &str); 3] =
    [(DetectMovements::None, "none"), (DetectMovements::Inner, "inner"), (DetectMovements::Outer, "outer")];

fn named<T: Copy + PartialEq>(all: &[(T, &'static str)], value: T) -> &'static str {
    all.iter().find(|(at, _)| *at == value).map_or("", |(_, name)| name)
}

impl AnnotationSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global().copied().unwrap_or_default()
    }

    fn switches(&mut self) -> [(&'static str, &mut bool); 7] {
        [
            ("revision", &mut self.revision),
            ("date", &mut self.date),
            ("author", &mut self.author),
            ("commitNumber", &mut self.commit_number),
            ("diffOnHover", &mut self.diff_on_hover),
            ("commitDate", &mut self.commit_date),
            ("ignoreWhitespaces", &mut self.blame.ignore_whitespaces),
        ]
    }

    pub(crate) fn from_json(saved: &Map<String, Value>) -> Self {
        fn choose<T: Copy>(all: &[(T, &str)], saved: Option<&Value>, choice: &mut T) {
            if let Some((value, _)) = saved.and_then(Value::as_str).and_then(|saved| all.iter().find(|(_, name)| *name == saved)) {
                *choice = *value;
            }
        }
        let mut settings = Self::default();
        for (name, switch) in settings.switches() {
            if let Some(value) = saved.get(name).and_then(Value::as_bool) {
                *switch = value;
            }
        }
        choose(&AnnotationColors::ALL, saved.get("colors"), &mut settings.colors);
        choose(&ShortNameType::ALL, saved.get("names"), &mut settings.names);
        choose(&MOVEMENTS, saved.get("detectMovements"), &mut settings.blame.movements);
        settings
    }

    /// What differs from the defaults.
    pub(crate) fn to_json(mut self) -> Map<String, Value> {
        let mut defaults = Self::default();
        let choices = |settings: &Self| {
            [
                ("colors", named(&AnnotationColors::ALL, settings.colors)),
                ("names", named(&ShortNameType::ALL, settings.names)),
                ("detectMovements", named(&MOVEMENTS, settings.blame.movements)),
            ]
        };
        let choices = choices(&self).into_iter().zip(choices(&defaults)).filter(|(own, default)| own != default);
        let mut saved: Map<_, _> = choices.map(|((name, own), _)| (name.to_owned(), json!(own))).collect();
        let switches = self.switches().into_iter().zip(defaults.switches()).filter(|((_, own), (_, default))| own != default);
        saved.extend(switches.map(|((name, own), _)| (name.to_owned(), json!(*own))));
        saved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_was_chosen() {
        assert!(AnnotationSettings::default().to_json().is_empty());
        let settings = AnnotationSettings {
            revision: true,
            date: false,
            colors: AnnotationColors::Author,
            names: ShortNameType::Email,
            blame: BlameOptions { ignore_whitespaces: false, movements: DetectMovements::Outer },
            ..Default::default()
        };
        let saved = settings.to_json();
        let expected = json!({
            "revision": true, "date": false, "ignoreWhitespaces": false,
            "colors": "author", "names": "email", "detectMovements": "outer",
        });
        assert_eq!(Value::Object(saved.clone()), expected);
        assert_eq!(AnnotationSettings::from_json(&saved), settings);
    }
}
