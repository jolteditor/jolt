//! What Jolt asks about the log of a repository: `proto/git_log.proto`.

use std::ops::Range;

use jolt_vcs_log::graph::GraphElement;
use jolt_vcs_log::{CommitCount, KeptRows, LogQuery, LogRefs, LogRow, Person};

use crate::WorkerPath;

/// Watches the log of the project's repository, which is read for the first one that does. `None` without a repository, or in a
/// project that isn't trusted: there is nothing to watch then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchGitLog {
    pub folder: WorkerPath,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitLogState {
    /// How often this changed.
    pub number: u64,
    /// How often the log was read. A higher one has other commits or references.
    pub reading: u64,
    /// Whether it is being read again.
    pub is_loading: bool,
    /// Why it couldn't be read.
    pub error: Option<String>,
    /// `None` if they are as they were told before.
    pub refs: Option<LogRefs>,
    /// The user that git commits as.
    pub me: Option<Person>,
    /// Whether that user made all commits.
    pub are_all_mine: bool,
}

/// Has the log read again, as something may have changed. The answer is the number of the state that the log is in then: read, or
/// still being read if it was before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefreshGitLog {
    pub folder: WorkerPath,
}

/// Makes a view of the log. `None` as for [`WatchGitLog`].
#[derive(Clone, Debug, PartialEq)]
pub struct ShowGitLog {
    pub folder: WorkerPath,
    pub query: LogQuery,
    pub wanted: GitLogRowsWanted,
}

/// Which rows come with a view.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitLogRowsWanted {
    /// From the first one on: at least so many, and up to so many if the worker has most of their commits in memory.
    pub least: usize,
    pub most: usize,
    /// Rows of the view before, to tell where they are now.
    pub kept: Option<GitLogKept>,
    /// So many rows before and after the last of the others in `kept`, if that still shows.
    pub around: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitLogKept {
    pub view: u64,
    pub rows: KeptRows,
}

/// What a table shows of the log. It doesn't change: other filters, a click on the graph or new commits make another one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GitLogView {
    pub number: u64,
    /// The reading of the log that it is of.
    pub reading: u64,
    /// How many rows it has.
    pub rows: usize,
    /// How wide the graph usually is, in edges side by side.
    pub graph_width: usize,
    /// Whether a click on the graph collapses it.
    pub is_collapsible: bool,
    /// Whether git looked for few commits only, and for how many.
    pub can_request_more: bool,
    pub stage: CommitCount,
    /// Why git couldn't tell which commits the filters let through.
    pub error: Option<String>,
    pub first: Vec<GitLogRows>,
    /// The rows that were to be followed, in the same order.
    pub kept: Option<KeptRows>,
}

/// Some rows of a view. `None` if the worker doesn't have the view any more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitLogRows {
    pub view: u64,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GitLogRows {
    /// The first one's place in the view.
    pub start: usize,
    pub rows: Vec<LogRow>,
}

/// Makes a view of the same commits that shows them in another way.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeGitLogView {
    pub view: u64,
    pub change: GitLogViewChange,
    pub wanted: GitLogRowsWanted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitLogViewChange {
    /// What a click there does: it collapses commits or expands them.
    Clicked(GraphElement),
    /// Collapses everything that can be, or expands it.
    CollapseAll(bool),
    /// Whether long edges show whole. What is collapsed stays so.
    LongEdges(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChangedGitLogView {
    View(GitLogView),
    /// The click does nothing there, or the view is like that already.
    Unchanged,
    /// The worker doesn't have the view any more.
    Gone,
}

/// The rows whose part of the graph a click on an element would collapse or expand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindGitLogFragment {
    pub view: u64,
    pub element: GraphElement,
}

/// Where a view has a commit. `None` if the worker doesn't have the view any more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindGitLogCommit {
    pub view: u64,
    /// Hexadecimal digits.
    pub hash: String,
    /// Whether the hash only starts so. A commit that shows is taken before others.
    pub is_start: bool,
    /// Whether another one will do if it doesn't show: the first one that does of those that it leads to.
    pub or_before: bool,
}

/// The commits of some rows, in the order of the ranges. `None` if the worker doesn't have the view any more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitLogHashes {
    pub view: u64,
    pub rows: Vec<Range<usize>>,
}

/// Where rows of the view `before` are in another one. `None` if the worker doesn't have them any more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FollowGitLogRows {
    pub before: u64,
    pub view: u64,
    pub rows: KeptRows,
}

/// The names of the people that the log can be filtered by, sorted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitLogUsers {
    pub folder: WorkerPath,
}
