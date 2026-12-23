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

/// `SmartBackspaceMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmartBackspace {
    Off,
    /// To the nearest indent position.
    Indent,
    /// To the proper indent position.
    AutoIndent,
}

/// Which lines lose their trailing spaces (`STRIP_TRAILING_SPACES`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripSpaces {
    None,
    Changed,
    Whole,
}

/// The "On Save" options of Editor | General (`EditorSettingsExternalizable`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnSaveSettings {
    pub strip: StripSpaces,
    /// `KEEP_TRAILING_SPACE_ON_CARET_LINE`.
    pub keep_spaces_on_caret_line: bool,
    /// `REMOVE_TRAILING_BLANK_LINES`.
    pub remove_blank_lines: bool,
    /// `IS_ENSURE_NEWLINE_AT_EOF`.
    pub ensure_line_break: bool,
}

impl Default for OnSaveSettings {
    fn default() -> Self {
        Self { strip: StripSpaces::Changed, keep_spaces_on_caret_line: true, remove_blank_lines: false, ensure_line_break: false }
    }
}

impl Global for OnSaveSettings {}

impl OnSaveSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
}

/// The options of Editor | General | Smart Keys that work (`CodeInsightSettings`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmartKeysSettings {
    /// `EditorSettingsExternalizable.isSmartHome`.
    pub smart_home: bool,
    /// `SMART_END_ACTION`.
    pub smart_end: bool,
    /// `isCamelWords` and `isMouseClickSelectionHonorsCamelWords`.
    pub camel_words: bool,
    pub camel_double_click: bool,
    /// `AUTOINSERT_PAIR_BRACKET` and `AUTOINSERT_PAIR_QUOTE`.
    pub pair_brackets: bool,
    pub pair_quotes: bool,
    /// `SURROUND_SELECTION_ON_QUOTE_TYPED`.
    pub surround_selection: bool,
    /// `TAB_EXITS_BRACKETS_AND_QUOTES`.
    pub tab_exits: bool,
    /// `SMART_INDENT_ON_ENTER`.
    pub indent_on_enter: bool,
    /// `INSERT_BRACE_ON_ENTER`.
    pub brace_on_enter: bool,
    /// `CLOSE_COMMENT_ON_ENTER`.
    pub close_comment_on_enter: bool,
    /// `SMART_BACKSPACE`.
    pub backspace: SmartBackspace,
}

impl Default for SmartKeysSettings {
    fn default() -> Self {
        Self {
            smart_home: true,
            smart_end: true,
            camel_words: false,
            camel_double_click: true,
            pair_brackets: true,
            pair_quotes: true,
            surround_selection: true,
            tab_exits: true,
            indent_on_enter: true,
            brace_on_enter: true,
            close_comment_on_enter: true,
            backspace: SmartBackspace::AutoIndent,
        }
    }
}

impl Global for SmartKeysSettings {}

impl SmartKeysSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
}

impl EditorSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }
}
