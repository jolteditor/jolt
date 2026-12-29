// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community (the options and their defaults):
// - platform/ide-core-impl/src/com/intellij/openapi/editor/ex/EditorSettingsExternalizable.java
// - platform/analysis-impl/src/com/intellij/codeInsight/CodeInsightSettings.java

//! The editor options of Editor | General | Appearance and Code Completion that the editor follows.

use std::collections::{BTreeMap, BTreeSet};

use gpui::{App, Global};
use jolt_ui::ActiveTheme as _;
use jolt_ui::name_matcher::MatchingMode;
use jolt_ui::words::CaretStopBoundary;

/// The numbers of sticky lines to choose from (`StickyLinesConfigurableUI`).
pub const STICKY_LINES_RANGE: std::ops::RangeInclusive<i32> = 1..=20;

/// `EditorSettingsExternalizable.BLINKING_RANGE`.
pub const BLINK_PERIOD_RANGE: (u64, u64) = (10, 1500);

#[derive(Clone, Debug, PartialEq)]
pub struct EditorSettings {
    /// `IS_CARET_BLINKING` and `CARET_BLINKING_PERIOD`.
    pub blink_caret: bool,
    pub blink_period_ms: u64,
    /// `IS_SMOOTH_CARET_BLINKING`, which `SmoothCaretAutoEnableActivity` turns on for new users, as the next one.
    pub smooth_blink: bool,
    /// `IS_SMOOTH_CARET_MOVEMENT` and `CARET_EASING`.
    pub smooth_caret: bool,
    pub caret_easing: CaretEasing,
    /// `ARE_LINE_NUMBERS_SHOWN`.
    pub line_numbers: bool,
    /// `ARE_GUTTER_ICONS_SHOWN`.
    pub gutter_icons: bool,
    pub numeration: usize,
    pub indent_guides: bool,
    /// `SHOW_STICKY_LINES`, `STICKY_LINES_LIMIT`, and the languages whose files have none, by their names
    /// (`mapLanguageStickyLines`).
    pub sticky_lines: bool,
    pub sticky_lines_limit: usize,
    pub languages_without_sticky_lines: BTreeSet<String>,
    /// `SHOW_BREADCRUMBS`, `SHOW_BREADCRUMBS_ABOVE`, and the languages whose files were chosen to have them or not
    /// (`mapLanguageBreadcrumbs`).
    pub breadcrumbs: bool,
    pub breadcrumbs_above: bool,
    pub languages_with_breadcrumbs: BTreeMap<String, bool>,
    pub whitespaces: bool,
    pub space_regions: [bool; 4],
    pub block_caret: bool,
    pub full_height: bool,
    /// `IS_RIGHT_MARGIN_SHOWN` (Show hard wrap and visual guides).
    pub right_margin: bool,
    /// `DaemonCodeAnalyzerSettings.SHOW_METHOD_SEPARATORS`.
    pub method_separators: bool,
    /// Rounded corners for selection and highlighting (`ROUNDED_HIGHLIGHTING`). None follows the theme, as for the next one.
    pub rounded_highlighting: Option<bool>,
    /// Whether they end at the end of the text (`HUGGING_HIGHLIGHTING`), not at the editor's side.
    pub hugging_highlighting: Option<bool>,
    /// Show code lens on scrollbar hover (`UISettings.showEditorToolTip`).
    pub code_lens: bool,
    /// `isShowIntentionBulb`.
    pub intention_bulb: bool,
    /// The toolbar over text selected with the mouse (`floating.codeToolbar.hide`, the other way round).
    pub selection_toolbar: bool,
    /// `HIGHLIGHT_SELECTION_OCCURRENCES`.
    pub highlight_occurrences: bool,
    pub tag_tree: TagTree,
    /// `isUseEditorFontInInlays`.
    pub editor_font_in_hints: bool,
    pub change_marks: ChangeMarks,
}

/// How the lines changed since the last commit are marked (`VcsApplicationSettings`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeMarks {
    /// `SHOW_LST_GUTTER_MARKERS`, without which there are no marks at all.
    pub in_gutter: bool,
    /// `SHOW_LST_ERROR_STRIPE_MARKERS`.
    pub on_scroll_bar: bool,
    /// `SHOW_WHITESPACES_IN_LST`: lines that only have other white space get a color of their own.
    pub whitespace: bool,
}

impl Default for ChangeMarks {
    fn default() -> Self {
        Self { in_gutter: true, on_scroll_bar: true, whitespace: true }
    }
}

/// `EditorSettings.CaretEasing`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaretEasing {
    #[default]
    Snappy,
    Gliding,
}

/// Highlighting the tags around the caret (`WebEditorOptions`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TagTree {
    /// `isTagTreeHighlightingEnabled`.
    pub enabled: bool,
    /// `getTagTreeHighlightingLevelCount`.
    pub levels: u32,
    /// `getTagTreeHighlightingOpacity`, in percent.
    pub opacity: u32,
}

impl Default for TagTree {
    fn default() -> Self {
        Self { enabled: true, levels: 6, opacity: 10 }
    }
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            blink_caret: true,
            blink_period_ms: 500,
            smooth_blink: true,
            smooth_caret: true,
            caret_easing: CaretEasing::Snappy,
            line_numbers: true,
            gutter_icons: true,
            numeration: 0,
            indent_guides: true,
            sticky_lines: true,
            sticky_lines_limit: 5,
            languages_without_sticky_lines: BTreeSet::new(),
            breadcrumbs: true,
            breadcrumbs_above: false,
            languages_with_breadcrumbs: BTreeMap::new(),
            whitespaces: false,
            space_regions: [true; 4],
            block_caret: false,
            full_height: false,
            right_margin: true,
            method_separators: false,
            rounded_highlighting: None,
            hugging_highlighting: None,
            code_lens: true,
            intention_bulb: true,
            selection_toolbar: true,
            highlight_occurrences: true,
            tag_tree: TagTree::default(),
            editor_font_in_hints: false,
            change_marks: ChangeMarks::default(),
        }
    }
}

impl Global for EditorSettings {}

impl EditorSettings {
    /// `EditorImpl.isRoundedHighlighting`.
    pub fn rounds_highlighting(&self, cx: &App) -> bool {
        self.rounded_highlighting.unwrap_or_else(|| cx.theme().is_islands())
    }

    /// `EditorImpl.isHuggingHighlighting`, outside of column mode.
    pub fn hugs_highlighting(&self, cx: &App) -> bool {
        self.hugging_highlighting.unwrap_or_else(|| cx.theme().is_islands())
    }
}

/// Distraction free mode, as it changes how editors show their text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewMode {
    /// `DistractionFreeModeController.isDistractionFreeModeEnabled`, which Toggle Center View turns on by itself.
    pub distraction_free: bool,
    /// `shouldMinimizeCustomHeader`: the mode was entered as a whole.
    pub minimal_header: bool,
}

impl Global for ViewMode {}

impl ViewMode {
    pub fn get(cx: &gpui::App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
}

/// Code Folding (`EditorSettingsExternalizable` and `CodeFoldingSettings`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeFoldingSettings {
    /// `IS_FOLDING_OUTLINE_SHOWN`.
    pub arrows: bool,
    /// `IS_FOLDING_OUTLINE_SHOWN_ONLY_ON_HOVER`.
    pub arrows_on_hover: bool,
    /// `IS_FOLDING_ENDINGS_SHOWN`.
    pub bottom_arrows: bool,
    /// `COLLAPSE_FILE_HEADER`, `COLLAPSE_IMPORTS`, `COLLAPSE_DOC_COMMENTS`, `COLLAPSE_METHODS` and
    /// `COLLAPSE_CUSTOM_FOLDING_REGIONS`.
    pub file_header: bool,
    pub imports: bool,
    pub doc_comments: bool,
    pub methods: bool,
    pub custom_regions: bool,
    /// `MarkdownCodeFoldingSettings`: `collapseFrontMatter`, `collapseLinks`, `collapseTables` and `collapseCodeFences`.
    pub front_matter: bool,
    pub links: bool,
    pub tables: bool,
    pub code_fences: bool,
    /// `XmlFoldingSettings`: `COLLAPSE_XML_TAGS`, `COLLAPSE_HTML_STYLE_ATTRIBUTE`, `COLLAPSE_ENTITIES` and
    /// `COLLAPSE_DATA_URI`.
    pub xml_tags: bool,
    pub style_attributes: bool,
    pub entities: bool,
    pub data_uris: bool,
}

impl Default for CodeFoldingSettings {
    fn default() -> Self {
        Self {
            arrows: true,
            arrows_on_hover: true,
            bottom_arrows: false,
            file_header: true,
            imports: true,
            doc_comments: false,
            methods: false,
            custom_regions: false,
            front_matter: true,
            links: true,
            tables: false,
            code_fences: false,
            xml_tags: false,
            style_attributes: true,
            entities: true,
            data_uris: true,
        }
    }
}

impl Global for CodeFoldingSettings {}

impl CodeFoldingSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }
}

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
    /// `AUTOCOMPLETE_ON_SMART_TYPE_COMPLETION`: the same for Type-Matching Completion.
    pub insert_single_smart: bool,
    /// `INSERT_PARENTHESES_AUTOMATICALLY`.
    pub parentheses: bool,
    /// `AUTO_POPUP_JAVADOC_INFO` and `JAVADOC_INFO_DELAY`.
    pub documentation: bool,
    pub documentation_delay_ms: u64,
    /// `AUTO_POPUP_PARAMETER_INFO` and `PARAMETER_INFO_DELAY`.
    pub parameter_info: bool,
    pub parameter_info_delay_ms: u64,
    /// `SHOW_PARAMETER_NAME_HINTS_ON_COMPLETION`: a call inserted says what it takes.
    pub parameter_names: bool,
    /// `SHOW_FULL_SIGNATURES_IN_PARAMETER_INFO`, else only the parameters.
    pub full_signatures: bool,
    /// How large the list gets by itself.
    pub limits: jolt_ui::lookup_popup::LookupLimits,
    /// A light bulb in the list for what else can be done with an item (`completion.show.intention.icon`).
    pub shows_bulb: bool,
    /// Commands after a dot (`ApplicationCommandCompletionService`'s state), and whether they are a group.
    pub commands: bool,
    pub commands_as_group: bool,
}

impl Default for CompletionSettings {
    fn default() -> Self {
        Self {
            case: MatchingMode::FirstLetter,
            sort_by_name: false,
            auto_popup: true,
            select_by_characters: false,
            insert_single: true,
            insert_single_smart: true,
            parentheses: true,
            documentation: false,
            documentation_delay_ms: 500,
            parameter_info: true,
            parameter_info_delay_ms: 1000,
            parameter_names: false,
            full_signatures: false,
            limits: Default::default(),
            shows_bulb: true,
            commands: true,
            commands_as_group: true,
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

/// How the text scrolls to the caret (`EditorSettingsExternalizable`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollSettings {
    /// Lines kept visible above and below the caret (`VERTICAL_SCROLL_OFFSET`).
    pub vertical_offset: u32,
    /// How many lines are scrolled at least (`VERTICAL_SCROLL_JUMP`).
    pub vertical_jump: u32,
    /// Columns kept visible on the caret's sides (`HORIZONTAL_SCROLL_OFFSET`).
    pub horizontal_offset: u32,
    pub horizontal_jump: u32,
    /// What is in view already isn't scrolled to the center (`REFRAIN_FROM_SCROLLING`).
    pub refrain: bool,
}

impl Default for ScrollSettings {
    fn default() -> Self {
        Self { vertical_offset: 1, vertical_jump: 0, horizontal_offset: 3, horizontal_jump: 0, refrain: false }
    }
}

/// The options of Editor | General | Code Editing that work (`CodeInsightSettings`, `EditorSettingsExternalizable`,
/// `DaemonCodeAnalyzerSettings`), but for [`crate::InspectionWidget`]'s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CodeEditingSettings {
    /// `HIGHLIGHT_BRACES`; without it the scope isn't either.
    pub matched_brace: bool,
    /// `HIGHLIGHT_SCOPE`.
    pub current_scope: bool,
    /// `HIGHLIGHT_IDENTIFIER_UNDER_CARET`.
    pub usages_at_caret: bool,
    /// `SHOW_QUICK_DOC_ON_MOUSE_OVER_ELEMENT`.
    pub documentation_on_hover: bool,
    /// `ERROR_STRIPE_MARK_MIN_HEIGHT`, in pixels.
    pub mark_height: u32,
    /// `TOOLTIPS_DELAY_MS`.
    pub tooltip_delay: u32,
}

impl CodeEditingSettings {
    /// `EditorSettingsExternalizable.TOOLTIPS_DELAY_RANGE`.
    pub const TOOLTIP_DELAYS: std::ops::RangeInclusive<u32> = 1..=5000;

    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
}

impl CodeEditingSettings {
    /// `ToggleShowDocsOnHoverAction`.
    pub fn show_documentation_on_hover(shown: bool, cx: &mut App) {
        cx.set_global(Self { documentation_on_hover: shown, ..Self::get(cx) });
    }
}

impl Default for CodeEditingSettings {
    fn default() -> Self {
        Self {
            matched_brace: true,
            current_scope: false,
            usages_at_caret: true,
            documentation_on_hover: true,
            mark_height: 2,
            tooltip_delay: 500,
        }
    }
}

impl Global for CodeEditingSettings {}

/// The options of Editor | General that work (`EditorSettingsExternalizable`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneralSettings {
    pub on_save: OnSaveSettings,
    pub scrolling: ScrollSettings,
    /// Whether lines are wrapped in the files that `soft_wrap_masks` names.
    pub soft_wraps: bool,
    /// `SOFT_WRAP_FILE_MASKS`, separated by semicolons.
    pub soft_wrap_masks: String,
    /// Wrapped rows start at their line's indentation (`USE_CUSTOM_SOFT_WRAP_INDENT`), and this many columns further.
    pub wrap_at_indent: bool,
    pub wrap_extra_indent: u32,
    /// Wraps have their signs on every line, not only the caret's (`IS_ALL_SOFTWRAPS_SHOWN`).
    pub all_wrap_signs: bool,
    /// Hints between the characters of the text (`InlayHintsSettings.hintsEnabledGlobally`).
    pub inlay_hints: bool,
    /// Rows above lines that tell about the code (`CodeVisionSettings.codeVisionEnabled`), and in them what language servers
    /// tell (`isProviderEnabled`).
    pub code_vision: bool,
    pub server_lenses: bool,
    /// The most in a row (`visibleMetricsAboveDeclarationCount`).
    pub lenses_above: u32,
    /// The wheel changes the font's size (`IS_WHEEL_FONTCHANGE_ENABLED`), in all editors with the second (`IS_WHEEL_FONTCHANGE_PERSISTENT`).
    pub wheel_zooms: bool,
    pub wheel_zooms_all: bool,
    /// The mouse drags the selected text (`IS_DND_ENABLED`).
    pub drag_text: bool,
    /// Scrolls to show a place glide there (`IS_ANIMATED_SCROLLING`).
    pub smooth_scrolling: bool,
    /// Where word moves stop at words and at lines (`CARET_STOP_OPTIONS`).
    pub word_stops: CaretStopBoundary,
    pub line_stops: CaretStopBoundary,
    /// Copied text has its colors (`RichCopySettings.isEnabled`), those of the named color scheme or else the active one.
    pub rich_copy: bool,
    pub rich_copy_scheme: Option<String>,
    /// `ADDITIONAL_PAGE_AT_BOTTOM`.
    pub page_at_bottom: bool,
    /// The caret may be past a line's end (`IS_VIRTUAL_SPACE`), and inside tabs (`IS_CARET_INSIDE_TABS`).
    pub virtual_space: bool,
    pub caret_inside_tabs: bool,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            on_save: OnSaveSettings::default(),
            scrolling: ScrollSettings::default(),
            soft_wraps: true,
            soft_wrap_masks: "*.md; *.txt; *.rst; *.adoc".into(),
            wrap_at_indent: true,
            wrap_extra_indent: 0,
            all_wrap_signs: false,
            inlay_hints: true,
            code_vision: true,
            server_lenses: true,
            lenses_above: 5,
            wheel_zooms: false,
            wheel_zooms_all: false,
            drag_text: true,
            smooth_scrolling: true,
            // `CaretStopOptionsTransposed.DEFAULT`.
            word_stops: CaretStopBoundary::Current,
            line_stops: CaretStopBoundary::Neighbor,
            rich_copy: true,
            rich_copy_scheme: None,
            page_at_bottom: false,
            virtual_space: false,
            caret_inside_tabs: false,
        }
    }
}

impl Global for GeneralSettings {}

impl GeneralSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    pub(crate) fn shows_code_lenses(&self) -> bool {
        self.code_vision && self.server_lenses
    }

    /// `EditorSettingsState.computeUseSoftWraps`.
    pub(crate) fn wraps(&self, name: Option<&str>) -> bool {
        let takes = |mask: &str| {
            let pattern = regex::escape(mask).replace(r"\*", ".*").replace(r"\?", ".");
            let mask = regex::Regex::new(&format!("(?i)^{pattern}$"));
            mask.is_ok_and(|mask| name.is_some_and(|name| mask.is_match(name)))
        };
        let mut masks = self.soft_wrap_masks.split(';').map(str::trim).filter(|mask| !mask.is_empty());
        self.soft_wraps && (self.soft_wrap_masks.trim() == "*" || masks.any(takes))
    }
}

#[test]
fn files_are_wrapped_by_their_names() {
    let settings = |masks: &str| GeneralSettings { soft_wrap_masks: masks.into(), ..Default::default() };
    assert!(GeneralSettings::default().wraps(Some("README.md")) && !GeneralSettings::default().wraps(Some("a.rs")));
    assert!(settings(" ; a?.r+ ").wraps(Some("ab.r+")) && !settings("").wraps(Some("a.md")));
    assert!(settings("*").wraps(None) && !settings("*.md").wraps(None));
    assert!(!GeneralSettings { soft_wraps: false, ..settings("*") }.wraps(Some("a.md")));
}

/// The options of Editor | General | Smart Keys | HTML/CSS that work (`WebEditorOptions`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TagSettings {
    /// `isAutomaticallyInsertClosingTag`: `>` brings the end tag.
    pub end_tags: bool,
    /// `isAutoCloseTag`: `</` gets its name.
    pub close_tags: bool,
    /// `isInsertQuotesForAttributeValue`: `=` brings quotes.
    pub quotes: bool,
    /// `isSyncTagEditing`: an element's two tags are edited together.
    pub same_names: bool,
    /// `isSelectWholeCssIdentifierOnDoubleClick`: with its hyphens.
    pub whole_css_names: bool,
}

impl Default for TagSettings {
    fn default() -> Self {
        Self { end_tags: true, close_tags: true, quotes: true, same_names: true, whole_css_names: true }
    }
}

/// The options of Editor | General | Smart Keys | JSON (`JsonEditorOptions`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsonSettings {
    /// `COMMA_ON_ENTER`.
    pub comma_on_enter: bool,
    /// `COMMA_ON_MATCHING_BRACES`.
    pub comma_after_pair: bool,
    /// `COMMA_ON_PASTE`.
    pub commas_on_paste: bool,
    /// `ESCAPE_PASTED_TEXT`.
    pub escape_pasted: bool,
    /// `AUTO_QUOTE_PROP_NAME`.
    pub quote_names: bool,
    /// `AUTO_WHITESPACE_AFTER_COLON`.
    pub space_after_colon: bool,
    /// `COLON_MOVE_OUTSIDE_QUOTES` and `COMMA_MOVE_OUTSIDE_QUOTES`.
    pub colon_out: bool,
    pub comma_out: bool,
}

impl Default for JsonSettings {
    fn default() -> Self {
        Self {
            comma_on_enter: true,
            comma_after_pair: true,
            commas_on_paste: true,
            escape_pasted: true,
            quote_names: true,
            space_after_colon: true,
            colon_out: false,
            comma_out: false,
        }
    }
}

/// `ListNumberingType`: the numbers that Markdown's items get.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListNumbers {
    #[default]
    Sequential,
    Ones,
    Previous,
}

/// The options of Editor | General | Smart Keys | Markdown (`MarkdownCodeInsightSettings`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarkdownSettings {
    /// `insertHtmlLineBreakInsideTables`: Enter in a cell adds `<br/>`.
    pub breaks_in_cells: bool,
    /// `insertNewTableRowOnShiftEnter`.
    pub rows_below: bool,
    /// `useTableCellNavigation`.
    pub goes_through_cells: bool,
    /// `adjustListIndentation`.
    pub indents_items: bool,
    /// `smartEnterAndBackspace`.
    pub smart_enter: bool,
    /// `renumberListsOnType`.
    pub renumbers: bool,
    pub numbers: ListNumbers,
}

impl Default for MarkdownSettings {
    fn default() -> Self {
        Self {
            breaks_in_cells: true,
            rows_below: true,
            goes_through_cells: true,
            indents_items: true,
            smart_enter: true,
            renumbers: false,
            numbers: ListNumbers::Sequential,
        }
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
    pub tags: TagSettings,
    pub json: JsonSettings,
    pub markdown: MarkdownSettings,
    /// `YAMLEditorOptions.isUseSmartPaste`: `one.two:` becomes keys below each other.
    pub yaml_keys_on_paste: bool,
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
            tags: TagSettings::default(),
            json: JsonSettings::default(),
            markdown: MarkdownSettings::default(),
            yaml_keys_on_paste: true,
        }
    }
}

impl Global for SmartKeysSettings {}

impl SmartKeysSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
}

/// How the caret moves by words, in text fields too.
pub fn word_settings(cx: &App) -> jolt_ui::words::WordSettings {
    let general = GeneralSettings::get(cx);
    let camel = SmartKeysSettings::get(cx).camel_words;
    let smart_home = SmartKeysSettings::get(cx).smart_home;
    jolt_ui::words::WordSettings { camel, word_stops: general.word_stops, line_stops: general.line_stops, smart_home }
}

impl EditorSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }
}
