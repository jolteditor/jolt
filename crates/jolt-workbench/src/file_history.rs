// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryFilterer.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryModel.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryUtil.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryColorManager.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsStatusMerger.kt
// - plugins/git4idea/backend/src/history/GitLogHistoryHandler.kt
// - plugins/git4idea/backend/src/log/GitLogProvider.kt (getBranchLikeFilterParameters)

//! The history of a file: the commits that changed it, under all the names it had, as git tells them (IntelliJ also keeps an index
//! of its own), with the part of the log's graph that joins them, and what each of them changed.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use jolt_git::{Commit, CommitHash, FileRevision, Repository};
use jolt_vcs_log::{BranchFilter, GraphKind, KnownCommits, PermanentGraph, WholeLog};

use crate::commit_table::{CommitRows, HighlightedRows, RowPaths};
use crate::log_changes::{LogChange, Side};

/// `FileHistoryFilterer.initialCommitCount`: how many commits show before the others are read.
const FIRST_COMMITS: usize = 30;
/// `VcsConfiguration.MAXIMUM_HISTORY_ROWS`, while `LIMIT_HISTORY` is on.
const MAXIMUM_ROWS: usize = 1000;

/// What to read.
#[derive(Clone)]
pub(crate) struct HistoryQuery {
    pub repository: Repository,
    /// From the repository's root.
    pub path: PathBuf,
    /// The commit whose history of the file it is, if not the Branch filter's.
    pub revision: Option<String>,
    /// The Branch filter's values, none for all branches.
    pub branches: Option<Vec<String>>,
    /// The paths shown so far, whose colors stay.
    pub known_paths: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HistoryError {
    /// `UnsupportedHistoryFiltersException`: the filter's text.
    UnsupportedFilter(String),
    Git(String),
}

/// The file in a commit of its history (`CommitFileState`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileState {
    pub path: PathBuf,
    pub is_deleted: bool,
}

/// What the view shows (`VisiblePack` with its `FileHistory`).
#[derive(Default)]
pub(crate) struct History {
    pub rows: CommitRows,
    /// The file in each row's commit.
    pub files: Vec<FileState>,
    /// Whether the rows have the graph's edges (`NO_GRAPH_INFORMATION`, negated).
    pub has_graph: bool,
    pub log: WholeLog,
}

impl HistoryQuery {
    /// What git starts from (`getBranchLikeFilterParameters`): the branches and revisions that the filter takes. It starts with the
    /// history's revision, and can be changed as where IntelliJ has the log's index (`isBranchFilterEnabled`).
    fn starts(&self, log: &WholeLog) -> Result<Vec<String>, HistoryError> {
        let Some(values) = &self.branches else { return Ok(jolt_git::LOG_ALL.map(str::to_owned).to_vec()) };
        let refs = &log.refs.refs;
        let filter = BranchFilter::new(values, &jolt_vcs_log::filters::branch_names(refs));
        if let Some((from, to)) = filter.ranges.first() {
            return Err(HistoryError::UnsupportedFilter(format!("{from}..{to}")));
        }
        let mut starts = Vec::new();
        if filter.has_branches() {
            let of_kind = |kind| refs.iter().filter(move |r| r.kind == kind).map(|r| r.name.as_str());
            let names = of_kind(jolt_git::RefKind::LocalBranch).chain(of_kind(jolt_git::RefKind::RemoteBranch)).chain(["HEAD"]);
            starts.extend(names.filter(|name| filter.matches(name)).map(str::to_owned));
        }
        starts.extend(filter.revisions);
        Ok(starts)
    }

    /// The file's last commits, without the graph (`isFastStart`).
    pub(crate) fn read_first(&self, log: WholeLog) -> Result<History, HistoryError> {
        let absolute = self.repository.root().join(&self.path);
        let revisions = self.repository.recent_file_history(&absolute, &self.starts(&log)?, FIRST_COMMITS);
        Ok(self.without_graph(revisions.map_err(|error| HistoryError::Git(error.0))?, log))
    }

    /// All of its history, as far as it is shown.
    pub(crate) fn read(&self, log: WholeLog) -> Result<History, HistoryError> {
        let git = |error: jolt_git::Error| HistoryError::Git(error.0);
        let absolute = self.repository.root().join(&self.path);
        let revisions = self.repository.full_file_history(&absolute, &self.starts(&log)?, Some(MAXIMUM_ROWS)).map_err(git)?;
        let is_in = |log: &WholeLog| revisions.iter().all(|revision| log.graph.row_of(&revision.commit.hash).is_some());
        let log = if is_in(&log) { log } else { log.read_whole(&self.repository).map_err(git)? };
        // The commits of a revision that no branch reaches are in no graph.
        if !is_in(&log) {
            return Ok(self.without_graph(revisions, log));
        }
        let graph = &log.graph;
        let mut revisions: Vec<(usize, FileRevision)> =
            revisions.into_iter().filter_map(|revision| Some((graph.row_of(&revision.commit.hash)?, revision))).collect();
        revisions.sort_by_key(|(row, _)| *row);
        // git tells the parents in the simplified history, the log the commits' own.
        for (row, FileRevision { commit, .. }) in &mut revisions {
            commit.parents = graph.parents(*row).iter().map(CommitHash::to_string).collect();
        }
        let (shown, revisions): (Vec<usize>, Vec<FileRevision>) = revisions.into_iter().unzip();
        let shown = shown.into_iter().map(|row| row as u32).collect();
        let (commits, files) = split(revisions);
        let mut rows =
            CommitRows::new(graph.visible_rows(Some(shown), GraphKind::Fixed, false), KnownCommits::new(commits), log.refs.clone());
        self.finish(&mut rows, &files);
        Ok(History { rows, files, has_graph: true, log })
    }

    fn without_graph(&self, revisions: Vec<FileRevision>, log: WholeLog) -> History {
        let (commits, files) = split(revisions);
        let graph = Arc::new(PermanentGraph::without_edges(&commits, &log.refs));
        let mut rows = CommitRows::new(graph.visible_rows(None, GraphKind::Fixed, false), KnownCommits::new(commits), log.refs.clone());
        self.finish(&mut rows, &files);
        History { rows, files, has_graph: false, log }
    }

    /// The colors of the paths (`FileHistoryColorManager.update`): those shown before keep their order. A revision's history tells
    /// the commits of the revision rather than those of the current branch, unless it is filtered by revisions.
    fn finish(&self, rows: &mut CommitRows, files: &[FileState]) {
        let branches = self.branches.as_deref();
        rows.highlighted = match &self.revision {
            Some(revision) if !branches.is_some_and(|values| jolt_vcs_log::filters::has_revisions(values, &rows.refs)) => {
                HighlightedRows::Revision(rows.whole.reached_from(rows.whole.row_of(revision)))
            }
            None if jolt_vcs_log::filters::highlights_current_branch(branches, &rows.refs) => HighlightedRows::CurrentBranch,
            _ => HighlightedRows::None,
        };
        let known = if self.known_paths.is_empty() { std::slice::from_ref(&self.path) } else { &self.known_paths };
        let mut paths: Vec<PathBuf> = known.iter().filter(|path| files.iter().any(|file| file.path == **path)).cloned().collect();
        for file in files {
            if !paths.contains(&file.path) {
                paths.push(file.path.clone());
            }
        }
        let indexes: HashMap<&PathBuf, usize> = paths.iter().enumerate().map(|(index, path)| (path, index)).collect();
        let of_rows = files.iter().map(|file| indexes.get(&file.path).copied()).collect();
        rows.paths = RowPaths { of_rows, paths };
    }
}

fn split(revisions: Vec<FileRevision>) -> (Vec<Commit>, Vec<FileState>) {
    let split = |revision: FileRevision| (revision.commit, FileState { path: revision.path, is_deleted: revision.is_deleted });
    revisions.into_iter().map(split).unzip()
}

/// The change that the `selected` rows stand for (`FileHistoryModel.getSelectedChange`): one commit's against those that the graph
/// shows under it, or against the next one without a graph; the first of several against the last.
pub(crate) fn selected_change(rows: &CommitRows, files: &[FileState], has_graph: bool, selected: &[usize]) -> Option<LogChange> {
    let row = *selected.first()?;
    let parents: Vec<usize> = match selected {
        [_] if has_graph => rows.parent_rows(row).collect(),
        [_] => Some(row + 1).filter(|next| *next < rows.len()).into_iter().collect(),
        _ => selected.last().copied().into_iter().collect(),
    };
    let side = |row: usize| {
        let file = files.get(row).filter(|file| !file.is_deleted)?;
        Some(Side { hash: rows.hash(row).to_string(), path: file.path.clone() })
    };
    let after = side(row);
    if parents.is_empty() {
        return after.map(|after| LogChange::new(None, Some(after)));
    }
    let befores: Vec<Option<Side>> =
        parents.iter().map(|parent| side(*parent)).filter(|before| before.is_some() || after.is_some()).collect();
    let first = befores.first()?.clone();
    // `VcsStatusMerger.merge`: the change from the first of several parents, unless they differ in what kind of change it is.
    if let Some(after) = &after {
        let kind = |before: &Option<Side>| before.as_ref().map(|before| (before.path != after.path).then(|| before.path.clone()));
        if befores.iter().any(|before| kind(before) != kind(&first)) {
            let before = Side { hash: rows.hash(parents[0]).to_string(), path: after.path.clone() };
            return Some(LogChange::new(Some(before), Some(after.clone())));
        }
    }
    Some(LogChange::new(first, after))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::hash;
    use jolt_vcs_log::GraphBuilder;

    fn rows(files: &[(&str, bool)], parents: &[&[usize]]) -> (CommitRows, Vec<FileState>) {
        let commits: Vec<Commit> = (0..files.len())
            .map(|row| Commit { hash: hash(row), parents: parents[row].iter().map(|parent| hash(*parent)).collect(), ..Commit::default() })
            .collect();
        let graph = Arc::new(GraphBuilder::of_commits(&commits).finish(&Default::default()));
        let files = files.iter().map(|(path, is_deleted)| FileState { path: path.into(), is_deleted: *is_deleted }).collect();
        (CommitRows::new(graph.visible_rows(None, GraphKind::Fixed, true), KnownCommits::new(commits), Default::default()), files)
    }

    fn told(change: Option<LogChange>) -> Option<(String, String)> {
        let row = |of: &str| (0..10).find(|row| hash(*row) == of).unwrap();
        let side = |side: Option<Side>| side.map(|side| format!("c{} {}", row(&side.hash), side.path.display())).unwrap_or_default();
        change.map(|change| (side(change.before), side(change.after)))
    }

    #[test]
    fn a_rows_change_is_against_those_under_it() {
        let (rows, files) = rows(
            &[("new", false), ("new", true), ("new", false), ("new", false), ("old", false), ("old", false)],
            &[&[1], &[2], &[3, 4], &[5], &[5], &[]],
        );
        let of = |selected: &[usize], has_graph| told(selected_change(&rows, &files, has_graph, selected));
        let change = |before: &str, after: &str| Some((before.to_owned(), after.to_owned()));
        assert_eq!(of(&[], true), None);
        assert_eq!(of(&[0], true), change("", "c0 new"), "the file was deleted before");
        assert_eq!(of(&[1], true), change("c2 new", ""), "deleted there");
        assert_eq!(of(&[2], true), change("c3 new", "c2 new"), "renamed against one parent only");
        assert_eq!(of(&[2], false), change("c3 new", "c2 new"));
        assert_eq!(of(&[3], true), change("c5 old", "c3 new"));
        assert_eq!(of(&[3], false), change("c4 old", "c3 new"), "without a graph against the next row");
        assert_eq!(of(&[5], true), change("", "c5 old"));
        assert_eq!(of(&[5], false), change("", "c5 old"));
        assert_eq!(of(&[0, 2, 4], true), change("c4 old", "c0 new"), "the first against the last");
    }

    /// git leaves out the side of this merge, and tells one parent for it then.
    #[test]
    fn a_simplified_merge_keeps_its_parents() {
        let folder = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let who = ["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
            let output = std::process::Command::new("git").current_dir(folder.path()).args(who).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        let write = |name: &str, text: &str| std::fs::write(folder.path().join(name), text).unwrap();
        git(&["init", "-q", "-b", "main"]);
        write("file", "one\n");
        git(&["add", "file"]);
        git(&["commit", "-q", "-m", "one"]);
        git(&["checkout", "-q", "-b", "side"]);
        git(&["commit", "-q", "--allow-empty", "-m", "aside"]);
        git(&["checkout", "-q", "main"]);
        write("file", "two\n");
        git(&["commit", "-q", "-a", "-m", "two"]);
        git(&["merge", "-q", "--no-ff", "--no-commit", "side"]);
        write("file", "three\n");
        git(&["commit", "-q", "-a", "-m", "merge"]);
        let query = HistoryQuery {
            repository: Repository::discover(&folder.path().join("file")).unwrap(),
            path: "file".into(),
            revision: None,
            branches: None,
            known_paths: Vec::new(),
        };
        let Ok(History { rows, .. }) = query.read(WholeLog::default()) else { panic!("no history") };
        let commits: Vec<_> = (0..rows.len()).map(|row| rows.commit(row)).collect();
        let shown: Vec<_> = commits.iter().map(|commit| (commit.subject.as_str(), commit.parents.len())).collect();
        assert_eq!(shown, [("merge", 2), ("two", 1), ("one", 0)]);
    }
}
