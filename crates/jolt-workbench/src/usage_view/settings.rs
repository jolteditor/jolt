// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/usageView/src/com/intellij/usages/UsageViewSettings.kt.

//! How the Find tool window shows its results, kept from one run to the next.

use gpui::App;
use jolt_settings::AppProperties;
use serde::{Deserialize, Serialize};

const KEY: &str = "UsageViewSettings";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ViewSettings {
    pub usage_type: bool,
    pub module: bool,
    /// `isGroupByPackage`: by folder, the platform having no packages.
    pub package: bool,
    pub file_structure: bool,
    pub scope: bool,
    pub directory_structure: bool,
    pub flatten_modules: bool,
    /// `isFilterDuplicatedLine`: the usages on a line in one row.
    pub filter_duplicated_line: bool,
    pub expanded: bool,
    pub auto_scroll_to_source: bool,
    pub sort_alphabetically: bool,
    pub preview_usages: bool,
    pub replace_preview_usages: bool,
    pub preview_usages_splitter_proportions: f32,
}

impl gpui::Global for ViewSettings {}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            usage_type: true,
            module: true,
            package: true,
            file_structure: true,
            scope: false,
            directory_structure: false,
            flatten_modules: true,
            filter_duplicated_line: true,
            expanded: false,
            auto_scroll_to_source: false,
            sort_alphabetically: false,
            preview_usages: true,
            replace_preview_usages: true,
            preview_usages_splitter_proportions: 0.5,
        }
    }
}

impl ViewSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>()
            .cloned()
            .unwrap_or_else(|| AppProperties::get(KEY).and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default())
    }

    /// Changes the settings; every usage view follows them.
    pub fn update(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let mut settings = Self::get(cx);
        change(&mut settings);
        AppProperties::set(KEY, serde_json::to_value(&settings).unwrap_or_default());
        cx.set_global(settings);
    }
}
