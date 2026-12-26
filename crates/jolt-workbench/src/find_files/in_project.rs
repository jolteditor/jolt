// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/findInProject/FindInProjectManager.java
// - platform/lang-impl/src/com/intellij/find/impl/FindInProjectUtil.java
// - platform/usageView-impl/src/com/intellij/usages/impl/SearchForUsagesRunnable.java
// - platform/usageView-impl/src/com/intellij/usages/impl/rules/UsageTypeGroupingRule.java

//! A search in files for the Find tool window: everything it finds, without the popup's pages.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::App;
use jolt_editor::search::{Search, SearchOptions};
use jolt_editor::{Document, DocumentChange};
use jolt_ui::popup_menu::ActionTexts;

use super::{Buffers, FileScan, Files, FindModel, load};
use crate::usage_view::model::{Usage, UsageKind};
use crate::usage_view::snippet;

/// What to search for and where, to run now and to run again.
#[derive(Clone)]
pub(crate) struct FindRequest {
    pub(crate) model: FindModel,
    pub(super) files: Files,
    /// The folder searched, and the project's.
    pub(super) folder: PathBuf,
    pub(super) project: PathBuf,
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
    pub fn in_file(path: PathBuf, project: PathBuf, text: String, options: SearchOptions, cx: &App) -> Self {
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
            files: Files::These(vec![path]),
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
    pub fn whole_files(project: PathBuf, cx: &App) -> Self {
        let model = FindModel { query: None, ..FindModel::new(cx) };
        Self {
            model,
            files: Files::These(Vec::new()),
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

    pub fn in_files(self, paths: Vec<PathBuf>) -> Self {
        Self { files: Files::These(paths), ..self }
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
            context => message("find.context.presentation.scope.label", &[&context.name(cx)], cx),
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

    /// Searches the scope, giving `report` each file's usages. Tells whether there are more in the
    /// project's configuration files, which were left out.
    pub fn run(&self, open: &[PathBuf], buffers: &Buffers, cancel: &AtomicBool, mut report: impl FnMut(Vec<Usage>)) -> bool {
        let mut scan = FileScan::new(&self.folder, &self.project, open, self.files.clone(), &self.mask);
        if !self.project_files {
            scan = scan.without_project_files();
        }
        scan.page(buffers, self.search.as_deref(), usize::MAX, false, &[], cancel, |hits, _, doc| {
            let mut usages: Vec<_> = hits
                .into_iter()
                .map(|hit| Usage {
                    id: 0,
                    path: hit.path,
                    name: hit.name,
                    line: hit.line,
                    range: hit.start..hit.end,
                    kind: UsageKind::Unclassified,
                    snippet: hit.snippet,
                    merged_snippet: None,
                    file_icon: self.search.is_none(),
                    excluded: false,
                })
                .collect();
            for usage in &mut usages {
                // `ChunkExtractor.processTokens` looks no further than the first line.
                let line_end = doc.char_index(usage.line, doc.line_len(usage.line)).max(usage.range.start);
                usage.kind = kind_of(doc, usage.range.start..usage.range.end.min(line_end));
            }
            merge_snippets(doc, &mut usages);
            report(usages);
        });
        scan.finds_in_skipped(buffers, self.search.as_deref(), cancel)
    }
}

/// Where usages count (`SearchScope`), by its name.
#[derive(Clone)]
pub(crate) struct UsageScope {
    pub name: String,
    pub(super) files: Files,
}

impl UsageScope {
    pub fn project() -> Self {
        // CoreBundle `psi.search.scope.project`.
        Self { name: "Project Files".into(), files: Files::Project }
    }

    /// `GlobalSearchScope.everythingScope`: the libraries' files too.
    pub fn everywhere() -> Self {
        Self { name: "All Places".into(), files: Files::Everything }
    }

    /// `SearchScope.contains`.
    fn filter(&self, project: &Path) -> Box<dyn Fn(&Path) -> bool> {
        match &self.files {
            Files::Everything => Box::new(|_| true),
            Files::Project => {
                let (excluded, project) = (crate::project_view::exclusions(project), project.to_owned());
                Box::new(move |path| path.starts_with(&project) && !excluded.is_excluded(path, false))
            }
            files => {
                let files: std::collections::HashSet<_> = files.list(project, project).into_iter().collect();
                Box::new(move |path| files.contains(path))
            }
        }
    }
}

/// Usages at the places a language server found (`LspReferencesQuery`), each file's given to
/// `report`: those in the scope. Returns how many places are outside of it.
pub(crate) fn usages_at(
    places: Vec<jolt_lsp::Target>,
    project: &Path,
    scope: &UsageScope,
    buffers: &Buffers,
    cancel: &AtomicBool,
    mut report: impl FnMut(Vec<Usage>),
) -> usize {
    let excluded = crate::project_view::exclusions(project);
    let in_scope = scope.filter(project);
    let mut outside = 0;
    let mut files: std::collections::BTreeMap<PathBuf, Vec<jolt_lsp::types::Range>> = Default::default();
    for place in places {
        if in_scope(&place.path) {
            files.entry(place.path).or_default().push(place.range);
        } else {
            outside += 1;
        }
    }
    // What `FileScan::name_files` does for a search.
    let names: std::collections::HashSet<_> = files.keys().filter_map(|path| path.file_name()).collect();
    let mut same = if files.is_empty() { Vec::new() } else { Files::Project.list(project, project) };
    same.retain(|path| path.file_name().is_some_and(|name| names.contains(name)) && !excluded.is_excluded(path, false));
    for (path, ranges) in &files {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Some(doc) = load(path, buffers) else { continue };
        let mut ranges: Vec<_> = ranges.iter().filter_map(|range| jolt_lsp::to_range(doc.rope(), *range)).collect();
        ranges.sort_by_key(|range| (range.start, range.end));
        ranges.dedup();
        if let Files::ChangedLines(_) = scope.files {
            let count = ranges.len();
            match super::changed_lines(path, &doc) {
                Some(changed) => ranges.retain(|range| changed.iter().any(|lines| lines.contains(&doc.position_of(range.start).0))),
                // A new file is changed throughout.
                None if !super::is_new(path) => ranges.clear(),
                None => {}
            }
            outside += count - ranges.len();
        }
        if ranges.is_empty() {
            continue;
        }
        snippet::parse(&doc);
        let name: Arc<str> = crate::unique_names::unique_name(project, path, same.iter().map(PathBuf::as_path)).into();
        let shared = Arc::new(path.clone());
        let usage = |range: Range<usize>| {
            let line = doc.position_of(range.start).0;
            let line_end = doc.char_index(line, doc.line_len(line)).max(range.start);
            Usage {
                id: 0,
                path: shared.clone(),
                name: name.clone(),
                line,
                kind: kind_of(&doc, range.start..range.end.min(line_end)),
                snippet: snippet::extract(&doc, line, &[(range.start, range.end)]),
                range,
                merged_snippet: None,
                file_icon: true,
                excluded: false,
            }
        };
        let mut usages: Vec<_> = ranges.into_iter().map(usage).collect();
        merge_snippets(&doc, &mut usages);
        report(usages);
    }
    outside
}

/// `UsageTypeGroupingRule.getUsageType` from the text's highlighting: a comment's or a string's
/// when all of it is.
fn kind_of(doc: &Document, range: Range<usize>) -> UsageKind {
    let mut at = range.start;
    let mut kinds = Vec::new();
    for span in doc.highlights(range.clone()) {
        if span.range.start > at && !doc.text(at, span.range.start).trim().is_empty() {
            return UsageKind::Unclassified;
        }
        at = at.max(span.range.end);
        kinds.push(match () {
            () if jolt_syntax::is_comment(span.keys) => UsageKind::Comment,
            () if jolt_syntax::is_string(span.keys) => UsageKind::Literal,
            () => return UsageKind::Unclassified,
        });
    }
    if at < range.end && !doc.text(at, range.end).trim().is_empty() {
        return UsageKind::Unclassified;
    }
    match kinds.first() {
        Some(first) if kinds.iter().all(|kind| kind == first) => *first,
        _ => UsageKind::Unclassified,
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

#[cfg(test)]
mod tests {
    use super::*;
    use jolt_lsp::types::{Position, Range as Span};

    #[test]
    fn places_become_usages_of_the_unsaved_text() {
        let folder = std::env::temp_dir().join(format!("jolt-usages-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("deep")).unwrap();
        let (first, second) = (folder.join("one.rs"), folder.join("deep/one.rs"));
        std::fs::write(&first, "old\n").unwrap();
        std::fs::write(&second, "// name\n").unwrap();
        let buffers = Buffers::from([(first.clone(), Arc::new(Document::from_text("\nname(name)\n")))]);
        let place = |path: &Path, line, start| jolt_lsp::Target {
            path: path.to_owned(),
            range: Span::new(Position::new(line, start), Position::new(line, start + 4)),
        };
        let outside = place(Path::new("/elsewhere/one.rs"), 0, 0);
        let places = vec![place(&first, 1, 5), place(&second, 0, 3), place(&first, 1, 0), outside];
        let mut found = Vec::new();
        let outside = usages_at(places, &folder, &UsageScope::project(), &buffers, &AtomicBool::new(false), |usages| found.extend(usages));
        let shown: Vec<_> = found.iter().map(|usage| (Path::new(&*usage.name), usage.line, usage.range.clone(), usage.kind)).collect();
        assert_eq!(
            shown,
            [
                (Path::new("deep/one.rs"), 0, 3..7, UsageKind::Comment),
                (Path::new("one.rs"), 1, 1..5, UsageKind::Unclassified),
                (Path::new("one.rs"), 1, 6..10, UsageKind::Unclassified),
            ]
        );
        assert_eq!(outside, 1);
        assert!(found[1].merged_snippet.is_some() && found[2].merged_snippet.is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
