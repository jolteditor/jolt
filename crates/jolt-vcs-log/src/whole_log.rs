// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/VcsLogData.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/VcsLogRefresherImpl.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/MiniDetailsGetter.kt
// - plugins/git4idea/backend/src/rebase/log/GitCommitEditingActionBase.kt (checkHeadLinearHistory)

//! Reading a repository's log: its last commits with their messages at first, then the graph of all.

use std::collections::HashSet;
use std::sync::Arc;

use jolt_git::{Commit, CommitHash, Progress, Repository};

use crate::known_commits::KnownCommits;
use crate::permanent_graph::{GraphBuilder, PermanentGraph};
use crate::refs::LogRefs;
use crate::users::{User, UserResolver};

/// How many commits are read at first (`VcsLogImpl`'s `recentCommitsCount`), and how many more where these don't lead to those
/// known (`VcsLogRefresherImpl.loadRecentData`).
const RECENT_COMMITS: usize = 1000;
const MORE_RECENT: usize = 5;

/// The commits, the newest first, and the repository's references (`DataPack`).
#[derive(Clone, Default)]
pub struct WholeLog {
    pub graph: Arc<PermanentGraph>,
    pub refs: Arc<LogRefs>,
    pub known: KnownCommits,
    /// Whether the graph has all commits, and not only the last ones.
    pub is_complete: bool,
}

impl WholeLog {
    /// Whether the messages of all commits that the graph has are in memory.
    pub fn has_all_messages(&self) -> bool {
        self.known.top_len() == self.graph.len()
    }

    /// For each of `hashes` the branches with that commit, in the labels' order.
    pub fn containing_branches(&self, hashes: &[&str]) -> Vec<Vec<String>> {
        self.graph.containing_branches(hashes, &self.refs)
    }

    /// Whether the branch that is checked out has these commits one after the other (`checkHeadLinearHistory`): down from its last
    /// one there is neither a merge nor the first commit before all of them are found. It has none of them while the log isn't read.
    pub fn why_not_linear(&self, hashes: &[CommitHash]) -> Option<NotLinear> {
        let graph = &self.graph;
        let mut wanted: HashSet<Option<usize>> = hashes.iter().map(|hash| graph.find(hash)).collect();
        let mut at = self.refs.head.as_deref().and_then(|head| graph.row_of(head));
        while let Some(row) = at.filter(|_| !wanted.is_empty()) {
            let parents = graph.parents(row);
            let [parent] = parents.as_slice() else {
                return Some(NotLinear::RootOrMerge { hash: graph.hash(row), parents: parents.len() });
            };
            wanted.remove(&Some(row));
            at = graph.find(parent);
        }
        hashes.iter().find(|hash| wanted.contains(&graph.find(hash))).copied().map(NotLinear::NotInHead)
    }

    /// The authors of all commits and those who committed the known ones (`VcsLogData.getAllUsers`).
    pub fn users(&self) -> HashSet<User> {
        self.graph.users().iter().cloned().chain(self.known.committers()).collect()
    }

    /// The same log with all commits, read again.
    pub fn read_whole(&self, repository: &Repository) -> jolt_git::Result<Self> {
        let refs = read_refs(repository)?;
        let mut builder = GraphBuilder::default();
        repository.read_all_commits(&Progress::default(), |commit| builder.push(commit))?;
        Ok(Self { graph: Arc::new(builder.finish(&refs)), refs: Arc::new(refs), known: self.known.clone(), is_complete: true })
    }
}

/// Why commits can't be changed together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotLinear {
    /// This one is before them: a merge, or the first commit.
    RootOrMerge { hash: CommitHash, parents: usize },
    /// The branch that is checked out doesn't have this one.
    NotInHead(CommitHash),
}

/// What a refresh found.
pub struct Read {
    pub log: WholeLog,
    /// The last commits.
    pub recent: Vec<Commit>,
    pub users: Users,
}

#[derive(Default, PartialEq)]
pub struct Users {
    /// The current user (`VcsLogUserResolver.resolveCurrentUser`): name and email.
    pub me: Option<(String, String)>,
    /// Only the current user authored and committed here (`VcsLogData.isSingleUser`), so the log
    /// doesn't bolden their commits.
    pub are_all_me: bool,
    /// The users the current user resolves to among the log's (`VcsLogUserResolver.resolveCurrentUser`).
    pub mine: HashSet<User>,
}

fn read_refs(repository: &Repository) -> jolt_git::Result<LogRefs> {
    Ok(LogRefs {
        refs: repository.refs()?,
        remotes: repository.remotes()?,
        head: repository.head(),
        current_branch: repository.current_branch(),
        rebased_branch: repository.rebased_branch(),
    })
}

/// Reads the last commits and joins them to those `known`, a complete log. The one it gives isn't complete where that can't be
/// done, or none is known.
pub fn read_recent(repository: &Repository, known: Option<&WholeLog>) -> jolt_git::Result<Read> {
    let mut count = RECENT_COMMITS;
    loop {
        let refs = read_refs(repository)?;
        let recent = repository.recent_commits(count)?;
        let has_changed = |known: &WholeLog| {
            let is_new = |commit: &Commit| known.graph.row_of(&commit.hash).is_none();
            *known.refs != refs || recent.commits.iter().any(is_new)
        };
        let graph = match known {
            Some(known) if !has_changed(known) => Some(known.graph.clone()),
            _ if recent.are_all => Some(Arc::new(GraphBuilder::of_commits(&recent.commits).finish(&refs))),
            Some(known) => known.graph.joined_with(&recent.commits, &refs, &known.refs).map(Arc::new),
            None => None,
        };
        if graph.is_none() && known.is_some() && count == RECENT_COMMITS {
            count *= MORE_RECENT;
            continue;
        }
        let is_complete = graph.is_some();
        let graph = graph.unwrap_or_else(|| Arc::new(GraphBuilder::of_commits(&recent.commits).finish(&refs)));
        let log = WholeLog { graph, refs: Arc::new(refs), known: KnownCommits::default(), is_complete };
        let users = Users::of(&log, &recent.commits, repository.user_name().zip(repository.user_email()));
        return Ok(Read { log, recent: recent.commits, users });
    }
}

/// Reads all commits; none once `progress` is cancelled.
pub fn read_all(repository: &Repository, progress: &Progress) -> jolt_git::Result<Option<Read>> {
    loop {
        let refs = read_refs(repository)?;
        let mut builder = GraphBuilder::default();
        if !repository.read_all_commits(progress, |commit| builder.push(commit))? {
            return Ok(None);
        }
        let log =
            WholeLog { graph: Arc::new(builder.finish(&refs)), refs: Arc::new(refs), known: KnownCommits::default(), is_complete: true };
        // It may have changed since.
        let read = read_recent(repository, Some(&log))?;
        if read.log.is_complete {
            return Ok(Some(read));
        }
    }
}

impl Users {
    fn of(log: &WholeLog, recent: &[Commit], me: Option<(String, String)>) -> Self {
        let current = me.as_ref().map(|(name, email)| User::new(name, email));
        let mut users: HashSet<User> = log.graph.users().iter().cloned().collect();
        users.extend(recent.iter().map(|commit| User::new(&commit.committer, &commit.committer_email)));
        let are_all_me = current.as_ref().is_some_and(|me| users.iter().all(|user| user == me));
        Self { mine: UserResolver::new(&users, current).current_users(), are_all_me, me }
    }
}
