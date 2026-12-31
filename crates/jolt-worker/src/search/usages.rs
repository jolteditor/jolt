//! The usages at places that are known.

use std::collections::BTreeMap;
use std::path::PathBuf;

use jolt_lsp::types;
use jolt_protocol::{
    FileMatches, FindUsagesAt, LinePosition, MatchRows, PlaceInFile, SearchScope, SearchedFiles, Updates, UsagesFound, WorkerPath,
};
use jolt_text::unique_names;
use jolt_util::machine_path::MachinePath;

use super::changed_lines::ChangedLines;
use super::scopes::{Listings, Scope};
use super::text::rows_of;
use super::texts::{Texts, hash};
use crate::path_buf;

/// Those at the places that a language server found (`LspReferencesQuery`).
pub fn find(request: FindUsagesAt, listings: &Listings, updates: &Updates<UsagesFound>) {
    let (scope, texts) = (Scope::of(&request.scope), Texts::new(request.texts));
    let is_in_scope = scope.filter(listings);
    let mut outside = 0;
    let mut files: BTreeMap<PathBuf, Vec<PlaceInFile>> = BTreeMap::new();
    for file in request.files {
        let path = path_buf(&file.path);
        if is_in_scope(&path) {
            files.entry(path).or_default().extend(file.places);
        } else {
            outside += file.places.len();
        }
    }
    // What the search in texts does for the names of its files, among the project's.
    let of_project = SearchScope { folder: request.scope.project.clone(), files: SearchedFiles::Project, ..request.scope };
    let mut same = if files.is_empty() { Vec::new() } else { listings.files(&Scope::of(&of_project)).to_vec() };
    same.retain(|path| files.keys().any(|file| file.file_name() == path.file_name()));
    for (path, places) in &files {
        if !updates.are_wanted() {
            return;
        }
        let Some(doc) = texts.load(path) else { continue };
        let mut ranges: Vec<_> = places.iter().filter_map(|place| jolt_lsp::to_range(doc.rope(), range(*place))).collect();
        ranges.sort_by_key(|range| (range.start, range.end));
        ranges.dedup();
        if scope.is_of_changed_lines() {
            let count = ranges.len();
            let changed = ChangedLines::of(path, &doc, &texts.encodings);
            ranges.retain(|range| {
                let line = doc.position_of(range.start).0;
                changed.have(line, line)
            });
            outside += count - ranges.len();
        }
        if ranges.is_empty() {
            continue;
        }
        updates.tell(UsagesFound::File(FileMatches {
            name: unique_names::unique_name(MachinePath::new(&scope.project), MachinePath::new(path), same.iter().map(MachinePath::new)),
            path: WorkerPath::of_this_computer(path),
            hash: hash(&doc),
            count: ranges.len(),
            rows: rows_of(&doc, ranges, MatchRows::Usages),
        }));
    }
    updates.tell(UsagesFound::Outside(outside));
}

fn range(place: PlaceInFile) -> types::Range {
    let position = |position: LinePosition| types::Position::new(position.line, position.character);
    types::Range::new(position(place.start), position(place.end))
}
