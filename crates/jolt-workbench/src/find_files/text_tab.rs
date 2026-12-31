// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/searchEverywhere/shared/src/providers/text/SeTextItemsProvider.kt
// - platform/lang-impl/src/com/intellij/find/impl/JComboboxAction.kt

//! The searched scopes and the text search behind Search Everywhere's tabs, sharing the search in
//! files' model.

use std::sync::Arc;

use gpui::App;
use jolt_editor::search::{Search, SearchContext, SearchOptions};
use jolt_protocol::{ConfigurationFiles, FindFiles, MatchRows, SearchPattern, SearchScope, SearchedFiles};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::find_model::FilesSettings;
use super::searching::next_listing;
use super::{Buffers, FindModel, FindRequest, NamedScope, TextSearch, scope_of, scopes};

/// `scopes`' first two: `EverythingGlobalScope` and the project's.
pub(crate) const ALL_PLACES: usize = 0;
pub(crate) const PROJECT_FILES: usize = 1;

/// The project as a search finds it when the popup opens.
pub(crate) struct SearchSource {
    root: MachinePathBuf,
    open: Vec<MachinePathBuf>,
    buffers: Arc<Buffers>,
    scopes: Vec<NamedScope>,
    /// The scopes' files are listed once.
    listing: u64,
    /// Where the scopes of the local changes start.
    pub local_changes: Option<usize>,
}

impl SearchSource {
    /// `open` are the open files in their tabs' order.
    pub fn new(
        root: MachinePathBuf,
        open: Vec<MachinePathBuf>,
        buffers: Arc<Buffers>,
        recent: &[MachinePathBuf],
        current: Option<&MachinePath>,
        has_repository: bool,
    ) -> Self {
        let (scopes, local_changes) = scopes(&root, has_repository, recent, &open, current);
        Self { root, open, buffers, scopes, listing: next_listing(), local_changes }
    }

    /// A chooser of these scopes on the whole project (`GlobalSearchScope.projectScope`).
    pub fn scope_chooser(&self, cx: &mut App) -> gpui::Entity<jolt_ui::combo_box::ComboBox> {
        let project = self.scopes.iter().position(|scope| scope.files == SearchedFiles::Project).unwrap_or(0);
        self.scope_chooser_on(project, cx)
    }

    /// The same on the scope `selected`.
    pub fn scope_chooser_on(&self, selected: usize, cx: &mut App) -> gpui::Entity<jolt_ui::combo_box::ComboBox> {
        super::scope_chooser(&self.scopes, self.local_changes, selected, cx)
    }

    pub fn root(&self) -> &MachinePath {
        &self.root
    }

    /// The texts that may differ from the disk.
    pub fn buffers(&self) -> Arc<Buffers> {
        self.buffers.clone()
    }

    pub fn scope_name(&self, scope: usize) -> &str {
        self.scopes.get(scope).map_or("", |scope| &scope.name)
    }

    /// The scopes to choose from, by their index, with their names and icons: the global ones.
    pub fn scopes(&self) -> impl Iterator<Item = (usize, &str, Option<&'static str>)> {
        let global = self.scopes.iter().enumerate().filter(|(_, scope)| scope.is_global());
        global.map(|(index, scope)| (index, scope.name.as_str(), scope.icon))
    }

    /// All the scopes, those of parts of files too (`ScopeOption.USAGE_VIEW`).
    pub fn all_scopes(&self) -> impl Iterator<Item = (usize, &str, Option<&'static str>)> {
        self.scopes.iter().enumerate().map(|(index, scope)| (index, scope.name.as_str(), scope.icon))
    }

    /// The scope for the usages of a name.
    pub fn usage_scope(&self, scope: usize) -> super::UsageScope {
        super::UsageScope { name: self.scope_name(scope).to_owned(), files: self.files(scope) }
    }

    fn files(&self, scope: usize) -> SearchedFiles {
        self.scopes.get(scope).map_or(SearchedFiles::Project, |scope| scope.files.clone())
    }

    /// The scope as the searches here know it.
    pub fn searched(&self, scope: usize) -> SearchScope {
        SearchScope { listing: Some(self.listing), ..scope_of(&self.root, &self.root, self.files(scope)) }
    }

    /// The search for files and folders by their names, at most `limit`.
    pub fn file_search(&self, pattern: String, hidden_types: Vec<String>, scope: usize, limit: usize) -> FindFiles {
        FindFiles { scope: self.searched(scope), pattern, hidden_types, limit }
    }

    /// The search for the model's text in a scope; none for a text that can't be searched for.
    pub fn text_search(&self, model: &FindModel, scope: usize) -> Option<TextSearch> {
        let (text, options) = (model.query.as_deref()?, options(model));
        matches!(Search::new(text, options), Some(Ok(_))).then(|| TextSearch {
            scope: self.searched(scope),
            pattern: Some(SearchPattern { text: text.to_owned(), options }),
            mask: model.file_mask.clone().unwrap_or_default(),
            open: self.open.clone(),
            configuration: ConfigurationFiles::LeftOut,
            rows: MatchRows::PerLine,
            after: None,
        })
    }

    /// The same search for the Find tool window.
    pub fn request(&self, model: &FindModel, scope: usize) -> FindRequest {
        let mut model = model.clone();
        model.options = options(&model);
        model.scope = if scope == PROJECT_FILES { super::Scope::Project } else { super::Scope::Custom };
        FindRequest {
            files: self.files(scope),
            folder: self.root.clone(),
            project: self.root.clone(),
            scope: self.scope_name(scope).to_owned(),
            replace: false,
            search: Search::new(model.query.as_deref().unwrap_or_default(), model.options).and_then(Result::ok).map(Arc::new),
            mask: model.file_mask.clone().unwrap_or_default(),
            asks: true,
            project_files: false,
            model,
        }
    }
}

/// The options the popup's toggles hold; it has no search context to choose.
fn options(model: &FindModel) -> SearchOptions {
    SearchOptions { context: SearchContext::Any, ..model.options }
}

impl FindModel {
    /// `FindModel.initStringToFind`.
    pub(crate) fn set_query(&mut self, query: String) {
        self.query = Some(query);
    }

    pub(crate) fn file_mask(&self) -> Option<&str> {
        self.file_mask.as_deref()
    }

    pub(crate) fn set_file_mask(&mut self, mask: Option<String>) {
        self.file_mask = mask;
    }

    /// The options and the mask chosen in Search Everywhere, for the next search in files.
    pub(crate) fn take_options(&mut self, from: &Self) {
        self.options = SearchOptions { context: self.options.context, ..from.options };
        self.file_mask = from.file_mask.clone();
        if from.query.as_deref().is_some_and(|query| !query.is_empty()) {
            self.query = from.query.clone();
        }
    }
}

/// `getRecentFileMasks`, the newest first.
pub(crate) fn recent_masks(cx: &App) -> Vec<String> {
    FilesSettings::get(cx).recent_masks.into_iter().rev().collect()
}
