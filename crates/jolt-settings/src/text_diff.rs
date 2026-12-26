// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/diff-impl/src/com/intellij/diff/tools/util/base/TextDiffSettingsHolder.kt.

//! What comparisons show, which their own menus choose.

use gpui::{App, Global};
use jolt_editor::Decorations;
use serde_json::{Map, Value, json};

/// `TextDiffSettingsHolder.TextDiffSettings`, for all comparisons together: every place Jolt has them in is `DiffPlaces.DEFAULT`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextDiffSettings {
    /// `isShowWhitespaces`, `isShowLineNumbers`, `isShowGutterIcons` and `isShowIndentLines`.
    pub decorations: Decorations,
    /// `isUseSoftWraps`.
    pub soft_wraps: bool,
    /// `isEnableSyncScroll`: a side scrolls with the other. Not kept for the next run.
    pub sync_scroll: bool,
}

impl Global for TextDiffSettings {}

impl Default for TextDiffSettings {
    fn default() -> Self {
        let decorations = Decorations { whitespaces: false, line_numbers: true, gutter_icons: false, indent_guides: false };
        Self { decorations, soft_wraps: false, sync_scroll: true }
    }
}

impl TextDiffSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global().copied().unwrap_or_default()
    }

    /// The option that a toggle of a comparison's menus switches, by its action.
    pub fn option(&mut self, action: &str) -> Option<&mut bool> {
        if action == "EditorToggleUseSoftWraps" { Some(&mut self.soft_wraps) } else { self.decorations.option(action) }
    }

    /// The options kept, by their names.
    fn kept(&mut self) -> [(&'static str, &mut bool); 5] {
        let Decorations { whitespaces, line_numbers, gutter_icons, indent_guides } = &mut self.decorations;
        [
            ("whitespaces", whitespaces),
            ("lineNumbers", line_numbers),
            ("gutterIcons", gutter_icons),
            ("indentGuides", indent_guides),
            ("softWraps", &mut self.soft_wraps),
        ]
    }

    pub(crate) fn from_json(saved: &Map<String, Value>) -> Self {
        let mut settings = Self::default();
        for (name, option) in settings.kept() {
            if let Some(value) = saved.get(name).and_then(Value::as_bool) {
                *option = value;
            }
        }
        settings
    }

    /// What differs from the defaults.
    pub(crate) fn to_json(mut self) -> Map<String, Value> {
        let mut defaults = Self::default();
        let options = self.kept().into_iter().zip(defaults.kept());
        options.filter(|((_, own), (_, default))| own != default).map(|((name, own), _)| (name.to_owned(), json!(*own))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_was_chosen() {
        let mut settings = TextDiffSettings::default();
        assert!(settings.to_json().is_empty());
        for action in ["EditorToggleShowLineNumbers", "EditorToggleUseSoftWraps"] {
            let option = settings.option(action).unwrap();
            *option = !*option;
        }
        let saved = settings.to_json();
        assert_eq!(Value::Object(saved.clone()), json!({ "lineNumbers": false, "softWraps": true }));
        assert_eq!(TextDiffSettings::from_json(&saved), settings);
        // Scrolling together is on again in the next run.
        settings.sync_scroll = false;
        assert!(TextDiffSettings::from_json(&settings.to_json()).sync_scroll);
        assert_eq!(settings.option("EditorToggleShowBreadcrumbs"), None);
    }
}
