// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/searchEverywhere/shared/src/providers/text/SeTextItemsProvider.kt
// - platform/lang-impl/src/com/intellij/find/impl/JComboboxAction.kt

//! The searched scopes and the text search behind Search Everywhere's tabs, sharing the search in
//! files' model.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui::App;
use jolt_editor::Document;
use jolt_editor::search::{Search, SearchContext, SearchOptions};

use super::find_model::FilesSettings;
use super::{Buffers, FileScan, Files, FindModel, FindRequest, Hit, NamedScope, scopes};

/// `scopes`' first two: `EverythingGlobalScope` and the project's.
pub(crate) const ALL_PLACES: usize = 0;
pub(crate) const PROJECT_FILES: usize = 1;

/// The project as a search finds it when the popup opens.
pub(crate) struct SearchSource {
    root: PathBuf,
    open: Vec<PathBuf>,
    buffers: Arc<Buffers>,
    scopes: Vec<NamedScope>,
    /// Where the scopes of the local changes start.
    pub local_changes: Option<usize>,
}

/// A text search to run in the background.
pub(crate) struct TextJob {
    root: PathBuf,
    open: Vec<PathBuf>,
    files: Files,
    mask: String,
    search: Search,
    buffers: Arc<Buffers>,
}

/// A text search under way.
pub(crate) struct TextScan {
    scan: FileScan,
    search: Search,
    buffers: Arc<Buffers>,
}

impl SearchSource {
    /// `open` are the open files in their tabs' order, `documents` the texts that may differ from
    /// the disk.
    pub fn new(
        root: PathBuf,
        open: Vec<PathBuf>,
        documents: Vec<(PathBuf, Arc<Document>)>,
        recent: &[PathBuf],
        current: Option<&Path>,
    ) -> Self {
        let (scopes, local_changes) = scopes(&root, recent, &open, current);
        Self { root, open, buffers: Arc::new(documents.into_iter().collect()), scopes, local_changes }
    }

    /// A chooser of these scopes on the whole project (`GlobalSearchScope.projectScope`).
    pub fn scope_chooser(&self, cx: &mut App) -> gpui::Entity<jolt_ui::combo_box::ComboBox> {
        let project = self.scopes.iter().position(|scope| matches!(scope.files, Files::Project)).unwrap_or(0);
        self.scope_chooser_on(project, cx)
    }

    /// The same on the scope `selected`.
    pub fn scope_chooser_on(&self, selected: usize, cx: &mut App) -> gpui::Entity<jolt_ui::combo_box::ComboBox> {
        super::scope_chooser(&self.scopes, self.local_changes, selected, cx)
    }

    pub fn root(&self) -> &Path {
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

    fn files(&self, scope: usize) -> Files {
        self.scopes.get(scope).map_or(Files::Project, |scope| scope.files.clone())
    }

    /// Lists the scope's files, off the main thread.
    pub fn list(&self, scope: usize) -> impl FnOnce() -> Vec<PathBuf> + Send + 'static {
        let (files, root) = (self.files(scope), self.root.clone());
        move || {
            let mut list = files.list(&root, &root);
            list.sort();
            list.dedup();
            list
        }
    }

    /// The search for the model's text in a scope; none for a text that can't be searched for.
    pub fn text_job(&self, model: &FindModel, scope: usize) -> Option<TextJob> {
        let search = Search::new(model.query.as_deref()?, options(model)).and_then(Result::ok)?;
        Some(TextJob {
            root: self.root.clone(),
            open: self.open.clone(),
            files: self.files(scope),
            mask: model.file_mask.clone().unwrap_or_default(),
            search,
            buffers: self.buffers.clone(),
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

impl TextJob {
    /// The search through the scope's files, as `SearchSource::list` lists them.
    pub fn start(self, list: &[PathBuf]) -> TextScan {
        let scan = FileScan::over(&self.root, &self.root, &self.open, self.files, list, &self.mask).without_project_files();
        TextScan { scan, search: self.search, buffers: self.buffers }
    }
}

impl TextScan {
    /// The next `limit` matches, those of one line in one row; `shown` are the rows before.
    pub fn page(&mut self, limit: usize, shown: &[Hit], cancel: &AtomicBool) -> Vec<Hit> {
        let mut found = Vec::new();
        self.scan.page(&self.buffers, Some(&self.search), limit, true, shown, cancel, |hits, _, _| found.extend(hits));
        found
    }

    /// Whether every file has been searched.
    pub fn exhausted(&self) -> bool {
        self.scan.next >= self.scan.paths.len()
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_through_the_matches() {
        let root = std::env::temp_dir().join(format!("jolt-text-tab-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), "one one\ntwo\none\n").unwrap();
        std::fs::write(root.join("b.md"), "one\n").unwrap();
        let source = SearchSource::new(root.clone(), vec![], vec![], &[], None);
        let mut model = FindModel {
            query: Some("one".into()),
            replacement: String::new(),
            options: SearchOptions::default(),
            file_mask: None,
            scope: super::super::Scope::Project,
            directory: None,
            recursive: true,
        };
        let cancel = AtomicBool::new(false);
        let mut scan = source.text_job(&model, PROJECT_FILES).unwrap().start(&source.list(PROJECT_FILES)());
        let first = scan.page(3, &[], &cancel);
        // The two matches of a line are one row.
        assert_eq!(first.iter().map(|hit| hit.line).collect::<Vec<_>>(), [0, 2]);
        let rest = scan.page(3, &first, &cancel);
        assert_eq!(rest.len(), 1);
        assert!(scan.exhausted());
        model.set_file_mask(Some("*.md".into()));
        assert_eq!(source.text_job(&model, PROJECT_FILES).unwrap().start(&source.list(PROJECT_FILES)()).page(9, &[], &cancel).len(), 1);
        model.set_query(String::new());
        assert!(source.text_job(&model, PROJECT_FILES).is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
