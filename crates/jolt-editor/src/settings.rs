// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community (the options and their defaults):
// - platform/ide-core-impl/src/com/intellij/openapi/editor/ex/EditorSettingsExternalizable.java
// - platform/analysis-impl/src/com/intellij/codeInsight/CodeInsightSettings.java

//! The editor options of Editor | General | Appearance and Code Completion that the editor follows.

use gpui::{App, Global};
use jolt_ui::name_matcher::MatchingMode;

/// `EditorSettingsExternalizable.BLINKING_RANGE`.
pub const BLINK_PERIOD_RANGE: (u64, u64) = (100, 2000);

#[derive(Clone, Debug, PartialEq)]
pub struct EditorSettings {
    /// `IS_CARET_BLINKING` and `CARET_BLINKING_PERIOD`.
    pub blink_caret: bool,
    pub blink_period_ms: u64,
    /// `ARE_LINE_NUMBERS_SHOWN`.
    pub line_numbers: bool,
    pub numeration: usize,
    pub indent_guides: bool,
    pub sticky_lines: bool,
    pub whitespaces: bool,
    pub space_regions: [bool; 4],
    pub block_caret: bool,
    pub full_height: bool,
    /// `IS_RIGHT_MARGIN_SHOWN` (Show hard wrap and visual guides).
    pub right_margin: bool,
    /// Rounded corners for selection and highlighting (`roundedHighlightingOption`, on with
    /// Islands).
    pub rounded_highlighting: bool,
    /// Show code lens on scrollbar hover (`UISettings.showEditorToolTip`).
    pub code_lens: bool,
    /// `isShowIntentionBulb`.
    pub intention_bulb: bool,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            blink_caret: true,
            blink_period_ms: 500,
            line_numbers: true,
            numeration: 0,
            indent_guides: true,
            sticky_lines: false,
            whitespaces: false,
            space_regions: [true; 4],
            block_caret: false,
            full_height: false,
            right_margin: true,
            rounded_highlighting: true,
            code_lens: true,
            intention_bulb: true,
        }
    }
}

impl Global for EditorSettings {}

/// How code completion works (`CodeInsightSettings`, and `UISettings.sortLookupElementsLexicographically`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionSettings {
    /// `COMPLETION_CASE_SENSITIVE`.
    pub case: MatchingMode,
    pub sort_by_name: bool,
    /// `AUTO_POPUP_COMPLETION_LOOKUP`.
    pub auto_popup: bool,
    /// `SELECT_AUTOPOPUP_SUGGESTIONS_BY_CHARS`.
    pub select_by_characters: bool,
    /// `AUTOCOMPLETE_ON_CODE_COMPLETION`: a single suggestion asked for is inserted at once.
    pub insert_single: bool,
    /// `AUTO_POPUP_JAVADOC_INFO` and `JAVADOC_INFO_DELAY`.
    pub documentation: bool,
    pub documentation_delay_ms: u64,
    /// `AUTO_POPUP_PARAMETER_INFO` and `PARAMETER_INFO_DELAY`.
    pub parameter_info: bool,
    pub parameter_info_delay_ms: u64,
}

impl Default for CompletionSettings {
    fn default() -> Self {
        Self {
            case: MatchingMode::FirstLetter,
            sort_by_name: false,
            auto_popup: true,
            select_by_characters: false,
            insert_single: true,
            documentation: false,
            documentation_delay_ms: 500,
            parameter_info: true,
            parameter_info_delay_ms: 1000,
        }
    }
}

impl Global for CompletionSettings {}

impl CompletionSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }
}

impl EditorSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }
}
