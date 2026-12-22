// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/analysis-impl/src/com/intellij/find/impl/FindSettingsBase.java
// - platform/analysis-impl/src/com/intellij/find/impl/FindInProjectSettingsBase.java
// - platform/lang-impl/src/com/intellij/find/impl/LangFindSettingsImpl.kt
// - platform/lang-impl/src/com/intellij/find/impl/FindManagerBase.java
// - platform/lang-impl/src/com/intellij/find/impl/FindUIHelper.java

//! What the searches start from: the project's last search in files, and the settings and recent
//! texts kept from one run to the next.

use std::path::Path;

use gpui::{App, WindowId};
use jolt_editor::{FindHistory, FindSettings, SearchOptions};
use jolt_settings::{AppProperties, ProjectProperties};
use serde::{Deserialize, Serialize};

use super::Scope;

/// `FindSettings`' key in the application's properties, and `FindInProjectRecents`' in a project's.
const SETTINGS_KEY: &str = "FindSettings";
const RECENTS_KEY: &str = "FindInProjectRecents";

/// `LangFindSettingsImpl`'s file masks on a fresh configuration, newest last, with IntelliJ IDEA's
/// primary language, Java (its `properties` and `jsp`), then `xml`, `html` and `css`, each added
/// in reverse.
const DEFAULT_FILE_MASKS: [&str; 6] = ["*.css", "*.html", "*.xml", "*.jsp", "*.properties", "*.java"];
/// `FindInProjectSettingsBase.MAX_RECENT_SIZE`.
const MAX_RECENT_SIZE: usize = 300;

/// The application's settings for searches in files (`FindSettings`).
#[derive(Clone)]
pub(super) struct FilesSettings {
    options: SearchOptions,
    recursive: bool,
    /// `getDefaultScopeName`: the scope chooser's scope, selected again next time.
    pub scope: Option<String>,
    file_mask: Option<String>,
    /// `getRecentFileMasks`, newest last.
    pub recent_masks: Vec<String>,
    /// `isShowResultsInSeparateView`.
    pub new_tab: bool,
}

impl gpui::Global for FilesSettings {}

impl Default for FilesSettings {
    fn default() -> Self {
        Self {
            options: SearchOptions::default(),
            recursive: true,
            scope: None,
            file_mask: None,
            recent_masks: DEFAULT_FILE_MASKS.map(str::to_owned).to_vec(),
            new_tab: false,
        }
    }
}

impl FilesSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }
}

/// `FindSettingsBase`'s state, the find bar's part (`LOCAL_*`) too.
#[derive(Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct State {
    case_sensitive_search: bool,
    whole_words_only: bool,
    regular_expressions: bool,
    local_case_sensitive_search: bool,
    local_whole_words_only: bool,
    local_regular_expressions: bool,
    with_subdirectories: bool,
    show_results_in_separate_view: bool,
    scroll_to_results_during_typing: bool,
    search_scope: Option<String>,
    file_mask: Option<String>,
    recent_file_masks: Vec<String>,
}

impl Default for State {
    fn default() -> Self {
        Self::new(&FindSettings::default(), &FilesSettings::default())
    }
}

impl State {
    fn new(bar: &FindSettings, files: &FilesSettings) -> Self {
        Self {
            case_sensitive_search: files.options.case_sensitive,
            whole_words_only: files.options.whole_words,
            regular_expressions: files.options.regex,
            local_case_sensitive_search: bar.options.case_sensitive,
            local_whole_words_only: bar.options.whole_words,
            local_regular_expressions: bar.options.regex,
            with_subdirectories: files.recursive,
            show_results_in_separate_view: files.new_tab,
            scroll_to_results_during_typing: bar.scroll_to_results,
            search_scope: files.scope.clone(),
            file_mask: files.file_mask.clone(),
            recent_file_masks: files.recent_masks.clone(),
        }
    }

    fn settings(self) -> (FindSettings, FilesSettings) {
        let options = |case_sensitive, whole_words, regex| SearchOptions { case_sensitive, whole_words, regex, ..Default::default() };
        let bar = FindSettings {
            options: options(self.local_case_sensitive_search, self.local_whole_words_only, self.local_regular_expressions),
            scroll_to_results: self.scroll_to_results_during_typing,
            ..Default::default()
        };
        let files = FilesSettings {
            options: options(self.case_sensitive_search, self.whole_words_only, self.regular_expressions),
            recursive: self.with_subdirectories,
            scope: self.search_scope,
            file_mask: self.file_mask,
            recent_masks: self.recent_file_masks,
            new_tab: self.show_results_in_separate_view,
        };
        (bar, files)
    }
}

/// Reads the application's settings.
pub(crate) fn load_settings(cx: &mut App) {
    let state = AppProperties::get(SETTINGS_KEY).and_then(|value| serde_json::from_value::<State>(value).ok()).unwrap_or_default();
    let (bar, files) = state.settings();
    cx.set_global(bar);
    cx.set_global(files);
}

/// A project's recent texts, as its properties hold them.
#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RecentsState {
    find_strings: Vec<String>,
    replace_strings: Vec<String>,
    dir_strings: Vec<String>,
}

/// Reads the recent texts of the project opened in `window`.
pub(crate) fn project_opened(root: &Path, window: WindowId, cx: &mut App) {
    let state: RecentsState =
        ProjectProperties::get(root, RECENTS_KEY).and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default();
    FindHistory::project_opened(window, [state.find_strings, state.replace_strings, state.dir_strings], cx);
}

/// Writes the application's settings and the recent texts of the project in `window`, as the
/// platform does when its frame is deactivated.
pub(crate) fn save(root: &Path, window: WindowId, cx: &App) {
    let bar = cx.try_global::<FindSettings>().cloned().unwrap_or_default();
    let state = State::new(&bar, &FilesSettings::get(cx));
    AppProperties::set(SETTINGS_KEY, serde_json::to_value(state).unwrap_or_default());
    let [find_strings, replace_strings, dir_strings] = FindHistory::recents(window, cx);
    let state = RecentsState { find_strings, replace_strings, dir_strings };
    ProjectProperties::set(root, RECENTS_KEY, serde_json::to_value(state).unwrap_or_default());
}

/// A project's search in files (`FindManager.getFindInProjectModel`), kept until it closes.
#[derive(Clone)]
pub(crate) struct FindModel {
    /// `getStringToFind`: none before the first search (`hasStringToFind`), which starts from the
    /// most recent one.
    pub(super) query: Option<String>,
    pub(super) replacement: String,
    pub(crate) options: SearchOptions,
    /// `getFileFilter`, while its check box is on.
    pub(super) file_mask: Option<String>,
    pub(super) scope: Scope,
    /// `getDirectoryName`, the Directory scope's.
    pub(super) directory: Option<String>,
    pub(super) recursive: bool,
}

impl FindModel {
    /// The same text, searched for as it is, in files of any name.
    pub fn plain(&self) -> Self {
        Self { options: SearchOptions::default(), file_mask: None, ..self.clone() }
    }

    /// `initModelBySetings`.
    pub fn new(cx: &App) -> Self {
        let settings = FilesSettings::get(cx);
        Self {
            query: None,
            replacement: String::new(),
            options: settings.options,
            file_mask: settings.file_mask,
            scope: Scope::Project,
            directory: None,
            recursive: settings.recursive,
        }
    }

    /// `FindInProjectUtil.setDirectoryName`: searches in that folder.
    pub fn set_directory(&mut self, directory: &Path) {
        self.scope = Scope::Directory;
        self.directory = Some(directory.display().to_string());
    }

    /// `initStringToFind`, with the find bar's replacement for a replace.
    pub fn set_text(&mut self, query: String, replacement: Option<String>) {
        self.query = Some(query);
        if let Some(replacement) = replacement {
            self.replacement = replacement;
        }
    }

    /// `FindUIHelper.updateFindSettings`: the settings the next run starts from. The search
    /// context isn't among them.
    pub(super) fn update_settings(&self, cx: &mut App) {
        let settings = cx.default_global::<FilesSettings>();
        settings.options = self.options;
        if self.directory.as_ref().is_some_and(|directory| !directory.is_empty()) {
            settings.recursive = self.recursive;
        }
        settings.file_mask = self.file_mask.clone();
        if let Some(mask) = &self.file_mask {
            settings.recent_masks.retain(|recent| recent != mask);
            settings.recent_masks.push(mask.clone());
            let excess = settings.recent_masks.len().saturating_sub(MAX_RECENT_SIZE);
            settings.recent_masks.drain(..excess);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_restart() {
        let bar = FindSettings { scroll_to_results: false, ..Default::default() };
        let mut files = FilesSettings { recursive: false, scope: Some("Open Files".into()), ..Default::default() };
        files.options.regex = true;
        files.recent_masks.push("*.rs".into());
        let text = serde_json::to_string(&State::new(&bar, &files)).unwrap();
        let (bar, files) = serde_json::from_str::<State>(&text).unwrap().settings();
        assert!(!bar.scroll_to_results && !bar.options.regex);
        assert!(files.options.regex && !files.recursive);
        assert_eq!(files.scope.as_deref(), Some("Open Files"));
        assert_eq!(files.recent_masks.last().unwrap(), "*.rs");
        // A setting the file doesn't have keeps its default.
        let (bar, files) = serde_json::from_str::<State>("{}").unwrap().settings();
        assert!(bar.scroll_to_results && files.recursive);
        assert_eq!(files.recent_masks, DEFAULT_FILE_MASKS);
    }
}
