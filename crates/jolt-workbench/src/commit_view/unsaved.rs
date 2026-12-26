// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/status/GitChangeProvider.java
// - plugins/git4idea/backend/src/index/GitStageTracker.kt

//! The changes that are only in memory yet: git doesn't know of a document's unsaved text, but the trees show its file as
//! changed.

use std::path::{Path, PathBuf};

use gpui::App;
use jolt_git::{Change, FileStatus, Repository, Status, StatusRecord};

use crate::editor_area::EditorArea;

/// The files whose documents have unsaved changes: the ones on disk and the ones in git's index.
#[derive(Default)]
pub(super) struct Unsaved {
    files: Vec<PathBuf>,
    staged: Vec<PathBuf>,
}

impl Unsaved {
    pub fn of(editors: &EditorArea, _: &App) -> Self {
        Self { files: editors.unsaved_paths(), staged: editors.unsaved_staged_paths() }
    }

    /// `GitChangeProvider.NonChangedHolder.feedBuilder`: files that git finds unchanged.
    pub fn add_to_status(&self, status: &mut Status, repository: &Repository) {
        add_to_status(&self.files, status, repository.root(), |path| repository.is_tracked(path));
    }

    /// `GitStageTracker.doUpdateState`.
    pub fn add_to_records(&self, records: &mut Vec<StatusRecord>, repository: &Repository) {
        add_to_records(&self.files, &self.staged, records, repository.root(), |path| repository.is_tracked(path));
    }
}

fn add_to_status(files: &[PathBuf], status: &mut Status, root: &Path, is_tracked: impl Fn(&Path) -> bool) {
    for file in files {
        let Ok(path) = file.strip_prefix(root) else { continue };
        let is_known = status.changes.iter().any(|change| change.path == path || change.old_path.as_deref() == Some(path));
        if is_known || status.unversioned.iter().any(|other| other == path) || !is_tracked(file) {
            continue;
        }
        status.changes.push(Change { path: path.to_path_buf(), status: FileStatus::Modified, old_path: None });
    }
}

fn add_to_records(files: &[PathBuf], staged: &[PathBuf], records: &mut Vec<StatusRecord>, root: &Path, is_tracked: impl Fn(&Path) -> bool) {
    let documents = files.iter().map(|file| (file, false)).chain(staged.iter().map(|file| (file, true)));
    for (file, in_index) in documents {
        let Ok(path) = file.strip_prefix(root) else { continue };
        let at = match records.iter().position(|record| record.path == path) {
            Some(at) if !records[at].is_tracked() => continue,
            Some(at) => at,
            None if !is_tracked(file) => continue,
            None => {
                records.push(StatusRecord { index: ' ', work_tree: ' ', path: path.to_path_buf(), orig_path: None });
                records.len() - 1
            }
        };
        let record = &mut records[at];
        if in_index && record.staged_status().is_none() {
            record.index = 'M';
        } else if !in_index && record.unstaged_status().is_none() {
            record.work_tree = 'M';
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(|name| Path::new("/p").join(name)).collect()
    }

    #[test]
    fn unsaved_files_are_changes() {
        let change = |path: &str, status| Change { path: path.into(), status, old_path: None };
        let mut status = Status { changes: vec![change("added", FileStatus::Added)], unversioned: vec!["new".into()], ignored: Vec::new() };
        let mut files = paths(&["added", "new", "typed", "ignored"]);
        files.push("/other/file".into());
        add_to_status(&files, &mut status, Path::new("/p"), |path| !path.ends_with("ignored"));
        assert_eq!(status.changes, [change("added", FileStatus::Added), change("typed", FileStatus::Modified)]);
    }

    #[test]
    fn unsaved_texts_change_their_side_of_the_record() {
        let record = |index, work_tree, path: &str| StatusRecord { index, work_tree, path: path.into(), orig_path: None };
        let mut records =
            vec![record('M', ' ', "staged"), record(' ', 'M', "unstaged"), record('?', '?', "new"), record('A', ' ', "added")];
        let files = paths(&["staged", "unstaged", "new", "typed", "ignored"]);
        let staged = paths(&["staged", "unstaged", "added", "both"]);
        add_to_records(&files, &staged, &mut records, Path::new("/p"), |path| !path.ends_with("ignored"));
        let expected = [
            record('M', 'M', "staged"),
            record('M', 'M', "unstaged"),
            record('?', '?', "new"),
            record('A', ' ', "added"),
            record(' ', 'M', "typed"),
            record('M', ' ', "both"),
        ];
        assert_eq!(records, expected);
    }
}
