// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/editor-ui-api/src/com/intellij/ide/ui/UISettingsState.kt
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/ProjectViewFileNestingService.java

//! The settings Jolt keeps between runs, where IntelliJ keeps its `options` files (`laf.xml`,
//! `editor-font.xml`, `ui.lnf.xml`, `other.xml`): one JSON file in the configuration directory,
//! written when settings are applied and read at startup.

use jolt_ui::words::CaretStopBoundary;
use jolt_util::machine_path::MachinePath;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use gpui::{App, BorrowAppContext as _, SharedString, px};
use jolt_ui::advanced_settings::{self, Setting};
use jolt_ui::ide_scale::IdeScale;
use jolt_ui::{ActiveTheme, SchemesOfThemes, Theme};
use serde_json::{Map, Value, json};

use jolt_editor::completion_statistics::{Choices, CompletionStatistics};
use jolt_editor::feature_usage::{FeatureUsage, Statistics};
use jolt_editor::live_templates::ExpandKey;
use jolt_editor::postfix::{Body, Condition, OwnTemplate, PostfixSettings};
use jolt_editor::settings::STICKY_LINES_RANGE;
use jolt_editor::{
    CodeEditingSettings, CodeFoldingSettings, CompletionSettings, EditorSettings, GeneralSettings, ListNumbers, SmartBackspace,
    SmartKeysSettings, StripSpaces,
};
use jolt_theme::Color;
use jolt_ui::color_picker::ColorPickerSettings;
use jolt_ui::documentation_font_size::DocumentationFontSize;
use jolt_ui::lookup_popup::LookupLimits;
use jolt_ui::name_matcher::MatchingMode;
use jolt_ui::search_history::{SearchHistory, SearchHistoryEvent};
use jolt_ui::text_field::TextField;

use crate::TextDiffSettingsHolder;
use crate::annotations::AnnotationSettings;
use crate::pages::{AppearanceOptions, DiffSettings, EditorAppearanceOptions, GeneralOptions, GitOptions, UpdateOptions};
use crate::theme_sync::ThemeSync;

/// UISettings.showInplaceComments and the application-level suffix pairs
/// from ProjectViewFileNestingService. No extension providers are loaded.
#[derive(Clone, Default)]
pub struct TreePresentation {
    pub file_details: bool,
    pub rules: Vec<(String, String)>,
}
impl gpui::Global for TreePresentation {}

/// UISettings.openInPreviewTabIfPossible is shared across project windows.
#[derive(Default)]
pub struct PreviewTabs(pub bool);
impl gpui::Global for PreviewTabs {}

/// `UISettings.showPreviewInSearchEverywhere`: whether Search Everywhere previews the selected
/// result.
#[derive(Default)]
pub struct SearchEverywherePreview(pub bool);
impl gpui::Global for SearchEverywherePreview {}

impl SearchEverywherePreview {
    pub fn get(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|preview| preview.0)
    }
}

static CANARY: AtomicBool = AtomicBool::new(false);

/// Gives the canary version folders of its own (`idea.paths.selector`), so that it can't spoil the stable one's
/// settings. Call it before anything is read.
pub fn use_canary_folders() {
    CANARY.store(true, Ordering::Relaxed);
}

/// The name that the user knows this app by.
pub fn product_name() -> &'static str {
    if CANARY.load(Ordering::Relaxed) { "Jolt Canary" } else { "Jolt" }
}

fn folder_name() -> &'static str {
    match (cfg!(any(target_os = "macos", target_os = "windows")), CANARY.load(Ordering::Relaxed)) {
        (true, false) => "Jolt",
        (true, true) => "Jolt Canary",
        (false, false) => "jolt",
        (false, true) => "jolt-canary",
    }
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static TEST_FOLDER: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Where threads save that a test with a folder of its own started.
#[cfg(any(test, feature = "test-support"))]
static OTHER_THREADS_FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Has `folder` take the configuration directory's place on this thread, for a test that saves settings. Never the user's own again
/// in this process, on any thread.
#[cfg(any(test, feature = "test-support"))]
pub fn use_test_folder(folder: PathBuf) {
    OTHER_THREADS_FOLDER.get_or_init(|| std::env::temp_dir().join(format!("jolt-test-settings-{}", std::process::id())));
    TEST_FOLDER.set(Some(folder));
}

/// The folder that scratch files are in (`ScratchFileService.getRootPath`).
pub fn scratch_folder() -> Option<PathBuf> {
    Some(config_dir()?.join("scratches"))
}

/// The configuration directory: `~/Library/Application Support/Jolt` on macOS, the XDG one on
/// Linux, `%APPDATA%\Jolt` on Windows.
pub fn config_dir() -> Option<PathBuf> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(folder) = TEST_FOLDER.with_borrow(Clone::clone).or_else(|| OTHER_THREADS_FOLDER.get().cloned()) {
        return Some(folder);
    }
    if cfg!(target_os = "macos") {
        Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support").join(folder_name()))
    } else if cfg!(target_os = "windows") {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join(folder_name()))
    } else {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(base.join(folder_name()))
    }
}

/// The folder for the log (`PathManager.getDefaultLogPathFor`): `~/Library/Logs/Jolt` on macOS, `log` in the folder for caches
/// elsewhere.
pub fn logs_dir() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Logs").join(folder_name()))
    } else {
        Some(caches_dir()?.join("log"))
    }
}

/// The folder for what can be made or downloaded again (`PathManager.getDefaultSystemPathFor`): in `~/Library/Caches` on
/// macOS, the XDG one on Linux, `%LOCALAPPDATA%\Jolt` on Windows.
pub fn caches_dir() -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        Some(home()?.join("Library/Caches").join(folder_name()))
    } else if cfg!(target_os = "windows") {
        Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(folder_name()))
    } else {
        Some(std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| Some(home()?.join(".cache")))?.join(folder_name()))
    }
}

/// The folder of the user's editor color schemes (`EditorColorsManager.FILE_SPEC`).
fn color_schemes_dir() -> Option<PathBuf> {
    Some(config_dir()?.join("colors"))
}

/// Uses these editor color schemes in place of the ones so far, with the one called `name` in the editors, and keeps them.
pub fn save_color_schemes(schemes: jolt_theme::UserSchemes, name: &str, cx: &mut App) {
    let before = jolt_ui::ColorSchemes::get(cx);
    if let Some(folder) = color_schemes_dir()
        && let Err(error) = schemes.write(&before, &folder, jolt_theme::Os::current())
    {
        log::error!("cannot save the color schemes in {}: {error}", folder.display());
    }
    jolt_ui::ColorSchemes::set(schemes, name, cx);
}

fn options_path() -> Option<PathBuf> {
    Some(config_dir()?.join("options.json"))
}

fn read() -> Map<String, Value> {
    let Some(path) = options_path() else { return Map::new() };
    let Ok(text) = std::fs::read_to_string(&path) else { return Map::new() };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map,
        _ => {
            log::warn!("cannot read the settings in {}", path.display());
            Map::new()
        }
    }
}

/// The theme saved by the last run, if any.
pub fn saved_theme() -> Option<String> {
    read().get("theme").and_then(Value::as_str).map(str::to_owned)
}

/// Applies the saved settings other than the theme: the editor and UI fonts and the appearance
/// options.
pub fn load(cx: &mut App) {
    let options = read();
    cx.set_global(crate::KeymapSchemes::from_json(options.get("keymap").unwrap_or(&Value::Null)));
    cx.set_global(TreePresentation {
        file_details: options.get("showInplaceComments").and_then(Value::as_bool).unwrap_or(false),
        rules: options.get("fileNestingRules").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default(),
    });
    crate::view_modes::load(cx);
    crate::customization::Customization::load(cx);
    let advanced = options.get("advanced").and_then(Value::as_object).into_iter().flatten();
    advanced_settings::load(advanced.filter_map(|(id, value)| Some((id.as_str(), value.as_str()?))));
    cx.set_global(crate::TabOptions::load(options.get("editorTabs").unwrap_or(&Value::Null)));
    cx.set_global(GeneralOptions::load(options.get("general").unwrap_or(&Value::Null)));
    cx.set_global(UpdateOptions::load());
    cx.set_global(PreviewTabs(options.get("openInPreviewTabIfPossible").and_then(Value::as_bool).unwrap_or(false)));
    cx.set_global(SearchEverywherePreview(options.get("showPreviewInSearchEverywhere").and_then(Value::as_bool).unwrap_or(false)));
    if let Some(Value::Object(editor)) = options.get("editorFont") {
        cx.update_global::<Theme, _>(|theme, _| {
            if let Some(family) = editor.get("family").and_then(Value::as_str) {
                theme.editor_font_family = SharedString::from(family.to_owned());
            }
            if let Some(size) = editor.get("size").and_then(Value::as_f64) {
                theme.editor_font_size = px(size as f32);
            }
            if let Some(spacing) = editor.get("lineSpacing").and_then(Value::as_f64) {
                theme.editor_line_spacing = Some(spacing as f32);
            }
            if let Some(spacing) = editor.get("letterSpacing").and_then(Value::as_f64) {
                theme.editor_letter_spacing = Some(spacing as f32);
            }
            if let Some(ligatures) = editor.get("ligatures").and_then(Value::as_bool) {
                theme.editor_ligatures = ligatures;
            }
            if let Some(weight) = editor.get("weight").and_then(Value::as_f64) {
                theme.editor_weight = gpui::FontWeight(weight as f32);
            }
            if let Some(weight) = editor.get("boldWeight").and_then(Value::as_f64) {
                theme.editor_bold_weight = gpui::FontWeight(weight as f32);
            }
            theme.editor_fallback = editor.get("fallback").and_then(Value::as_str).map(|family| SharedString::from(family.to_owned()));
            if let Some(Value::Array(features)) = editor.get("characterVariants") {
                theme.editor_features = features.iter().filter_map(Value::as_str).map(str::to_owned).collect();
            }
        });
    }
    if let Some(Value::Object(ui)) = options.get("uiFont") {
        cx.update_global::<Theme, _>(|theme, _| {
            if let Some(family) = ui.get("family").and_then(Value::as_str) {
                theme.ui_font_family = SharedString::from(family.to_owned());
            }
            if let Some(size) = ui.get("size").and_then(Value::as_f64) {
                theme.ui_font_size = px(size as f32);
            }
        });
    }
    if let Some(folder) = color_schemes_dir() {
        let name = cx.theme().editor_scheme().name.clone();
        jolt_ui::ColorSchemes::set(jolt_theme::UserSchemes::read(&folder, jolt_theme::Os::current()), &name, cx);
    }
    if let Some(schemes) = options.get("schemesOfThemes").and_then(|saved| serde_json::from_value(saved.clone()).ok()) {
        cx.set_global(SchemesOfThemes(schemes));
    }
    // The scheme saved is that of the theme saved, which another may stand in for (`JOLT_THEME`).
    let same_theme = options.get("theme").and_then(Value::as_str) == Some(cx.theme().id());
    let scheme = options.get("editorScheme").and_then(Value::as_str).filter(|_| same_theme).map(str::to_owned);
    if let Some(scheme) = scheme.or_else(|| SchemesOfThemes::of(cx.theme().id(), cx)) {
        Theme::set_editor_scheme(&scheme, cx);
    }
    if let Some(Value::Object(appearance)) = options.get("appearance") {
        cx.set_global(AppearanceOptions::from_json(appearance));
    }
    let mut scale = IdeScale::default();
    for (key, percent) in [("ideScale", &mut scale.ide), ("presentationModeIdeScale", &mut scale.presentation)] {
        if let Some(stored) = options.get(key).and_then(Value::as_i64).and_then(|stored| i32::try_from(stored).ok()).filter(|it| *it > 0) {
            *percent = stored;
        }
    }
    scale.set_at_start(cx);
    if let Some(Value::Object(sync)) = options.get("themeSync") {
        let mut settings = ThemeSync::default();
        if let Some(enabled) = sync.get("enabled").and_then(Value::as_bool) {
            settings.enabled = enabled;
        }
        if let Some(dark) = sync.get("preferredDark").and_then(Value::as_str) {
            settings.preferred_dark = jolt_theme::theme_to_use(dark).to_owned();
        }
        if let Some(light) = sync.get("preferredLight").and_then(Value::as_str) {
            settings.preferred_light = jolt_theme::theme_to_use(light).to_owned();
        }
        let scheme = |key: &str| sync.get(key).and_then(Value::as_str).map(str::to_owned);
        settings.preferred_dark_scheme = scheme("preferredDarkScheme");
        settings.preferred_light_scheme = scheme("preferredLightScheme");
        cx.set_global(settings);
    }
    if let Some(Value::Object(editor)) = options.get("editor") {
        let mut settings = EditorSettings::default();
        if let Some(value) = editor.get("blinkCaret").and_then(Value::as_bool) {
            settings.blink_caret = value;
        }
        if let Some(value) = editor.get("blinkPeriod").and_then(Value::as_u64) {
            settings.blink_period_ms = value;
        }
        if let Some(value) = editor.get("lineNumbers").and_then(Value::as_bool) {
            settings.line_numbers = value;
        }
        if let Some(value) = editor.get("gutterIcons").and_then(Value::as_bool) {
            settings.gutter_icons = value;
        }
        if let Some(value) = editor.get("rightMargin").and_then(Value::as_bool) {
            settings.right_margin = value;
        }
        if let Some(value) = editor.get("roundedHighlighting").and_then(Value::as_bool) {
            settings.rounded_highlighting = Some(value);
        }
        if let Some(value) = editor.get("codeLens").and_then(Value::as_bool) {
            settings.code_lens = value;
        }
        if let Some(value) = editor.get("intentionBulb").and_then(Value::as_bool) {
            settings.intention_bulb = value;
        }
        let marks = &mut settings.change_marks;
        for (key, mark) in [
            ("changeMarks", &mut marks.in_gutter),
            ("changeMarksOnScrollBar", &mut marks.on_scroll_bar),
            ("whitespaceChanges", &mut marks.whitespace),
        ] {
            *mark = editor.get(key).and_then(Value::as_bool).unwrap_or(*mark);
        }
        let options = EditorAppearanceOptions::from_json(editor);
        options.apply_to(&mut settings);
        // Not the "stickyLines" of earlier versions, which had something else and wrote it as off for everyone.
        if let Some(value) = editor.get("showStickyLines").and_then(Value::as_bool) {
            settings.sticky_lines = value;
        }
        if let Some(limit) = editor.get("stickyLinesLimit").and_then(Value::as_u64) {
            settings.sticky_lines_limit = limit.clamp(*STICKY_LINES_RANGE.start() as u64, *STICKY_LINES_RANGE.end() as u64) as usize;
        }
        if let Some(languages) = editor.get("languagesWithoutStickyLines").and_then(Value::as_array) {
            settings.languages_without_sticky_lines = languages.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        }
        if let Some(value) = editor.get("breadcrumbs").and_then(Value::as_bool) {
            settings.breadcrumbs = value;
        }
        if let Some(value) = editor.get("breadcrumbsAbove").and_then(Value::as_bool) {
            settings.breadcrumbs_above = value;
        }
        if let Some(languages) = editor.get("languagesWithBreadcrumbs").and_then(Value::as_object) {
            let chosen = languages.iter().filter_map(|(language, shown)| Some((language.clone(), shown.as_bool()?)));
            settings.languages_with_breadcrumbs = chosen.collect();
        }
        cx.set_global(settings);
        cx.set_global(options);
    }
    if let Some(Value::Object(completion)) = options.get("completion") {
        let defaults = CompletionSettings::default();
        let flag = |key: &str, default| completion.get(key).and_then(Value::as_bool).unwrap_or(default);
        cx.set_global(CompletionSettings {
            case: match completion.get("matchCase").and_then(Value::as_str) {
                Some("none") => MatchingMode::IgnoreCase,
                Some("all") => MatchingMode::MatchCase,
                _ => defaults.case,
            },
            sort_by_name: flag("sortByName", defaults.sort_by_name),
            auto_popup: flag("autoPopup", defaults.auto_popup),
            select_by_characters: flag("selectByCharacters", defaults.select_by_characters),
            insert_single: flag("insertSingle", defaults.insert_single),
            insert_single_smart: flag("insertSingleSmart", defaults.insert_single_smart),
            parentheses: flag("insertParentheses", defaults.parentheses),
            parameter_names: flag("parameterNames", defaults.parameter_names),
            full_signatures: flag("fullSignatures", defaults.full_signatures),
            documentation: flag("documentation", defaults.documentation),
            documentation_delay_ms: completion.get("documentationDelay").and_then(Value::as_u64).unwrap_or(defaults.documentation_delay_ms),
            parameter_info: flag("parameterInfo", defaults.parameter_info),
            parameter_info_delay_ms: completion
                .get("parameterInfoDelay")
                .and_then(Value::as_u64)
                .unwrap_or(defaults.parameter_info_delay_ms),
            limits: LookupLimits {
                width: completion.get("maxLookupWidth").and_then(Value::as_u64).map_or(defaults.limits.width, |width| width as u32),
                rows: completion
                    .get("maxLookupListHeight")
                    .and_then(Value::as_u64)
                    .map_or(defaults.limits.rows, |rows| rows.max(1) as usize),
            },
            shows_bulb: flag("showIntentionIcon", defaults.shows_bulb),
            commands: flag("commands", defaults.commands),
            commands_as_group: flag("commandsAsGroup", defaults.commands_as_group),
        });
    }
    if let Some(Value::Object(keys)) = options.get("smartKeys") {
        let mut settings = SmartKeysSettings::default();
        for (key, option) in smart_keys(&mut settings) {
            *option = keys.get(key).and_then(Value::as_bool).unwrap_or(*option);
        }
        settings.backspace = match keys.get("backspace").and_then(Value::as_str) {
            Some("off") => SmartBackspace::Off,
            Some("indent") => SmartBackspace::Indent,
            _ => SmartBackspace::AutoIndent,
        };
        settings.markdown.numbers = match keys.get("markdownNumbers").and_then(Value::as_str) {
            Some("ones") => ListNumbers::Ones,
            Some("previous") => ListNumbers::Previous,
            _ => ListNumbers::Sequential,
        };
        cx.set_global(settings);
    }
    if let Some(saved) = options.get("postfixTemplates") {
        cx.set_global(postfix_templates(saved));
    }
    if let Some(Value::Object(saved)) = options.get("codeFolding") {
        let mut settings = CodeFoldingSettings::default();
        for (key, option) in code_folding(&mut settings) {
            *option = saved.get(key).and_then(Value::as_bool).unwrap_or(*option);
        }
        cx.set_global(settings);
    }
    if let Some(Value::Object(general)) = options.get("editorGeneral") {
        cx.set_global(editor_general(general));
    }
    if let Some(Value::Object(editing)) = options.get("codeEditing") {
        cx.set_global(code_editing(editing));
    }
    if let Some(go_to_next_file) = options.get("diff").and_then(|saved| saved.get("goToNextFile")).and_then(Value::as_bool) {
        cx.set_global(DiffSettings { go_to_next_file });
    }
    if let Some(Value::Object(comparisons)) = options.get("comparisons") {
        cx.set_global(TextDiffSettingsHolder::from_json(comparisons));
    }
    if let Some(Value::Object(annotations)) = options.get("annotations") {
        cx.set_global(AnnotationSettings::from_json(annotations));
    }
    if let Some(Value::Object(git)) = options.get("git") {
        cx.set_global(GitOptions::from_json(git));
    }
    crate::default_exclusions::load(options.get("defaultExclusions"), cx);
    crate::window_layouts::load(options.get("windowLayouts"), cx);
    if let Some(Value::Array(ids)) = options.get("doNotAsk") {
        cx.set_global(DoNotAsk(ids.iter().filter_map(Value::as_str).map(str::to_owned).collect()));
    }
    load_feature_usage(cx);
    load_completion_statistics(cx);
    load_color_picker_settings(cx);
    crate::app_flags::load::<crate::LogOption>(cx);
    crate::app_flags::load::<crate::VcsAppOption>(cx);
    crate::app_flags::load::<crate::ConsoleOption>(cx);
    crate::presentation_assistant::load(cx);
    load_documentation_font_size(cx);
    crate::live_template_files::load(cx);
    remember_font_size_to_reset(cx);
    cx.observe_global::<Theme>(remember_font_size_to_reset).detach();
    // A template can be turned off where it is suggested.
    cx.observe_global::<PostfixSettings>(|cx| save(cx)).detach();
}

/// `PostfixTemplatesSettings`' and `PostfixTemplateStorage`'s states from the file.
fn postfix_templates(saved: &Value) -> PostfixSettings {
    let defaults = PostfixSettings::default();
    let flag = |key: &str, default: bool| saved.get(key).and_then(Value::as_bool).unwrap_or(default);
    let text = |of: &Value, key: &str| of.get(key).and_then(Value::as_str).map(str::to_owned);
    let list = |of: &Value, key: &str| of.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let body = |own: &Value| {
        let conditions = list(own, "types").iter().filter_map(Value::as_str).filter_map(Condition::from_stored).collect();
        let topmost = own.get("topmost").and_then(Value::as_bool).unwrap_or_default();
        Some(Body { text: text(own, "text")?, conditions, topmost })
    };
    let template =
        |own: &Value| Some(OwnTemplate { group: text(own, "language")?, id: text(own, "id")?, key: text(own, "key")?, body: body(own) });
    PostfixSettings {
        enabled: flag("enabled", defaults.enabled),
        in_completion: flag("inCompletion", defaults.in_completion),
        as_group: flag("asGroup", defaults.as_group),
        expands_with: text(saved, "shortcut").map_or(defaults.expands_with, |name| ExpandKey::from_name(Some(&name))),
        disabled: list(saved, "disabled").iter().filter_map(|of| Some((text(of, "language")?, text(of, "id")?))).collect(),
        own: list(saved, "templates").iter().filter_map(template).collect(),
    }
}

fn postfix_templates_json(settings: &PostfixSettings) -> Value {
    let template = |own: &OwnTemplate| {
        let mut saved = json!({ "language": own.group, "id": own.id, "key": own.key });
        if let Some(body) = &own.body {
            saved["text"] = json!(body.text);
            saved["types"] = body.conditions.iter().map(Condition::stored).collect();
            saved["topmost"] = json!(body.topmost);
        }
        saved
    };
    json!({
        "enabled": settings.enabled,
        "inCompletion": settings.in_completion,
        "asGroup": settings.as_group,
        "shortcut": settings.expands_with.stored(),
        "disabled": settings.disabled.iter().map(|(language, id)| json!({ "language": language, "id": id })).collect::<Vec<_>>(),
        "templates": settings.own.iter().map(template).collect::<Vec<_>>(),
    })
}

/// Editor | General's options from the file.
fn editor_general(saved: &serde_json::Map<String, Value>) -> GeneralSettings {
    let mut settings = GeneralSettings::default();
    for (key, option) in general_flags(&mut settings) {
        *option = saved.get(key).and_then(Value::as_bool).unwrap_or(*option);
    }
    for (key, option) in general_numbers(&mut settings) {
        *option = saved.get(key).and_then(Value::as_u64).and_then(|value| value.try_into().ok()).unwrap_or(*option);
    }
    settings.on_save.strip = match saved.get("stripTrailingSpaces").and_then(Value::as_str) {
        Some("none") => StripSpaces::None,
        Some("whole") => StripSpaces::Whole,
        _ => StripSpaces::Changed,
    };
    for (key, option) in [("wordStops", &mut settings.word_stops), ("lineStops", &mut settings.line_stops)] {
        let name = saved.get(key).and_then(Value::as_str);
        *option = CaretStopBoundary::ALL.iter().find(|(_, saved)| Some(*saved) == name).map_or(*option, |(stops, _)| *stops);
    }
    settings.rich_copy_scheme = saved.get("richCopyScheme").and_then(Value::as_str).map(str::to_owned);
    if let Some(masks) = saved.get("softWrapMasks").and_then(Value::as_str) {
        settings.soft_wrap_masks = masks.to_owned();
    }
    settings
}

fn editor_general_json(mut settings: GeneralSettings) -> serde_json::Map<String, Value> {
    let mut saved: serde_json::Map<_, _> =
        general_flags(&mut settings).into_iter().map(|(key, option)| (key.to_owned(), json!(*option))).collect();
    saved.extend(general_numbers(&mut settings).into_iter().map(|(key, option)| (key.to_owned(), json!(*option))));
    let strip = match settings.on_save.strip {
        StripSpaces::None => "none",
        StripSpaces::Changed => "changed",
        StripSpaces::Whole => "whole",
    };
    saved.insert("stripTrailingSpaces".into(), json!(strip));
    for (key, option) in [("wordStops", settings.word_stops), ("lineStops", settings.line_stops)] {
        let name = CaretStopBoundary::ALL.iter().find(|(stops, _)| *stops == option).map(|(_, name)| *name);
        saved.insert(key.into(), json!(name));
    }
    saved.insert("richCopyScheme".into(), json!(settings.rich_copy_scheme));
    saved.insert("softWrapMasks".into(), json!(settings.soft_wrap_masks));
    saved
}

fn general_flags(settings: &mut GeneralSettings) -> [(&'static str, &mut bool); 18] {
    [
        ("softWraps", &mut settings.soft_wraps),
        ("wrapAtIndent", &mut settings.wrap_at_indent),
        ("allWrapSigns", &mut settings.all_wrap_signs),
        ("inlayHints", &mut settings.inlay_hints),
        ("codeVision", &mut settings.code_vision),
        ("codeVision.serverLenses", &mut settings.server_lenses),
        ("wheelZooms", &mut settings.wheel_zooms),
        ("wheelZoomsAll", &mut settings.wheel_zooms_all),
        ("dragText", &mut settings.drag_text),
        ("smoothScrolling", &mut settings.smooth_scrolling),
        ("richCopy", &mut settings.rich_copy),
        ("pageAtBottom", &mut settings.page_at_bottom),
        ("virtualSpace", &mut settings.virtual_space),
        ("caretInsideTabs", &mut settings.caret_inside_tabs),
        ("refrainFromScrolling", &mut settings.scrolling.refrain),
        ("keepSpacesOnCaretLine", &mut settings.on_save.keep_spaces_on_caret_line),
        ("removeBlankLines", &mut settings.on_save.remove_blank_lines),
        ("ensureLineBreak", &mut settings.on_save.ensure_line_break),
    ]
}

fn general_numbers(settings: &mut GeneralSettings) -> [(&'static str, &mut u32); 6] {
    let scrolling = &mut settings.scrolling;
    [
        ("wrapExtraIndent", &mut settings.wrap_extra_indent),
        ("codeVision.above", &mut settings.lenses_above),
        ("verticalScrollOffset", &mut scrolling.vertical_offset),
        ("verticalScrollJump", &mut scrolling.vertical_jump),
        ("horizontalScrollOffset", &mut scrolling.horizontal_offset),
        ("horizontalScrollJump", &mut scrolling.horizontal_jump),
    ]
}

/// Editor | General | Code Editing's options from the file.
fn code_editing(saved: &Map<String, Value>) -> CodeEditingSettings {
    let mut settings = CodeEditingSettings::default();
    for (key, option) in code_editing_flags(&mut settings) {
        *option = saved.get(key).and_then(Value::as_bool).unwrap_or(*option);
    }
    for (key, option) in code_editing_numbers(&mut settings) {
        *option = saved.get(key).and_then(Value::as_u64).and_then(|value| value.try_into().ok()).unwrap_or(*option);
    }
    settings
}

fn code_editing_json(mut settings: CodeEditingSettings) -> Map<String, Value> {
    let mut saved: Map<_, _> =
        code_editing_flags(&mut settings).into_iter().map(|(key, option)| (key.to_owned(), json!(*option))).collect();
    saved.extend(code_editing_numbers(&mut settings).into_iter().map(|(key, option)| (key.to_owned(), json!(*option))));
    saved
}

fn code_editing_flags(settings: &mut CodeEditingSettings) -> [(&'static str, &mut bool); 4] {
    [
        ("matchedBrace", &mut settings.matched_brace),
        ("currentScope", &mut settings.current_scope),
        ("usagesAtCaret", &mut settings.usages_at_caret),
        ("documentationOnHover", &mut settings.documentation_on_hover),
    ]
}

fn code_editing_numbers(settings: &mut CodeEditingSettings) -> [(&'static str, &mut u32); 2] {
    [("errorStripeMarkHeight", &mut settings.mark_height), ("tooltipDelay", &mut settings.tooltip_delay)]
}

#[test]
fn code_editing_options_are_kept() {
    let settings = CodeEditingSettings { current_scope: true, usages_at_caret: false, tooltip_delay: 90, ..Default::default() };
    assert_eq!(code_editing(&code_editing_json(settings)), settings);
    assert_eq!(code_editing(&Map::new()), CodeEditingSettings::default());
}

#[test]
fn editor_general_options_are_kept() {
    let mut settings = GeneralSettings { soft_wrap_masks: "*.log".into(), page_at_bottom: true, ..Default::default() };
    settings.on_save.strip = StripSpaces::Whole;
    settings.scrolling.vertical_jump = 7;
    settings.word_stops = CaretStopBoundary::Start;
    settings.line_stops = CaretStopBoundary::None;
    assert_eq!(editor_general(&editor_general_json(settings.clone())), settings);
    assert_eq!(editor_general(&Default::default()), GeneralSettings::default());
}

/// The Smart Keys options that are on or off, by their names in the file.
fn code_folding(settings: &mut CodeFoldingSettings) -> [(&'static str, &mut bool); 16] {
    [
        ("arrows", &mut settings.arrows),
        ("arrowsOnHover", &mut settings.arrows_on_hover),
        ("bottomArrows", &mut settings.bottom_arrows),
        ("fileHeader", &mut settings.file_header),
        ("imports", &mut settings.imports),
        ("docComments", &mut settings.doc_comments),
        ("methods", &mut settings.methods),
        ("customRegions", &mut settings.custom_regions),
        ("frontMatter", &mut settings.front_matter),
        ("links", &mut settings.links),
        ("tables", &mut settings.tables),
        ("codeFences", &mut settings.code_fences),
        ("xmlTags", &mut settings.xml_tags),
        ("styleAttributes", &mut settings.style_attributes),
        ("entities", &mut settings.entities),
        ("dataUris", &mut settings.data_uris),
    ]
}

fn smart_keys(settings: &mut SmartKeysSettings) -> [(&'static str, &mut bool); 31] {
    [
        ("smartHome", &mut settings.smart_home),
        ("smartEnd", &mut settings.smart_end),
        ("camelWords", &mut settings.camel_words),
        ("camelDoubleClick", &mut settings.camel_double_click),
        ("pairBrackets", &mut settings.pair_brackets),
        ("pairQuotes", &mut settings.pair_quotes),
        ("surroundSelection", &mut settings.surround_selection),
        ("tabExits", &mut settings.tab_exits),
        ("indentOnEnter", &mut settings.indent_on_enter),
        ("braceOnEnter", &mut settings.brace_on_enter),
        ("closeCommentOnEnter", &mut settings.close_comment_on_enter),
        ("endTags", &mut settings.tags.end_tags),
        ("closeTags", &mut settings.tags.close_tags),
        ("quotesAfterEquals", &mut settings.tags.quotes),
        ("sameTagNames", &mut settings.tags.same_names),
        ("wholeCssNames", &mut settings.tags.whole_css_names),
        ("yamlKeysOnPaste", &mut settings.yaml_keys_on_paste),
        ("jsonCommaOnEnter", &mut settings.json.comma_on_enter),
        ("jsonCommaAfterPair", &mut settings.json.comma_after_pair),
        ("jsonCommasOnPaste", &mut settings.json.commas_on_paste),
        ("jsonEscapePasted", &mut settings.json.escape_pasted),
        ("jsonQuoteNames", &mut settings.json.quote_names),
        ("jsonSpaceAfterColon", &mut settings.json.space_after_colon),
        ("jsonColonOutOfQuotes", &mut settings.json.colon_out),
        ("jsonCommaOutOfQuotes", &mut settings.json.comma_out),
        ("markdownBreaksInCells", &mut settings.markdown.breaks_in_cells),
        ("markdownRowsBelow", &mut settings.markdown.rows_below),
        ("markdownGoesThroughCells", &mut settings.markdown.goes_through_cells),
        ("markdownIndentsItems", &mut settings.markdown.indents_items),
        ("markdownSmartEnter", &mut settings.markdown.smart_enter),
        ("markdownRenumbers", &mut settings.markdown.renumbers),
    ]
}

/// The notifications the user chose not to see again in any project (`DoNotAskAppManager`), by
/// their "do not ask" id (a notification's display id, or its group's).
#[derive(Clone, Debug, Default)]
pub struct DoNotAsk(pub std::collections::BTreeSet<String>);

impl gpui::Global for DoNotAsk {}

impl DoNotAsk {
    pub fn contains(id: &str, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|ids| ids.0.contains(id))
    }
}

/// A project's properties (`PropertiesComponent.getInstance(project)`), which IntelliJ keeps in
/// the project's `.idea/workspace.xml`: Jolt keeps them in its configuration directory, one JSON
/// file a project, so as not to write the project's own files.
///
/// The worktrees of a repository share them with its own folder. What is of one folder alone, such as the open files, is got and set
/// with the functions for its own.
pub struct ProjectProperties;

impl ProjectProperties {
    /// The file that a repository's worktrees have in common, those of a bare one too.
    fn path(root: &MachinePath) -> Option<PathBuf> {
        let worktree = crate::linked_worktree(root);
        let shared = worktree.and_then(|worktree| worktree.main_folder().or(worktree.shared));
        shared.map_or_else(|| Self::own_path(root), |shared| Self::own_path(MachinePath::new(&shared)))
    }

    fn own_path(root: &MachinePath) -> Option<PathBuf> {
        // The folder's name and an FNV-1a hash of its path, stable from run to run.
        let text = root.to_stored();
        let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3));
        let name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        Some(config_dir()?.join("projects").join(format!("{name}.{hash:016x}.json")))
    }

    pub fn get(root: &MachinePath, key: &str) -> Option<Value> {
        property(&Self::path(root)?, key)
    }

    /// What is set for the project isn't written to a file, for tests.
    #[doc(hidden)]
    pub fn keep_in_memory(root: &MachinePath) {
        for path in [Self::path(root), Self::own_path(root)].into_iter().flatten() {
            IN_MEMORY.lock().unwrap_or_else(PoisonError::into_inner).insert(path.clone());
            PROPERTIES.lock().unwrap_or_else(PoisonError::into_inner).insert(path, Map::new());
        }
    }

    /// `getInt`.
    pub fn get_int(root: &MachinePath, key: &str, default: i64) -> i64 {
        Self::get(root, key).and_then(|value| value.as_i64()).unwrap_or(default)
    }

    pub fn set(root: &MachinePath, key: &str, value: Value) {
        if let Some(path) = Self::path(root) {
            set_property(&path, key, value);
        }
    }

    /// Whether the projects in both folders have the same ones.
    pub(crate) fn are_shared(root: &MachinePath, other: &MachinePath) -> bool {
        Self::path(root) == Self::path(other)
    }

    /// What is kept for this folder, also if it is a worktree.
    pub fn get_own(root: &MachinePath, key: &str) -> Option<Value> {
        property(&Self::own_path(root)?, key)
    }

    pub fn set_own(root: &MachinePath, key: &str, value: Value) {
        if let Some(path) = Self::own_path(root) {
            set_property(&path, key, value);
        }
    }

    /// Forgets all of this folder whose key starts with `prefix`.
    pub(crate) fn remove_all_own(root: &MachinePath, prefix: &str) {
        if let Some(path) = Self::own_path(root) {
            change_properties(&path, |map| map.retain(|key, _| !key.starts_with(prefix)));
        }
    }
}

/// The application's properties (`PropertiesComponent.getInstance()`), shared by all projects.
pub struct AppProperties;

/// `FeatureUsageTrackerImpl`'s state.
const FEATURE_USAGE: &str = "features.usage.statistics";

fn load_feature_usage(cx: &mut App) {
    let saved = AppProperties::get(FEATURE_USAGE).unwrap_or_default();
    let number = |value: &Value, key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
    let features = saved.get("features").and_then(Value::as_object).into_iter().flatten().map(|(id, feature)| {
        let statistics = Statistics {
            count: number(feature, "count") as u32,
            shown_count: number(feature, "shown-count") as u32,
            last_shown: number(feature, "last-shown"),
            last_used: number(feature, "last-used"),
        };
        (id.clone(), statistics)
    });
    let usage = FeatureUsage { first_run: number(&saved, "first-run"), features: features.collect() };
    cx.set_global(usage);
    cx.observe_global::<FeatureUsage>(|cx| {
        let usage = cx.global::<FeatureUsage>();
        let features = usage.features.iter().map(|(id, feature)| {
            let statistics = json!({
                "count": feature.count,
                "shown-count": feature.shown_count,
                "last-shown": feature.last_shown,
                "last-used": feature.last_used,
            });
            (id.clone(), statistics)
        });
        let features: Map<String, Value> = features.collect();
        AppProperties::set(FEATURE_USAGE, json!({ "first-run": usage.first_run, "features": features }));
    })
    .detach();
}

/// `StatisticsManagerImpl`'s units, for completion.
const COMPLETION_STATISTICS: &str = "completion.statistics";

fn load_completion_statistics(cx: &mut App) {
    let saved = AppProperties::get(COMPLETION_STATISTICS).unwrap_or_default();
    let languages = saved.as_object().into_iter().flatten().map(|(language, saved)| {
        let number = |value: &Value| value.as_u64().unwrap_or(0) as u32;
        let last = saved.get("last").map_or(0, number);
        let stamps = saved.get("stamps").and_then(Value::as_object).into_iter().flatten();
        let stamps = stamps.map(|(text, stamp)| (text.clone(), number(stamp).min(last))).collect();
        (language.clone(), Choices { last, stamps }.into())
    });
    cx.set_global(CompletionStatistics { languages: languages.collect() });
    cx.observe_global::<CompletionStatistics>(|cx| {
        let languages = &cx.global::<CompletionStatistics>().languages;
        let languages = languages.iter().map(|(language, choices)| {
            let saved = json!({ "last": choices.last, "stamps": choices.stamps });
            (language.clone(), saved)
        });
        AppProperties::set(COMPLETION_STATISTICS, Value::Object(languages.collect()));
    })
    .detach();
}

/// `ColorPicker.RecentColorsComponent`'s and `ColorValuePanel`'s properties.
const RECENT_COLORS: &str = "ColorChooser.RecentColors";
const COLOR_FORMAT: &str = "colorValuePanel_colorFormat";
const ALPHA_FORMAT: &str = "colorValuePanel_alphaFormat";
/// Of the dialog that chooses a color.
const CHOOSER_HSB: &str = "color.picker.is.hsb";
/// Between the recent colors, whose channels have a hyphen between them.
const COLORS_SEPARATOR: &str = ",,,";

fn color_picker_settings() -> ColorPickerSettings {
    let is = |key: &str, value: &str| AppProperties::get(key).is_some_and(|saved| saved == value);
    let color = |text: &str| {
        let channels: Vec<u8> = text.split('-').map(|channel| channel.parse().ok()).collect::<Option<_>>()?;
        let [r, g, b, a] = channels[..] else { return None };
        Some(Color::rgba(r, g, b, a))
    };
    let recent = AppProperties::get(RECENT_COLORS);
    let recent = recent.as_ref().and_then(Value::as_str).into_iter().flat_map(|colors| colors.split(COLORS_SEPARATOR));
    ColorPickerSettings {
        recent: recent.filter_map(color).collect(),
        hsb: is(COLOR_FORMAT, "HSB"),
        opacity_in_bytes: is(ALPHA_FORMAT, "BYTE"),
        chooser_hsb: AppProperties::get(CHOOSER_HSB).is_some_and(|saved| saved.as_bool() == Some(true)),
    }
}

/// `DocumentationFontSize`.
fn load_documentation_font_size(cx: &mut App) {
    const FONT_SIZE: &str = "quick.doc.font.size.v3";
    let size = AppProperties::get(FONT_SIZE).as_ref().and_then(Value::as_str).and_then(DocumentationFontSize::named);
    cx.set_global(size.unwrap_or_default());
    cx.observe_global::<DocumentationFontSize>(|cx| AppProperties::set(FONT_SIZE, json!(DocumentationFontSize::get(cx).name()))).detach();
}

fn load_color_picker_settings(cx: &mut App) {
    cx.set_global(color_picker_settings());
    cx.observe_global::<ColorPickerSettings>(|cx| {
        let settings = cx.global::<ColorPickerSettings>();
        let recent = settings.recent.iter().map(|color| format!("{}-{}-{}-{}", color.r, color.g, color.b, color.a));
        AppProperties::set(RECENT_COLORS, json!(recent.collect::<Vec<_>>().join(COLORS_SEPARATOR)));
        AppProperties::set(COLOR_FORMAT, json!(if settings.hsb { "HSB" } else { "RGB" }));
        AppProperties::set(ALPHA_FORMAT, json!(if settings.opacity_in_bytes { "BYTE" } else { "PERCENTAGE" }));
        AppProperties::set(CHOOSER_HSB, json!(settings.chooser_hsb));
    })
    .detach();
}

/// `resetFontSizeAppInitListener`: keeps the font's size as the one to reset to when the scheme is another than before.
fn remember_font_size_to_reset(cx: &mut App) {
    const SCHEME: &str = "previousColorScheme";
    const SIZE: &str = "fontSizeToResetEditor";
    let (scheme, size) = (cx.theme().editor_scheme().name.clone(), f32::from(cx.theme().editor_font_size));
    if cx.try_global::<SchemeOfReset>().is_some_and(|last| last.0 == scheme) {
        return;
    }
    let known = AppProperties::get(SCHEME).is_some_and(|last| last.as_str() == Some(&scheme));
    let kept = AppProperties::get(SIZE).and_then(|size| size.as_f64()).filter(|_| known);
    if kept.is_none() {
        AppProperties::set(SCHEME, json!(scheme));
        AppProperties::set(SIZE, json!(size));
    }
    cx.set_global(jolt_editor::FontSizeToReset(kept.map_or(size, |size| size as f32)));
    cx.set_global(SchemeOfReset(scheme));
}

struct SchemeOfReset(String);

impl gpui::Global for SchemeOfReset {}

impl AppProperties {
    fn path() -> Option<PathBuf> {
        Some(config_dir()?.join("properties.json"))
    }

    pub fn get(key: &str) -> Option<Value> {
        property(&Self::path()?, key)
    }

    pub fn set(key: &str, value: Value) {
        if let Some(path) = Self::path() {
            set_property(&path, key, value);
        }
    }
}

/// The history of a search field, which is stored under `key` (`SearchTextField(historyPropertyName)`).
pub fn search_history(field: &gpui::Entity<TextField>, key: &'static str, cx: &mut App) -> gpui::Entity<SearchHistory> {
    let stored = AppProperties::get(key).and_then(|texts| texts.as_str().map(SearchHistory::from_stored)).unwrap_or_default();
    let history = SearchHistory::new(field, stored, cx);
    let store = |history: gpui::Entity<SearchHistory>, event: &SearchHistoryEvent, cx: &mut App| {
        if matches!(event, SearchHistoryEvent::Changed) {
            AppProperties::set(key, history.read(cx).stored().into());
        }
    };
    cx.subscribe(&history, move |history, event, cx| store(history, event, cx)).detach();
    history
}

/// The properties read so far, by file. As `PropertiesComponent`'s they stay in memory: some are asked for in every frame.
static PROPERTIES: LazyLock<Mutex<HashMap<PathBuf, Map<String, Value>>>> = LazyLock::new(Default::default);

/// The files that aren't written.
static IN_MEMORY: LazyLock<Mutex<std::collections::HashSet<PathBuf>>> = LazyLock::new(Default::default);

fn property(path: &Path, key: &str) -> Option<Value> {
    let mut files = PROPERTIES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = files.get(path) {
        return known.get(key).cloned();
    }
    files.entry(path.to_owned()).or_insert_with(|| read_properties(path)).get(key).cloned()
}

fn read_properties(path: &Path) -> Map<String, Value> {
    match std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn set_property(path: &Path, key: &str, value: Value) {
    change_properties(path, |map| _ = map.insert(key.to_owned(), value));
}

/// Changes the file as it is now, which another Jolt may have written to.
fn change_properties(path: &Path, change: impl FnOnce(&mut Map<String, Value>)) {
    let is_in_memory = IN_MEMORY.lock().unwrap_or_else(PoisonError::into_inner).contains(path);
    let mut files = PROPERTIES.lock().unwrap_or_else(PoisonError::into_inner);
    if is_in_memory {
        return change(files.entry(path.to_owned()).or_default());
    }
    let mut map = read_properties(path);
    change(&mut map);
    let text = serde_json::to_string_pretty(&map).unwrap_or_default();
    files.insert(path.to_owned(), map);
    let result = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(path, text));
    if let Err(error) = result {
        log::error!("cannot save the properties to {}: {error}", path.display());
    }
}

/// Uses this value of an advanced setting from now on.
pub fn set_advanced(setting: &'static Setting, value: jolt_ui::advanced_settings::Value, cx: &mut App) {
    setting.set(value, cx);
    save(cx);
}

/// Uses these settings of the editors from now on.
pub fn set_editor_settings(settings: EditorSettings, cx: &mut App) {
    cx.set_global(settings);
    save(cx);
    cx.refresh_windows();
}

/// Uses these options of the editors' tabs from now on.
pub fn set_tab_options(options: crate::TabOptions, cx: &mut App) {
    cx.set_global(options);
    save(cx);
    cx.refresh_windows();
}

/// Writes the applied settings.
pub fn save(cx: &App) {
    let theme = cx.theme();
    let mut options = Map::new();
    if let Some(keys) = cx.try_global::<crate::KeymapSchemes>() {
        options.insert("keymap".into(), keys.to_json());
    }
    if let Some(tree) = cx.try_global::<TreePresentation>() {
        options.insert("showInplaceComments".into(), json!(tree.file_details));
        options.insert("fileNestingRules".into(), json!(tree.rules));
    }
    options.insert("advanced".into(), json!(advanced_settings::saved()));
    options.insert("editorTabs".into(), crate::TabOptions::get(cx).json());
    options.insert("general".into(), GeneralOptions::get(cx).json());
    options.insert("openInPreviewTabIfPossible".into(), json!(cx.try_global::<PreviewTabs>().is_some_and(|v| v.0)));
    options.insert("showPreviewInSearchEverywhere".into(), json!(SearchEverywherePreview::get(cx)));
    options.insert("theme".into(), json!(theme.id()));
    let sync = ThemeSync::get(cx);
    options.insert(
        "themeSync".into(),
        json!({
            "enabled": sync.enabled,
            "preferredDark": sync.preferred_dark,
            "preferredLight": sync.preferred_light,
            "preferredDarkScheme": sync.preferred_dark_scheme,
            "preferredLightScheme": sync.preferred_light_scheme,
        }),
    );
    options.insert("editorScheme".into(), json!(theme.editor_scheme().name));
    options.insert("schemesOfThemes".into(), json!(cx.try_global::<SchemesOfThemes>().cloned().unwrap_or_default().0));
    options.insert(
        "editorFont".into(),
        json!({
            "family": theme.editor_font_family.as_ref(),
            "size": f32::from(theme.editor_font_size),
            // Rounded to the field's precision, without the float's noise.
            "lineSpacing": theme.editor_line_spacing.map(|spacing| (f64::from(spacing) * 100.).round() / 100.),
            "letterSpacing": theme.editor_letter_spacing.map(|spacing| (f64::from(spacing) * 1000.).round() / 1000.),
            "ligatures": theme.editor_ligatures,
            "weight": theme.editor_weight.0,
            "boldWeight": theme.editor_bold_weight.0,
            "fallback": theme.editor_fallback.as_ref().map(|family| family.as_ref()),
            "characterVariants": theme.editor_features,
        }),
    );
    let custom = theme.ui_font_family.as_ref() != jolt_ui::fonts::UI_FONT_FAMILY || theme.ui_font_size != px(13.);
    if custom {
        options.insert("uiFont".into(), json!({ "family": theme.ui_font_family.as_ref(), "size": f32::from(theme.ui_font_size) }));
    }
    let appearance = cx.try_global::<AppearanceOptions>().cloned().unwrap_or_default();
    options.insert("appearance".into(), Value::Object(appearance.to_json()));
    let (scale, default) = (IdeScale::get(cx), IdeScale::default());
    for (key, percent, default) in
        [("ideScale", scale.ide, default.ide), ("presentationModeIdeScale", scale.presentation, default.presentation)]
    {
        if percent != default {
            options.insert(key.into(), json!(percent));
        }
    }
    let settings = EditorSettings::get(cx);
    let mut appearance = cx.try_global::<EditorAppearanceOptions>().cloned().unwrap_or_default();
    appearance.whitespaces = settings.whitespaces;
    appearance.indent_guides = settings.indent_guides;
    let mut editor = appearance.to_json();
    editor.insert("showStickyLines".into(), json!(settings.sticky_lines));
    editor.insert("stickyLinesLimit".into(), json!(settings.sticky_lines_limit));
    if !settings.languages_without_sticky_lines.is_empty() {
        editor.insert("languagesWithoutStickyLines".into(), json!(settings.languages_without_sticky_lines));
    }
    editor.insert("breadcrumbs".into(), json!(settings.breadcrumbs));
    editor.insert("breadcrumbsAbove".into(), json!(settings.breadcrumbs_above));
    if !settings.languages_with_breadcrumbs.is_empty() {
        editor.insert("languagesWithBreadcrumbs".into(), json!(settings.languages_with_breadcrumbs));
    }
    editor.insert("blinkCaret".into(), json!(settings.blink_caret));
    editor.insert("blinkPeriod".into(), json!(settings.blink_period_ms));
    editor.insert("lineNumbers".into(), json!(settings.line_numbers));
    editor.insert("gutterIcons".into(), json!(settings.gutter_icons));
    editor.insert("rightMargin".into(), json!(settings.right_margin));
    if let Some(rounded) = settings.rounded_highlighting {
        editor.insert("roundedHighlighting".into(), json!(rounded));
    }
    editor.insert("codeLens".into(), json!(settings.code_lens));
    editor.insert("intentionBulb".into(), json!(settings.intention_bulb));
    editor.insert("changeMarks".into(), json!(settings.change_marks.in_gutter));
    editor.insert("changeMarksOnScrollBar".into(), json!(settings.change_marks.on_scroll_bar));
    editor.insert("whitespaceChanges".into(), json!(settings.change_marks.whitespace));
    options.insert("editor".into(), Value::Object(editor));
    let completion = CompletionSettings::get(cx);
    if completion != CompletionSettings::default() {
        let case = match completion.case {
            MatchingMode::IgnoreCase => "none",
            MatchingMode::FirstLetter => "firstLetter",
            MatchingMode::MatchCase => "all",
        };
        options.insert(
            "completion".into(),
            json!({
                "matchCase": case,
                "sortByName": completion.sort_by_name,
                "autoPopup": completion.auto_popup,
                "selectByCharacters": completion.select_by_characters,
                "insertSingle": completion.insert_single,
                "insertSingleSmart": completion.insert_single_smart,
                "insertParentheses": completion.parentheses,
                "parameterNames": completion.parameter_names,
                "fullSignatures": completion.full_signatures,
                "documentation": completion.documentation,
                "documentationDelay": completion.documentation_delay_ms,
                "parameterInfo": completion.parameter_info,
                "parameterInfoDelay": completion.parameter_info_delay_ms,
                "maxLookupWidth": completion.limits.width,
                "maxLookupListHeight": completion.limits.rows,
                "showIntentionIcon": completion.shows_bulb,
                "commands": completion.commands,
                "commandsAsGroup": completion.commands_as_group,
            }),
        );
    }
    let mut keys = SmartKeysSettings::get(cx);
    if keys != SmartKeysSettings::default() {
        let backspace = match keys.backspace {
            SmartBackspace::Off => "off",
            SmartBackspace::Indent => "indent",
            SmartBackspace::AutoIndent => "autoIndent",
        };
        let numbers = match keys.markdown.numbers {
            ListNumbers::Sequential => "sequential",
            ListNumbers::Ones => "ones",
            ListNumbers::Previous => "previous",
        };
        let mut saved: serde_json::Map<_, _> =
            smart_keys(&mut keys).into_iter().map(|(key, option)| (key.to_owned(), json!(*option))).collect();
        saved.insert("backspace".into(), json!(backspace));
        saved.insert("markdownNumbers".into(), json!(numbers));
        options.insert("smartKeys".into(), Value::Object(saved));
    }
    let postfix = PostfixSettings::get(cx);
    if postfix != PostfixSettings::default() {
        options.insert("postfixTemplates".into(), postfix_templates_json(&postfix));
    }
    let mut folding = CodeFoldingSettings::get(cx);
    if folding != CodeFoldingSettings::default() {
        let saved = code_folding(&mut folding).into_iter().map(|(key, option)| (key.to_owned(), json!(*option)));
        options.insert("codeFolding".into(), Value::Object(saved.collect()));
    }
    let general = GeneralSettings::get(cx);
    if general != GeneralSettings::default() {
        options.insert("editorGeneral".into(), Value::Object(editor_general_json(general)));
    }
    let editing = CodeEditingSettings::get(cx);
    if editing != CodeEditingSettings::default() {
        options.insert("codeEditing".into(), Value::Object(code_editing_json(editing)));
    }
    let diff = DiffSettings::get(cx);
    if diff != DiffSettings::default() {
        options.insert("diff".into(), json!({ "goToNextFile": diff.go_to_next_file }));
    }
    let comparisons = TextDiffSettingsHolder::to_json(cx);
    if !comparisons.is_empty() {
        options.insert("comparisons".into(), Value::Object(comparisons));
    }
    let annotations = AnnotationSettings::get(cx).to_json();
    if !annotations.is_empty() {
        options.insert("annotations".into(), Value::Object(annotations));
    }
    if let Some(git) = cx.try_global::<GitOptions>() {
        options.insert("git".into(), Value::Object(git.to_json()));
    }
    if let Some(ids) = cx.try_global::<DoNotAsk>().filter(|ids| !ids.0.is_empty()) {
        options.insert("doNotAsk".into(), json!(ids.0.iter().collect::<Vec<_>>()));
    }
    if let Some(lines) = crate::default_exclusions::to_json() {
        options.insert("defaultExclusions".into(), lines);
    }
    if let Some(layouts) = crate::window_layouts::to_json(cx) {
        options.insert("windowLayouts".into(), layouts);
    }

    let Some(path) = options_path() else { return };
    let text = serde_json::to_string_pretty(&Value::Object(options)).unwrap_or_default();
    let result = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, text));
    if let Err(error) = result {
        log::error!("cannot save the settings to {}: {error}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_stay_in_memory() {
        let folder = std::env::temp_dir().join(format!("jolt-properties-{}", std::process::id()));
        let file = folder.join("properties.json");
        assert_eq!(property(&file, "one"), None);
        set_property(&file, "one", json!(1));
        assert_eq!(property(&file, "one"), Some(json!(1)));
        // What another Jolt wrote is kept, and known from the next change on.
        std::fs::write(&file, r#"{ "one": 1, "two": 2 }"#).unwrap();
        assert_eq!(property(&file, "two"), None);
        set_property(&file, "three", json!([3]));
        assert_eq!((property(&file, "two"), property(&file, "three")), (Some(json!(2)), Some(json!([3]))));
        assert_eq!(Value::Object(read_properties(&file)), json!({ "one": 1, "two": 2, "three": [3] }));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn worktrees_share_settings_but_not_what_is_of_one_folder() {
        use crate::{encodings, vcs_configuration};
        use jolt_editor::charset::Charset;

        let folder = tempfile::tempdir().expect("a folder");
        let folder = dunce::canonicalize(folder.path()).expect("its path");
        let write = |path: &str, text: &str| {
            let path = folder.join(path);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("it is made");
            std::fs::write(path, text).expect("it is written");
        };
        write("app/.git/worktrees/side/commondir", "../..\n");
        write("app/.git/worktrees/side/gitdir", &format!("{}\n", folder.join("side/.git").display()));
        write("side/.git", &format!("gitdir: {}\n", folder.join("app/.git/worktrees/side").display()));
        // It claims to be that worktree.
        write("other/.git", &format!("gitdir: {}\n", folder.join("app/.git/worktrees/side").display()));
        let [app, side, other] = ["app", "side", "other"].map(|name| folder.join(name));
        for root in [&app, &side, &other] {
            ProjectProperties::keep_in_memory(MachinePath::new(root));
            encodings::project_opened(MachinePath::new(root), None);
        }
        let of = |root: &MachinePath| (ProjectProperties::get(root, "a"), ProjectProperties::get_own(root, "b"));

        ProjectProperties::set(MachinePath::new(&side), "a", 1.into());
        ProjectProperties::set_own(MachinePath::new(&side), "b", 2.into());
        assert_eq!(
            [&app, &side, &other].map(|root| of(MachinePath::new(root))),
            [(Some(1.into()), None), (Some(1.into()), Some(2.into())), (None, None)]
        );

        // The message that is being written stays, those of commits are offered in all.
        vcs_configuration::set_last_commit_message(MachinePath::new(&app), "Draft");
        vcs_configuration::save_commit_message(MachinePath::new(&side), "Done");
        assert_eq!(vcs_configuration::last_commit_message(MachinePath::new(&app)).as_deref(), Some("Draft"));
        assert_eq!(vcs_configuration::recent_messages(MachinePath::new(&app)), ["Done"]);

        // Encodings are held for open projects, for each with its own files.
        encodings::change(MachinePath::new(&app), |encodings| drop(encodings.files.insert(app.join("a.txt").into(), Charset::UTF_16LE)));
        assert_eq!(encodings::of(MachinePath::new(&side.join("a.txt"))), Charset::UTF_16LE);
        assert_eq!(encodings::of(MachinePath::new(&other.join("a.txt"))), Charset::UTF_8);
    }
}
