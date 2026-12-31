// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/findInProject/FindInProjectManager.java
// - platform/lang-impl/src/com/intellij/find/impl/FindInProjectUtil.java
// - platform/usageView-impl/src/com/intellij/usages/impl/SearchForUsagesRunnable.java
// - platform/usageView-impl/src/com/intellij/usages/impl/rules/UsageTypeGroupingRule.java

//! A search in files for the Find tool window: everything it finds, without the popup's pages.

use std::sync::Arc;

use gpui::{App, AsyncApp};
use jolt_editor::search::{Search, SearchOptions};
use jolt_editor::{Document, DocumentChange};
use jolt_protocol::{ConfigurationFiles, FindUsagesAt, MatchRows, SearchPattern, SearchedFiles, Watching};
use jolt_ui::popup_menu::ActionTexts;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::searching::ask_usages_at;
use super::{Buffers, FindModel, TextSearch, scope_of, these};
use crate::usage_view::model::Usage;
use crate::usage_view::snippet;

/// What to search for and where, to run now and to run again.
#[derive(Clone)]
pub(crate) struct FindRequest {
    pub(crate) model: FindModel,
    pub(super) files: SearchedFiles,
    /// The folder searched, and the project's.
    pub(super) folder: MachinePathBuf,
    pub(super) project: MachinePathBuf,
    /// `UsageViewPresentation.getScopeText` (`FindInProjectUtil.getTitleForScope`).
    pub(crate) scope: String,
    pub(crate) replace: bool,
    pub(super) search: Option<Arc<Search>>,
    pub(super) mask: String,
    /// Whether many results are asked about (`UsageLimitUtil`): not those of one file.
    pub(crate) asks: bool,
    /// `FindModel.isSearchInProjectFiles`: the project's configuration files too.
    pub(crate) project_files: bool,
}

fn message(key: &str, args: &[&str], cx: &App) -> String {
    ActionTexts::message("messages.FindBundle", key, args, cx).map(|text| text.to_string()).unwrap_or_default()
}

impl FindRequest {
    /// `FindUtil.findAllAndShow`: the find bar's search, in all of its file.
    pub fn in_file(path: MachinePathBuf, project: MachinePathBuf, text: String, options: SearchOptions, cx: &App) -> Self {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let search = Search::new(&text, options).and_then(Result::ok).map(Arc::new);
        let mut model = FindModel::new(cx);
        model.query = Some(text);
        model.options = options;
        model.file_mask = None;
        model.scope = super::Scope::Custom;
        Self {
            model,
            folder: path.parent().unwrap_or(&project).to_owned(),
            files: these(vec![path]),
            project,
            scope: message("file.scope.name.0", &[&name], cx),
            replace: false,
            search,
            mask: String::new(),
            asks: false,
            // `findAll` doesn't go through `FileScanner`.
            project_files: true,
        }
    }

    /// A search that makes usages of whole files, those [`Self::in_files`] gives it (`UsageInfo(psi)`).
    pub fn whole_files(project: MachinePathBuf, cx: &App) -> Self {
        let model = FindModel { query: None, ..FindModel::new(cx) };
        Self {
            model,
            files: these(Vec::new()),
            folder: project.clone(),
            project,
            scope: String::new(),
            replace: false,
            search: None,
            mask: String::new(),
            asks: false,
            project_files: true,
        }
    }

    pub fn in_files(self, paths: Vec<MachinePathBuf>) -> Self {
        Self { files: these(paths), ..self }
    }

    pub fn query(&self) -> &str {
        self.model.query.as_deref().unwrap_or_default()
    }

    pub fn search(&self) -> Option<&Arc<Search>> {
        self.search.as_ref()
    }

    pub fn replacement(&self) -> &str {
        &self.model.replacement
    }

    /// `find.context.presentation.scope.label`, for a search in comments or strings only.
    fn context_text(&self, cx: &App) -> String {
        match self.model.options.context {
            jolt_editor::search::SearchContext::Any => String::new(),
            context => message("find.context.presentation.scope.label", &[&jolt_editor::search_context::name(context, cx)], cx),
        }
    }

    /// `setupViewPresentation`: the tab's title.
    pub fn tab_text(&self, cx: &App) -> String {
        let context = self.context_text(cx);
        if self.query().is_empty() {
            message("tab.title.files", &[], cx)
        } else if self.replace {
            message("replace.usage.view.tab.text", &[self.query(), self.replacement(), &context], cx)
        } else {
            message("find.usage.view.tab.text", &[self.query(), &context], cx)
        }
    }

    /// The target's text (`StringUsageTarget.getPresentableText`).
    pub fn target_text(&self, cx: &App) -> String {
        let context = self.context_text(cx);
        if self.query().is_empty() {
            let mut scope = self.scope.chars();
            let scope: String = scope.next().into_iter().flat_map(char::to_lowercase).chain(scope).collect();
            message("tab.title.files.in.scope", &[&scope], cx)
        } else if self.replace {
            message("replace.usage.view.toolwindow.title", &[self.query(), self.replacement(), &self.scope, &context], cx)
        } else {
            message("find.usage.view.toolwindow.title", &[self.query(), &self.scope, &context], cx)
        }
    }

    /// `getLongDescriptiveName`: the target's text, for a replace with a small letter at its start (`ReplaceInProjectTarget`).
    pub fn descriptive_name(&self, cx: &App) -> String {
        let text = self.target_text(cx);
        if !self.replace {
            return text;
        }
        let mut rest = text.chars();
        rest.next().into_iter().flat_map(char::to_lowercase).chain(rest.as_str().chars()).collect()
    }

    /// `getSearchString`, for a search that finds nothing.
    pub fn search_text(&self, cx: &App) -> String {
        // The search context's ordinal.
        use jolt_editor::search::SearchContext::*;
        let context = match self.model.options.context {
            Any => "0",
            InStringLiterals => "1",
            InComments => "2",
            ExceptStringLiterals => "3",
            ExceptComments => "4",
            ExceptCommentsAndStringLiterals => "5",
        };
        message("find.occurrences.search.string", &[self.query(), context], cx)
    }

    /// The group over all the usages (`NonCodeUsageGroupingRule.buildText`).
    pub fn found_text(&self, cx: &App) -> String {
        // UsageViewBundle `usage.view.results.node.code`, which a search for files leaves.
        let found = if self.query().is_empty() { "In Code".to_owned() } else { message("found.occurrences", &[], cx) };
        format!("{found} in {}", self.scope)
    }

    /// Searches the scope, giving `take` what it finds until that has enough, which it can say after `first` usages. Tells whether
    /// there are more in the project's configuration files, which were left out.
    pub async fn run(
        &self,
        open: &[MachinePathBuf],
        buffers: &Buffers,
        first: usize,
        take: &mut impl AsyncFnMut(Vec<Usage>) -> bool,
        cx: &mut AsyncApp,
    ) -> bool {
        let pattern = |search: &Arc<Search>| SearchPattern { text: self.query().to_owned(), options: search.options() };
        let search = TextSearch {
            scope: scope_of(&self.folder, &self.project, self.files.clone()),
            pattern: self.search.as_ref().map(pattern),
            mask: self.mask.clone(),
            open: open.to_vec(),
            configuration: if self.project_files { ConfigurationFiles::Searched } else { ConfigurationFiles::Checked },
            rows: MatchRows::Usages,
            after: None,
        };
        search.run(buffers, first, self.search.is_none(), take, cx).await
    }
}

/// Where usages count (`SearchScope`), by its name.
#[derive(Clone)]
pub(crate) struct UsageScope {
    pub name: String,
    pub(super) files: SearchedFiles,
}

impl UsageScope {
    pub fn project() -> Self {
        // CoreBundle `psi.search.scope.project`.
        Self { name: "Project Files".into(), files: SearchedFiles::Project }
    }

    /// `GlobalSearchScope.everythingScope`: the libraries' files too.
    pub fn everywhere() -> Self {
        Self { name: "All Places".into(), files: SearchedFiles::Everything }
    }

    /// Asks for the usages at places that a language server found (`LspReferencesQuery`), those in the scope.
    pub fn usages_at(
        &self,
        places: Vec<jolt_lsp::Target>,
        project: &MachinePath,
        buffers: &Buffers,
        cx: &mut App,
    ) -> Watching<FindUsagesAt> {
        ask_usages_at(places, project, self.files.clone(), buffers, cx)
    }
}

/// Gives the first of the usages on a line the text for them all.
fn merge_snippets(doc: &Document, usages: &mut [Usage]) {
    for row in usages.chunk_by_mut(|a, b| a.line == b.line) {
        let line = row[0].line;
        let ranges: Vec<_> = row.iter().map(|usage| (usage.range.start, usage.range.end)).collect();
        row[0].merged_snippet = (ranges.len() > 1).then(|| snippet::extract(doc, line, &ranges));
    }
}

/// Moves a file's usages with a change of its document, now `doc`, and reads their texts again;
/// those whose text is gone go too (their range markers are invalid).
pub(crate) fn follow_change(usages: &mut Vec<Usage>, doc: &Document, change: &DocumentChange) {
    usages.retain_mut(|usage| match jolt_editor::apply_change(usage.range.clone(), change) {
        Some(range) if range.end <= doc.len_chars() && (!range.is_empty() || usage.range.is_empty()) => {
            usage.range = range;
            true
        }
        _ => false,
    });
    for usage in usages.iter_mut() {
        usage.line = doc.position_of(usage.range.start).0;
        usage.snippet = snippet::extract(doc, usage.line, &[(usage.range.start, usage.range.end)]);
    }
    merge_snippets(doc, usages);
}
