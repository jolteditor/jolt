// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowDefaultLayoutManager.kt
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowsAppearanceSettings.kt

//! The named layouts of the tool windows (Window | Layouts), which all projects share. One is the active one, whose
//! layout a project opened for the first time gets.

use std::collections::BTreeMap;

use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::AppearanceOptions;

/// `INITIAL_LAYOUT_NAME`.
const INITIAL: &str = "Custom";
/// `FACTORY_DEFAULT_LAYOUT_NAME`: the layout that comes with the app, which isn't among the saved ones.
pub const FACTORY_DEFAULT: &str = "";

/// `ToolWindowsAppearanceSettings`: the appearance settings of the tool windows that are saved with a layout. None keeps
/// the setting as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LayoutAppearance {
    left_side_by_side: Option<bool>,
    right_side_by_side: Option<bool>,
    widescreen: Option<bool>,
    show_names: Option<bool>,
    hide_stripes: Option<bool>,
    remember_sizes: Option<bool>,
}

impl LayoutAppearance {
    /// `fromSettings`.
    fn of(options: &AppearanceOptions) -> Self {
        Self {
            left_side_by_side: Some(options.left_layout),
            right_side_by_side: Some(options.right_layout),
            widescreen: Some(options.widescreen_layout),
            show_names: Some(options.tool_window_names),
            hide_stripes: Some(!options.tool_window_bars),
            remember_sizes: Some(options.remember_sizes),
        }
    }

    /// `factoryDefault`.
    const FACTORY_DEFAULT: Self = Self {
        left_side_by_side: Some(false),
        right_side_by_side: Some(false),
        widescreen: Some(false),
        show_names: Some(false),
        hide_stripes: Some(false),
        remember_sizes: Some(false),
    };

    /// `applyTo`.
    fn apply_to(self, options: &mut AppearanceOptions) {
        if let Some(show) = self.show_names.filter(|show| *show != options.tool_window_names) {
            options.show_tool_window_names(show);
        }
        for (saved, option) in [
            (self.left_side_by_side, &mut options.left_layout),
            (self.right_side_by_side, &mut options.right_layout),
            (self.widescreen, &mut options.widescreen_layout),
            (self.hide_stripes.map(|hide| !hide), &mut options.tool_window_bars),
            (self.remember_sizes, &mut options.remember_sizes),
        ] {
            *option = saved.unwrap_or(*option);
        }
    }
}

/// `ToolWindowLayoutDescriptor`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct SavedLayout {
    /// Where the tool windows are, as the workbench writes it; none is the layout that comes with the app.
    layout: Option<Value>,
    appearance: LayoutAppearance,
}

/// `ToolWindowLayoutStorageManagerState`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowLayouts {
    active: String,
    layouts: BTreeMap<String, SavedLayout>,
}

impl Global for WindowLayouts {}

impl Default for WindowLayouts {
    fn default() -> Self {
        Self { active: INITIAL.into(), layouts: [(INITIAL.to_owned(), SavedLayout::default())].into() }
    }
}

impl WindowLayouts {
    /// `getLayoutNames`, in the order the menu lists them.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.layouts.keys().map(String::as_str)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.layouts.contains_key(name)
    }

    /// `activeLayoutName`.
    pub fn active(&self) -> &str {
        &self.active
    }

    /// `getLayoutCopy` of the active one: none for the layout that comes with the app.
    pub fn active_layout(&self) -> Option<&Value> {
        self.layouts.get(&self.active)?.layout.as_ref()
    }

    /// `saveLayout`, which makes it the active one.
    fn save(&mut self, name: &str, layout: Value, options: &AppearanceOptions) {
        let name = if name == FACTORY_DEFAULT { INITIAL } else { name };
        self.active = name.to_owned();
        self.layouts.insert(self.active.clone(), SavedLayout { layout: Some(layout), appearance: LayoutAppearance::of(options) });
    }

    fn appearance(&self, name: &str) -> LayoutAppearance {
        match name {
            FACTORY_DEFAULT => LayoutAppearance::FACTORY_DEFAULT,
            _ => self.layouts.get(name).map(|layout| layout.appearance).unwrap_or_default(),
        }
    }

    /// `renameLayout`.
    fn rename(&mut self, old: &str, new: &str) {
        let Some(layout) = self.layouts.remove(old) else { return };
        self.layouts.insert(new.to_owned(), layout);
        if self.active == old {
            self.active = new.to_owned();
        }
    }
}

pub fn get(cx: &App) -> WindowLayouts {
    cx.try_global::<WindowLayouts>().cloned().unwrap_or_default()
}

fn change(change: impl FnOnce(&mut WindowLayouts, &mut AppearanceOptions), cx: &mut App) {
    let (mut layouts, before) = (get(cx), cx.try_global::<AppearanceOptions>().cloned().unwrap_or_default());
    let mut options = before.clone();
    change(&mut layouts, &mut options);
    cx.set_global(layouts);
    if options != before {
        cx.set_global(options);
    }
    crate::save(cx);
}

/// Saves `layout` and the appearance settings as they are under `name`, which becomes the active layout (`saveLayout`).
pub fn save(name: &str, layout: Value, cx: &mut App) {
    change(|layouts, options| layouts.save(name, layout, options), cx);
}

/// Makes the layout `name` the active one, with its appearance settings (`restoreLayout`); the workbench then puts the
/// tool windows where it has them.
pub fn activate(name: &str, cx: &mut App) {
    change(
        |layouts, options| {
            layouts.active = name.to_owned();
            layouts.appearance(name).apply_to(options);
        },
        cx,
    );
}

pub fn rename(old: &str, new: &str, cx: &mut App) {
    change(|layouts, _| layouts.rename(old, new), cx);
}

/// `deleteLayout`.
pub fn delete(name: &str, cx: &mut App) {
    change(|layouts, _| _ = layouts.layouts.remove(name), cx);
}

/// `loadState`.
pub(crate) fn load(saved: Option<&Value>, cx: &mut App) {
    let Some(mut layouts) = saved.and_then(|saved| WindowLayouts::deserialize(saved).ok()) else { return };
    layouts.layouts.remove(FACTORY_DEFAULT);
    cx.set_global(layouts);
}

pub(crate) fn to_json(cx: &App) -> Option<Value> {
    let layouts = cx.try_global::<WindowLayouts>().filter(|layouts| **layouts != WindowLayouts::default())?;
    serde_json::to_value(layouts).ok()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_saved_layout_brings_its_settings_back() {
        let mut layouts = WindowLayouts::default();
        let mut options = AppearanceOptions { widescreen_layout: true, tool_window_bars: false, ..Default::default() };
        layouts.save("Wide", json!({ "windows": [] }), &options);
        assert_eq!(layouts.active(), "Wide");
        assert_eq!(layouts.names().collect::<Vec<_>>(), ["Custom", "Wide"]);
        layouts.appearance(FACTORY_DEFAULT).apply_to(&mut options);
        assert!(!options.widescreen_layout && options.tool_window_bars);
        // The first layout was never saved and keeps them.
        options.left_layout = true;
        layouts.appearance("Custom").apply_to(&mut options);
        assert!(options.left_layout);
        layouts.appearance("Wide").apply_to(&mut options);
        assert!(options.widescreen_layout && !options.tool_window_bars && !options.left_layout);
    }

    #[test]
    fn the_active_layout_stays_active_under_its_new_name() {
        let mut layouts = WindowLayouts::default();
        layouts.rename("Custom", "Mine");
        assert_eq!((layouts.active(), layouts.contains("Custom")), ("Mine", false));
        // The layout that comes with the app can't be saved over.
        layouts.save(FACTORY_DEFAULT, json!({}), &AppearanceOptions::default());
        assert_eq!(layouts.active(), "Custom");
    }

    #[test]
    fn layouts_are_read_back_as_they_were_saved() {
        let mut layouts = WindowLayouts::default();
        layouts.save("Wide", json!({ "weights": [0.25, 0.33, 0.33] }), &AppearanceOptions::default());
        let saved = serde_json::to_value(&layouts).unwrap();
        assert_eq!(WindowLayouts::deserialize(&saved).unwrap(), layouts);
    }
}
