// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/impl/FindInProjectTask.java
// - platform/lang-impl/src/com/intellij/find/impl/FindPopupResultsAutoloadHandler.kt
// - platform/lang-impl/src/com/intellij/find/impl/FindInProjectUtil.java

//! Text found in the files of a scope.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::ops::Range;
use std::path::{Path, PathBuf};

use jolt_git::Progress;
use jolt_protocol::{
    ConfigurationFiles, FileMatches, FindText, MatchRow, MatchRows, SearchEnd, SearchPosition, SearchedFiles, TextFound, Updates,
    WorkerPath,
};
use jolt_text::file_mask::FileMask;
use jolt_text::search::Search;
use jolt_text::usages::{UsageKind, kind_of};
use jolt_text::{Document, file_types, snippet, unique_names};
use jolt_util::machine_path::MachinePath;

use super::changed_lines::ChangedLines;
use super::scopes::{Listings, Scope};
use super::texts::{Texts, hash};
use crate::{parallel, path_buf, path_bufs};

/// `FindInProjectTask.findUsages`: the open files first (its priority phase, in their tabs' order), then the scope's other files.
pub fn find(request: FindText, listings: &Listings, updates: &Updates<TextFound>) {
    let progress = Progress::default();
    updates.on_end({
        let progress = progress.clone();
        move |_| progress.cancel()
    });
    let end = search(request, listings, &progress, &mut |file| updates.tell(TextFound::File(file)));
    updates.tell(TextFound::End(end));
}

fn search(request: FindText, listings: &Listings, progress: &Progress, report: &mut dyn FnMut(FileMatches)) -> SearchEnd {
    let search = match request.pattern.map(|pattern| Search::new(&pattern.text, pattern.options)) {
        None => None,
        Some(Some(Ok(search))) => Some(search),
        // One that isn't valid finds nothing.
        Some(_) => return SearchEnd { after: None, is_in_configuration: false },
    };
    let (scope, texts) = (Scope::of(&request.scope), Texts::new(request.texts));
    let listed = listings.files(&scope);
    let mut seen: HashSet<&PathBuf> = HashSet::new();
    let exclusions = matches!(scope.files, SearchedFiles::Project | SearchedFiles::Everything).then(|| scope.exclusions());
    let is_excluded = |path: &Path| exclusions.as_ref().is_some_and(|exclusions| exclusions.is_excluded(path, false));
    let open = path_bufs(&request.open);
    let mut all: Vec<&PathBuf> =
        open.iter().filter(|path| scope.takes_open(path, &listed) && !is_excluded(path) && seen.insert(path)).collect();
    all.extend(listed.iter().filter(|path| !seen.contains(path)));
    let mask = FileMask::new(&request.mask);
    let is_taken = |path: &Path| mask.takes(&path.file_name().unwrap_or_default().to_string_lossy());
    let paths = all.iter().copied().filter(|path| is_taken(path));
    // `FileScanner`'s `skipProjectFile`.
    let is_left_out = |path: &&PathBuf| {
        request.configuration != ConfigurationFiles::Searched && file_types::is_project_or_workspace_file(MachinePath::new(path))
    };
    let (left_out, paths): (Vec<_>, Vec<_>) = paths.partition(is_left_out);
    let mut scan = Scan {
        scope: &scope,
        texts: &texts,
        search: search.as_ref(),
        progress,
        all: &all,
        same_names: HashMap::new(),
        paths,
        next: 0,
        taken: 0,
        hash: None,
        checked: 0,
        matching: VecDeque::new(),
    };
    let mut skipped = Scan { paths: left_out, ..scan.clone() };
    if let Some(after) = request.after {
        scan.go_to(after, seen.len());
    }
    scan.page(request.limit, request.rows, &request.found_before, report);
    let after = scan.position();
    // `projectFileUsagesFound`.
    let mut is_in_configuration = false;
    if after.is_none() && request.configuration == ConfigurationFiles::Checked {
        skipped.page(1, MatchRows::PerMatch, &[], &mut |_| is_in_configuration = true);
    }
    SearchEnd { after, is_in_configuration }
}

#[derive(Clone)]
struct Scan<'a> {
    scope: &'a Scope,
    texts: &'a Texts,
    search: Option<&'a Search>,
    progress: &'a Progress,
    /// The scope's files, those the file mask leaves out too, and which have the same name once that is needed.
    all: &'a [&'a PathBuf],
    same_names: HashMap<&'a OsStr, Vec<&'a Path>>,
    /// Those that are searched.
    paths: Vec<&'a PathBuf>,
    /// The file that goes on, the matches already taken from it, and its text then.
    next: usize,
    taken: usize,
    hash: Option<jolt_protocol::ContentHash>,
    /// How far the files have been looked at for whether they match at all, and those that do.
    checked: usize,
    matching: VecDeque<usize>,
}

impl Scan<'_> {
    /// Goes on where another search ended. The first `open` of the files aren't in the order of their paths.
    fn go_to(&mut self, position: SearchPosition, open: usize) {
        let file = path_buf(&position.file);
        if let Some(index) = self.paths.iter().position(|path| **path == file) {
            (self.next, self.taken, self.hash) = (index, position.taken, position.hash);
        } else {
            // It is gone, so its successor is next.
            let open = open.min(self.paths.len());
            self.next = open + self.paths[open..].partition_point(|path| **path < file);
        }
    }

    /// Where the search goes on. `None` once all files have been searched.
    fn position(&self) -> Option<SearchPosition> {
        let file = WorkerPath::of_this_computer(self.paths.get(self.next)?);
        Some(SearchPosition { file, taken: self.taken, hash: self.hash.filter(|_| self.taken > 0) })
    }

    /// Goes on to the next file with a match, looking at many at once.
    fn skip_unmatched(&mut self, search: &Search) {
        const FILES: usize = 512;
        while self.next < self.paths.len() && !self.progress.is_cancelled() {
            while self.matching.front().is_some_and(|index| *index < self.next) {
                self.matching.pop_front();
            }
            if let Some(index) = self.matching.front() {
                self.next = *index;
                return;
            }
            self.next = self.next.max(self.checked);
            let end = self.paths.len().min(self.next + FILES);
            let (texts, next) = (self.texts, self.next);
            let matches = |index: usize, path: &&PathBuf| {
                let doc = texts.load(path)?;
                (!search.find_all(&doc, 1).is_empty()).then_some(next + index)
            };
            let matching = parallel::filter_map(&self.paths[next..end], self.progress, matches);
            // A look that was cut short tells nothing.
            if !self.progress.is_cancelled() {
                self.matching = matching.into();
                self.checked = end;
            }
        }
    }

    /// The next `limit` matches. Each file's rows go to `report` as it has been searched. `before` was found in the file that this
    /// goes on in. Without a search the files themselves are found (`processUsagesInFile`, `new UsageInfo(psiFile)`).
    fn page(&mut self, limit: usize, kind: MatchRows, before: &[Range<usize>], report: &mut dyn FnMut(FileMatches)) {
        let mut count = 0;
        while count < limit && !self.progress.is_cancelled() {
            if let Some(search) = self.search.filter(|_| self.taken == 0) {
                self.skip_unmatched(search);
                if self.progress.is_cancelled() {
                    break;
                }
            }
            let Some(path) = self.paths.get(self.next).copied() else { break };
            let Some(doc) = self.texts.load(path) else {
                (self.next, self.taken) = (self.next + 1, 0);
                continue;
            };
            let hash = hash(&doc);
            // The file was changed since its last matches were taken: those found are left out by their places, which follow the
            // changes.
            let changed: Option<HashSet<usize>> =
                (self.taken > 0 && self.hash != Some(hash)).then(|| before.iter().map(|range| range.start).collect());
            let wanted = if changed.is_some() { usize::MAX } else { self.taken.saturating_add(limit - count) };
            let matches = match self.search {
                None => vec![(0, doc.len_chars())],
                Some(search) if self.scope.is_of_changed_lines() => {
                    let mut matches = search.find_all(&doc, usize::MAX);
                    if !matches.is_empty() {
                        let changed = ChangedLines::of(path, &doc, &self.texts.encodings);
                        matches.retain(|&(start, end)| changed.have(doc.position_of(start).0, doc.position_of(end).0));
                    }
                    matches
                }
                Some(search) => search.find_all(&doc, wanted),
            };
            let skipped = if changed.is_some() { 0 } else { self.taken.min(matches.len()) };
            let mut taken = skipped;
            let mut found = Vec::new();
            for (index, (start, end)) in matches.into_iter().enumerate().skip(skipped) {
                if count + found.len() == limit {
                    break;
                }
                taken = index + 1;
                if changed.as_ref().is_none_or(|before| !before.contains(&start)) {
                    found.push(start..end);
                }
            }
            count += found.len();
            let goes_on = self.taken > 0;
            if count < limit {
                (self.next, self.taken) = (self.next + 1, 0);
            } else {
                (self.taken, self.hash) = (taken, Some(hash));
            }
            if !found.is_empty() {
                let matches = found.len();
                let mut rows = rows_of(&doc, found, kind);
                // A row that is there already (`containsRowKey`): the page before ended within its line.
                if goes_on && kind == MatchRows::PerLine {
                    let lines: HashSet<usize> = before.iter().map(|range| doc.position_of(range.start).0).collect();
                    rows.retain(|row| !lines.contains(&row.line));
                }
                let name = self.name_of(path);
                report(FileMatches { path: WorkerPath::of_this_computer(path), name, hash, count: matches, rows });
            }
        }
    }

    /// `UniqueVFilePathBuilder.getUniqueVirtualFilePath(project, file, scope)`: a name used more than once in the scope shows the
    /// folders that differ.
    fn name_of(&mut self, path: &Path) -> String {
        if self.same_names.is_empty() {
            for file in self.all {
                self.same_names.entry(file.file_name().unwrap_or_default()).or_default().push(file);
            }
        }
        let same = self.same_names.get(path.file_name().unwrap_or_default()).into_iter().flatten().copied();
        unique_names::unique_name(MachinePath::new(&self.scope.project), MachinePath::new(path), same.map(|path| MachinePath::new(path)))
    }
}

/// The rows for matches in the order of the text.
pub fn rows_of(doc: &Document, found: Vec<Range<usize>>, kind: MatchRows) -> Vec<MatchRow> {
    snippet::parse(doc);
    let text = |line: usize, matches: &[Range<usize>]| {
        let matches: Vec<_> = matches.iter().map(|range| (range.start, range.end)).collect();
        snippet::extract(doc, line, &matches)
    };
    let lines: Vec<_> = found.iter().map(|range| doc.position_of(range.start).0).collect();
    let mut rows = Vec::new();
    let mut start = 0;
    for same in lines.chunk_by(|a, b| a == b) {
        let (line, matches) = (same[0], &found[start..start + same.len()]);
        start += same.len();
        if kind == MatchRows::PerLine {
            let text = text(line, matches);
            rows.push(MatchRow { line, matches: matches.to_vec(), usage: UsageKind::Unclassified, text, merged_text: None });
            continue;
        }
        for (index, found) in matches.iter().enumerate() {
            let has_merged = kind == MatchRows::Usages && index == 0 && matches.len() > 1;
            // `ChunkExtractor.processTokens` looks no further than the first line.
            let line_end = doc.char_index(line, doc.line_len(line)).max(found.start);
            rows.push(MatchRow {
                line,
                matches: vec![found.clone()],
                usage: match kind {
                    MatchRows::Usages => kind_of(doc, found.start..found.end.min(line_end)),
                    _ => UsageKind::Unclassified,
                },
                text: text(line, std::slice::from_ref(found)),
                merged_text: has_merged.then(|| text(line, matches)),
            });
        }
    }
    rows
}
