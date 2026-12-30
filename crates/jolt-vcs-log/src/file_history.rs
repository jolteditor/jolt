// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryFilterer.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryModel.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryUtil.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryColorManager.kt
// - plugins/git4idea/backend/src/history/GitLogHistoryHandler.kt
// - plugins/git4idea/backend/src/log/GitLogProvider.kt (getBranchLikeFilterParameters)

//! The history of a file: the commits that changed it, under all the names it had, as git tells them (IntelliJ also keeps an index
//! of its own), with the part of the log's graph that joins them, and what each of them changed.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use jolt_git::{Commit, CommitHash, FileRevision, RefKind, Repository};

use crate::filters::{self, BranchFilter};
use crate::known_commits::KnownCommits;
use crate::permanent_graph::{GraphKind, PermanentGraph};
use crate::shown_log::{CommitPlace, ShownCommits};
use crate::users::User;
use crate::whole_log::WholeLog;

/// `FileHistoryFilterer.initialCommitCount`: how many commits show before the others are read.
const FIRST_COMMITS: usize = 30;
/// `VcsConfiguration.MAXIMUM_HISTORY_ROWS`, while `LIMIT_HISTORY` is on.
const MAXIMUM_ROWS: usize = 1000;

/// Which history to read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryQuery {
    /// From the repository's root.
    pub path: PathBuf,
    /// The commit whose history of the file it is, if not the Branch filter's.
    pub revision: Option<String>,
    /// The Branch filter's values, none for all branches.
    pub branches: Option<Vec<String>>,
    /// The paths shown so far, whose colors stay.
    pub known_paths: Vec<PathBuf>,
    /// Only the last commits, without the graph (`isFastStart`), which takes less time than all.
    pub is_start: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryError {
    /// `UnsupportedHistoryFiltersException`: the filter's text.
    UnsupportedFilter(String),
    Git(String),
}

/// The file in a commit of its history (`CommitFileState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileInCommit {
    /// Its path, by the place among the history's.
    pub path: usize,
    pub is_deleted: bool,
    /// Whether the history's revision leads to the commit, where that is highlighted.
    pub is_in_revision: bool,
}

/// Which commits have another background.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryHighlight {
    #[default]
    None,
    /// Those that `HEAD` leads to (`CurrentBranchHighlighter`).
    CurrentBranch,
    /// Those that the history's revision leads to (`FileHistoryUi.RevisionHistoryHighlighter`).
    Revision,
}

/// What a table shows of a file's history (`VisiblePack` with its `FileHistory`).
pub struct ShownHistory {
    pub commits: ShownCommits,
    /// The file in each row's commit.
    pub files: Vec<FileInCommit>,
    /// All paths that it had, in the order of their colors (`FileHistoryColorManager`).
    pub paths: Vec<PathBuf>,
    /// Whether the rows have the graph's edges (`NO_GRAPH_INFORMATION`, negated).
    pub has_graph: bool,
    pub highlight: HistoryHighlight,
    log: WholeLog,
}

impl HistoryQuery {
    /// What git starts from (`getBranchLikeFilterParameters`): the branches and revisions that the filter takes. It starts with the
    /// history's revision, and can be changed as where IntelliJ has the log's index (`isBranchFilterEnabled`).
    fn starts(&self, log: &WholeLog) -> Result<Vec<String>, HistoryError> {
        let Some(values) = &self.branches else { return Ok(jolt_git::LOG_ALL.map(str::to_owned).to_vec()) };
        let refs = &log.refs.refs;
        let filter = BranchFilter::new(values, &filters::branch_names(refs));
        if let Some((from, to)) = filter.ranges.first() {
            return Err(HistoryError::UnsupportedFilter(format!("{from}..{to}")));
        }
        let mut starts = Vec::new();
        if filter.has_branches() {
            let of_kind = |kind| refs.iter().filter(move |r| r.kind == kind).map(|r| r.name.as_str());
            let names = of_kind(RefKind::LocalBranch).chain(of_kind(RefKind::RemoteBranch)).chain(["HEAD"]);
            starts.extend(names.filter(|name| filter.matches(name)).map(str::to_owned));
        }
        starts.extend(filter.revisions);
        Ok(starts)
    }

    /// The history in the repository with this `log`, of whose users `mine` are the current one.
    pub fn read(&self, repository: &Repository, log: WholeLog, mine: Arc<HashSet<User>>) -> Result<ShownHistory, HistoryError> {
        let git = |error: jolt_git::Error| HistoryError::Git(error.0);
        let absolute = repository.root().join(&self.path);
        let starts = self.starts(&log)?;
        if self.is_start {
            let revisions = repository.recent_file_history(&absolute, &starts, FIRST_COMMITS).map_err(git)?;
            return Ok(self.without_graph(revisions, log, mine));
        }
        let revisions = repository.full_file_history(&absolute, &starts, Some(MAXIMUM_ROWS)).map_err(git)?;
        let is_in = |log: &WholeLog| revisions.iter().all(|revision| log.graph.row_of(&revision.commit.hash).is_some());
        let log = if is_in(&log) { log } else { log.read_whole(repository).map_err(git)? };
        // The commits of a revision that no branch reaches are in no graph.
        if !is_in(&log) {
            return Ok(self.without_graph(revisions, log, mine));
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
        let (graph, shown) = (graph.clone(), shown.into_iter().map(|row| row as u32).collect());
        Ok(self.shown(graph, Some(shown), revisions, log, mine))
    }

    fn without_graph(&self, revisions: Vec<FileRevision>, log: WholeLog, mine: Arc<HashSet<User>>) -> ShownHistory {
        let commits: Vec<Commit> = revisions.iter().map(|revision| revision.commit.clone()).collect();
        let graph = Arc::new(PermanentGraph::without_edges(&commits, &log.refs));
        self.shown(graph, None, revisions, log, mine)
    }

    /// The `shown` rows of a graph, unless all are, with what each revision did. The paths shown before keep their order
    /// (`FileHistoryColorManager.update`). A revision's history tells the commits of the revision rather than those of the current
    /// branch, unless it is filtered by revisions.
    fn shown(
        &self,
        graph: Arc<PermanentGraph>,
        shown: Option<Vec<u32>>,
        revisions: Vec<FileRevision>,
        log: WholeLog,
        mine: Arc<HashSet<User>>,
    ) -> ShownHistory {
        let has_graph = shown.is_some();
        let branches = self.branches.as_deref();
        let (highlight, reached) = match &self.revision {
            Some(revision) if !branches.is_some_and(|values| filters::has_revisions(values, &log.refs)) => {
                (HistoryHighlight::Revision, graph.reached_from(graph.row_of(revision)))
            }
            None if filters::highlights_current_branch(branches, &log.refs) => (HistoryHighlight::CurrentBranch, Vec::new()),
            _ => (HistoryHighlight::None, Vec::new()),
        };
        let known = if self.known_paths.is_empty() { std::slice::from_ref(&self.path) } else { &self.known_paths };
        let had: HashSet<&PathBuf> = revisions.iter().map(|revision| &revision.path).collect();
        let mut paths: Vec<PathBuf> = known.iter().filter(|path| had.contains(path)).cloned().collect();
        let mut places: HashMap<PathBuf, usize> = paths.iter().cloned().enumerate().map(|(place, path)| (path, place)).collect();
        let (mut commits, mut files) = (Vec::new(), Vec::new());
        for (row, FileRevision { commit, path, is_deleted }) in revisions.into_iter().enumerate() {
            let path = *places.entry(path).or_insert_with_key(|path| {
                paths.push(path.clone());
                paths.len() - 1
            });
            let of_all = shown.as_ref().map_or(row, |shown| shown[row] as usize);
            files.push(FileInCommit { path, is_deleted, is_in_revision: reached.get(of_all).copied().unwrap_or_default() });
            commits.push(commit);
        }
        let visible = graph.visible_rows(shown, GraphKind::Fixed, false);
        ShownHistory { commits: ShownCommits::new(visible, KnownCommits::new(commits), mine), files, paths, has_graph, highlight, log }
    }
}

impl ShownHistory {
    /// Where a commit is, by its hash or the start of one. With `or_before` it is the first one that shows of those that the commit
    /// leads to if it doesn't itself (`findVisibleAncestorRow`).
    pub fn place_of(&self, hash: &str, is_start: bool, or_before: bool) -> CommitPlace {
        self.commits.place_in(&self.log.graph, hash, is_start, or_before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{commit, git, repository};
    use crate::whole_log::{Read, read_recent};

    fn read(repository: &Repository, query: &HistoryQuery) -> ShownHistory {
        let Read { log, .. } = read_recent(repository, None).unwrap();
        let Ok(history) = query.read(repository, log, Arc::default()) else { panic!("no history") };
        history
    }

    fn of(path: &str) -> HistoryQuery {
        HistoryQuery { path: path.into(), ..HistoryQuery::default() }
    }

    /// The subjects of the commits, and how many parents they have.
    fn shown(history: &ShownHistory, repository: &Repository) -> Vec<(String, usize)> {
        let rows = history.commits.rows(0..usize::MAX, repository).unwrap();
        rows.into_iter().map(|row| (row.commit.subject, row.commit.parents)).collect()
    }

    fn told(commits: &[(&str, usize)]) -> Vec<(String, usize)> {
        commits.iter().map(|(subject, parents)| (subject.to_string(), *parents)).collect()
    }

    /// git leaves out the side of this merge, and tells one parent for it then.
    #[test]
    fn a_simplified_merge_keeps_its_parents() {
        let (folder, repository) = repository(&[("file", "one\n")]);
        let git = |args: &[&str]| git(folder.path(), args);
        git(&["checkout", "-q", "-b", "side"]);
        git(&["commit", "-q", "--allow-empty", "-m", "aside"]);
        git(&["checkout", "-q", "main"]);
        commit(folder.path(), &[("file", "two\n")], "two");
        git(&["merge", "-q", "--no-ff", "--no-commit", "side"]);
        commit(folder.path(), &[("file", "three\n")], "merge");
        let history = read(&repository, &of("file"));
        assert_eq!(shown(&history, &repository), told(&[("merge", 2), ("two", 1), ("first", 0)]));
        assert!(history.has_graph);

        // The one aside doesn't show, but what it leads to does.
        let aside = git(&["rev-parse", "side"]);
        assert!(matches!(history.place_of(&aside, false, false), CommitPlace::FilteredOut(_)));
        assert_eq!(history.place_of(&aside[..9], true, true), CommitPlace::Row(2));
        assert_eq!(history.place_of("0123456789", true, true), CommitPlace::Unknown);
        assert_eq!(history.place_of(&git(&["rev-parse", "main~1"]), false, true), CommitPlace::Row(1));
    }

    #[test]
    fn a_renamed_file_has_the_history_of_both_names() {
        let (folder, repository) = repository(&[("old", "one\ntwo\nthree\n")]);
        git(folder.path(), &["mv", "old", "new"]);
        commit(folder.path(), &[], "rename");
        git(folder.path(), &["rm", "-q", "new"]);
        commit(folder.path(), &[], "delete");
        let files = |history: &ShownHistory| history.files.iter().map(|file| (file.path, file.is_deleted)).collect::<Vec<_>>();
        let history = read(&repository, &of("new"));
        assert_eq!((history.paths.clone(), files(&history)), (vec!["new".into(), "old".into()], vec![(0, true), (0, false), (1, false)]));
        // Those shown before keep their order.
        let again = read(&repository, &HistoryQuery { known_paths: vec!["gone".into(), "old".into(), "new".into()], ..of("new") });
        assert_eq!((again.paths.clone(), files(&again)), (vec!["old".into(), "new".into()], vec![(1, true), (1, false), (0, false)]));
        let start = read(&repository, &HistoryQuery { is_start: true, ..of("new") });
        assert_eq!((start.has_graph, start.files.len()), (false, 2), "without the other name");
    }

    #[test]
    fn a_revision_tells_its_commits() {
        let (folder, repository) = repository(&[("file", "one\n")]);
        commit(folder.path(), &[("file", "two\n")], "two");
        let first = git(folder.path(), &["rev-parse", "main~1"]);
        let query = HistoryQuery { revision: Some(first.clone()), ..of("file") };
        let history = read(&repository, &query);
        let marks: Vec<bool> = history.files.iter().map(|file| file.is_in_revision).collect();
        assert_eq!((history.highlight, marks), (HistoryHighlight::Revision, vec![false, true]));
        // Filtered by a revision there is nothing to tell apart.
        let history = read(&repository, &HistoryQuery { branches: Some(vec![first]), ..query });
        assert_eq!((history.highlight, history.files.len()), (HistoryHighlight::None, 1));
        let range = HistoryQuery { branches: Some(vec!["main~1..main".into()]), ..of("file") };
        let Read { log, .. } = read_recent(&repository, None).unwrap();
        let error = range.read(&repository, log, Arc::default()).err();
        assert_eq!(error, Some(HistoryError::UnsupportedFilter("main~1..main".into())));
    }
}
