// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/DistractionFreeModeController.java
// - platform/platform-impl/src/com/intellij/ide/actions/ToggleDistractionFreeModeAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorCenterViewToggleAction.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorWindow.kt (tabLimit)

//! Distraction free mode: the frame's and the editors' extras turned off together, and on again as they were.

use gpui::App;
use jolt_editor::{CodeFoldingSettings, EditorSettings, ViewMode};
use serde_json::{Map, Value, json};

use crate::pages::{AppearanceOptions, EditorAppearanceOptions, TabOptions};
use crate::storage::{self, AppProperties};

/// `DISTRACTION_MODE_PROPERTY_KEY`: whether the mode is on, and the options as they were outside of it and in it.
const PROPERTY: &str = "DISTRACTION.MODE";
const ENABLED: &str = "enabled";
/// `LAST_ENTER_VALUE`: the mode was entered as a whole, and not only the text centered.
const ENTERED: &str = "last_enter";
/// The options as they were before the mode was turned on, and as it was turned off (`BEFORE` and `AFTER`).
const OUTSIDE: &str = "before";
const INSIDE: &str = "after";
const TAB_PLACEMENT: &str = "EDITOR_TAB_PLACEMENT";

/// `UISettings.TABS_NONE` and `SwingConstants.TOP`, as the placements are listed.
const NO_TABS: usize = 4;
const TABS_ON_TOP: usize = 0;

pub(crate) fn load(cx: &mut App) {
    let saved = AppProperties::get(PROPERTY).unwrap_or_default();
    let distraction_free = saved[ENABLED] == true;
    // Older ones have the first alone.
    let minimal_header = saved[ENTERED].as_bool().unwrap_or(distraction_free);
    cx.set_global(ViewMode { distraction_free, minimal_header });
}

/// The options that the mode is about.
struct Options {
    appearance: AppearanceOptions,
    tabs: TabOptions,
    editor: EditorSettings,
    editor_appearance: EditorAppearanceOptions,
    folding: CodeFoldingSettings,
}

impl Options {
    fn get(cx: &App) -> Self {
        Self {
            appearance: cx.try_global::<AppearanceOptions>().cloned().unwrap_or_default(),
            tabs: TabOptions::get(cx),
            editor: EditorSettings::get(cx),
            editor_appearance: cx.try_global::<EditorAppearanceOptions>().cloned().unwrap_or_default(),
            folding: CodeFoldingSettings::get(cx),
        }
    }

    fn set(self, cx: &mut App) {
        cx.set_global(self.appearance);
        cx.set_global(self.tabs);
        cx.set_global(self.editor);
        cx.set_global(self.editor_appearance);
        cx.set_global(self.folding);
    }

    /// Those that are on or off.
    fn toggles(&mut self) -> [(&'static str, &mut bool); 13] {
        let Self { appearance, editor, editor_appearance, folding, .. } = self;
        [
            ("SHOW_STATUS_BAR", &mut appearance.status_bar),
            ("SHOW_NAVIGATION_BAR", &mut appearance.navigation_bar),
            ("SHOW_BREADCRUMBS", &mut editor.breadcrumbs),
            ("SHOW_NEW_MAIN_TOOLBAR", &mut appearance.main_toolbar),
            ("SHOW_TOOL_STRIPES", &mut appearance.tool_window_bars),
            ("IS_FOLDING_OUTLINE_SHOWN", &mut folding.arrows),
            ("IS_FOLDING_OUTLINE_SHOWN_ONLY_ON_HOVER", &mut folding.arrows_on_hover),
            ("IS_WHITESPACES_SHOWN", &mut editor.whitespaces),
            ("ARE_LINE_NUMBERS_SHOWN", &mut editor.line_numbers),
            ("ARE_GUTTER_ICONS_SHOWN", &mut editor.gutter_icons),
            ("IS_RIGHT_MARGIN_SHOWN", &mut editor.right_margin),
            ("IS_INDENT_GUIDES_SHOWN", &mut editor.indent_guides),
            ("SHOW_METHOD_SEPARATORS", &mut editor_appearance.method_separators),
        ]
    }

    /// `applyAndSave`: the options as they are now, which become those in `stored`, or without any all of them `shown`.
    fn swap(&mut self, stored: &Value, shown: bool) -> Value {
        let mut before = Map::new();
        for (name, option) in self.toggles() {
            before.insert(name.into(), json!(*option));
            *option = stored[name].as_bool().unwrap_or(shown);
        }
        before.insert(TAB_PLACEMENT.into(), json!(self.tabs.placement));
        self.tabs.placement = match stored[TAB_PLACEMENT].as_u64() {
            Some(placement) => (placement as usize).min(NO_TABS),
            None => [NO_TABS, TABS_ON_TOP][usize::from(shown)],
        };
        // The page of the editor's appearance keeps these two as well.
        self.editor_appearance.whitespaces = self.editor.whitespaces;
        self.editor_appearance.indent_guides = self.editor.indent_guides;
        Value::Object(before)
    }
}

/// `ToggleDistractionFreeModeAction.actionPerformed`: the mode turned on or off; whether it is on now. The tool windows are
/// the project window's to hide and show.
pub fn toggle_distraction_free_mode(cx: &mut App) -> bool {
    let enter = !ViewMode::get(cx).distraction_free;
    let mut saved = AppProperties::get(PROPERTY).filter(Value::is_object).unwrap_or_else(|| json!({}));
    let (left, entered) = if enter { (OUTSIDE, INSIDE) } else { (INSIDE, OUTSIDE) };
    let mut options = Options::get(cx);
    saved[left] = options.swap(&saved[entered], !enter);
    saved[ENABLED] = json!(enter);
    saved[ENTERED] = json!(enter);
    AppProperties::set(PROPERTY, saved);
    options.set(cx);
    cx.set_global(ViewMode { distraction_free: enter, minimal_header: enter });
    storage::save(cx);
    enter
}

/// `EditorCenterViewToggleAction.setSelected`: the text centered or not, without anything else of the mode.
pub fn toggle_center_view(cx: &mut App) {
    let mode = ViewMode::get(cx);
    let mode = ViewMode { distraction_free: !mode.distraction_free, ..mode };
    let mut saved = AppProperties::get(PROPERTY).filter(Value::is_object).unwrap_or_else(|| json!({}));
    saved[ENABLED] = json!(mode.distraction_free);
    saved[ENTERED] = json!(mode.minimal_header);
    AppProperties::set(PROPERTY, saved);
    cx.set_global(mode);
}

/// `EditorWindow.tabLimit`: one in distraction free mode for who has no tabs outside of it either.
pub fn tab_limit(cx: &App) -> usize {
    let without_tabs = || AppProperties::get(PROPERTY).is_some_and(|saved| saved[OUTSIDE][TAB_PLACEMENT] == NO_TABS);
    if ViewMode::get(cx).distraction_free && without_tabs() { 1 } else { TabOptions::get(cx).limit }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Options {
        Options {
            appearance: AppearanceOptions::default(),
            tabs: TabOptions::default(),
            editor: EditorSettings::default(),
            editor_appearance: EditorAppearanceOptions::default(),
            folding: CodeFoldingSettings::default(),
        }
    }

    #[test]
    fn everything_is_off_at_first_and_back_as_it_was_after() {
        let mut options = options();
        options.appearance.navigation_bar = false;
        options.tabs.placement = 2;
        let before = options.swap(&Value::Null, false);
        assert!(options.toggles().iter().all(|(_, option)| !**option));
        assert!(options.tabs.hidden());
        options.swap(&before, true);
        assert!(!options.appearance.navigation_bar);
        assert!(options.appearance.status_bar && options.editor.line_numbers && options.editor.gutter_icons);
        assert!(!options.editor.whitespaces);
        assert_eq!(options.tabs.placement, 2);
    }

    #[test]
    fn what_is_turned_on_in_the_mode_is_on_the_next_time() {
        let mut options = options();
        let outside = options.swap(&Value::Null, false);
        options.editor.line_numbers = true;
        let inside = options.swap(&outside, true);
        options.swap(&inside, false);
        assert!(options.editor.line_numbers);
        assert!(!options.editor.gutter_icons);
    }
}
