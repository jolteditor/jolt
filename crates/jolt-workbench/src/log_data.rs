// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/VcsLogData.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/ContainingBranchesGetter.kt (GraphTask)
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/PermanentGraphImpl.kt

//! The log of the project's repository (`VcsLogData`), read once for every view that shows commits:
//! the log itself and the histories of files.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{AppContext as _, Context, SharedString};
use jolt_git::{Commit, Repository};

use crate::commit_table::CommitRows;
use crate::log_filters;
use crate::log_graph::{self, EdgeKind, EdgesDown};
use crate::log_refs::LogRefs;

/// How many commits are read at first.
const FIRST_COMMITS: usize = 1000;

/// The commits read, newest first, and the repository's references.
#[derive(Clone, Default)]
pub(crate) struct WholeLog {
    pub(crate) commits: Arc<Vec<Commit>>,
    pub(crate) refs: Arc<LogRefs>,
    /// All commits' hashes and parents as git tells them, for a view that needs more than the commits read.
    graph: Option<Arc<str>>,
}

/// `CollapsedGraph`'s changes to the graph, by commit: the commits collapsing hid, and the dotted
/// edges (upper and lower commit) standing in for them.
#[derive(Default)]
pub(crate) struct Collapsed {
    pub(crate) hidden: HashSet<String>,
    pub(crate) edges: Vec<(String, String)>,
}

/// All commits with the edges between them (`PermanentGraph`), newest first.
pub(crate) struct PermanentGraph<'a> {
    hashes: Vec<&'a str>,
    /// Each commit's row.
    pub(crate) rows: HashMap<&'a str, usize>,
    /// Each commit's parents, by row, as far as they are among these commits.
    pub(crate) parents: Vec<Vec<usize>>,
    /// Which of each commit's parents aren't, with their hashes.
    not_read: Vec<Vec<(usize, &'a str)>>,
}

impl<'a> PermanentGraph<'a> {
    fn new<P: Iterator<Item = &'a str>>(commits: impl Iterator<Item = (&'a str, P)>) -> Self {
        let (hashes, parents): (Vec<&str>, Vec<P>) = commits.unzip();
        let rows: HashMap<&str, usize> = hashes.iter().enumerate().map(|(row, hash)| (*hash, row)).collect();
        let in_rows = |parents: P| {
            let (mut read, mut not_read) = (Vec::new(), Vec::new());
            for (index, parent) in parents.enumerate() {
                match rows.get(parent) {
                    Some(&row) => read.push(row),
                    None => not_read.push((index, parent)),
                }
            }
            (read, not_read)
        };
        let (parents, not_read) = parents.into_iter().map(in_rows).unzip();
        Self { hashes, rows, parents, not_read }
    }

    /// The commits alone, as if none was another's parent.
    pub(crate) fn without_edges(commits: &'a [Commit]) -> Self {
        Self::new(commits.iter().map(|commit| (commit.hash.as_str(), std::iter::empty())))
    }

    fn of_commits(commits: &'a [Commit]) -> Self {
        Self::new(commits.iter().map(|commit| (commit.hash.as_str(), commit.parents.iter().map(String::as_str))))
    }

    /// The one git tells (`Repository::commit_graph`).
    fn parse(text: &'a str) -> Self {
        Self::new(text.lines().filter_map(|line| {
            let mut hashes = line.split_ascii_whitespace();
            Some((hashes.next()?, hashes))
        }))
    }

    /// The hashes of all parents of the commit in `row`.
    pub(crate) fn parent_hashes(&self, row: usize) -> Vec<String> {
        let mut hashes: Vec<String> = self.parents[row].iter().map(|&parent| self.hashes[parent].to_owned()).collect();
        for &(index, hash) in &self.not_read[row] {
            hashes.insert(index, hash.to_owned());
        }
        hashes
    }

    /// The commits that `hash` reaches, itself included, by row (`getContainedInBranchCondition`).
    pub(crate) fn reached_from(&self, hash: &str) -> Vec<bool> {
        log_filters::reachable(&self.parents, self.rows.get(hash).copied())
    }

    /// The rows of `commits`, some of these in their order, with their graph (`createVisibleGraph`); `collapsed` for a graph
    /// whose clicks collapse, and long edges whole or only at their ends (`ActionController.setLongEdgesHidden`).
    pub(crate) fn visible_rows(
        &self,
        commits: Vec<Commit>,
        refs: &Arc<LogRefs>,
        collapsed: Option<&Collapsed>,
        show_long_edges: bool,
    ) -> CommitRows {
        let rows: HashMap<&str, usize> = commits.iter().enumerate().map(|(row, commit)| (commit.hash.as_str(), row)).collect();
        // The whole graph's layout and colors (`PermanentGraphInfo`), which the shown rows keep.
        let (heads, head_refs) = refs.graph_heads(&self.rows);
        let (layout, colors) = log_graph::layout_indexes(&self.parents, &heads, |row| head_refs.get(&row).cloned());
        let shown: Vec<usize> = commits.iter().map(|commit| self.rows.get(commit.hash.as_str()).copied().unwrap_or(usize::MAX)).collect();
        // A filtered log keeps the edges between shown commits, and joins them through hidden ones
        // with dotted edges (`FilteredController`'s `CollapsedGraph` and `DottedFilterEdgesGenerator`).
        let mut visible = vec![false; self.hashes.len()];
        for &row in &shown {
            if let Some(visible) = visible.get_mut(row) {
                *visible = true;
            }
        }
        // What collapsing hid isn't filtered out: its dotted edges are the collapse's own.
        for hash in collapsed.iter().flat_map(|collapsed| &collapsed.hidden) {
            if let Some(&row) = self.rows.get(hash.as_str()) {
                visible[row] = true;
            }
        }
        let shown_row: HashMap<usize, usize> = shown.iter().enumerate().map(|(row, &all)| (all, row)).collect();
        let mut parents: EdgesDown = shown
            .iter()
            .map(|&all| {
                let parents = self.parents.get(all).into_iter().flatten();
                let not_read = self.not_read.get(all).into_iter().flatten();
                parents
                    .filter_map(|parent| shown_row.get(parent).map(|&row| (row, EdgeKind::Usual)))
                    .chain(not_read.map(|&(parent, _)| (parent, EdgeKind::NotRead)))
                    .collect()
            })
            .collect();
        // A dotted edge also where a shown one joins the same commits: the `CollapsedGraph`
        // keeps both, side by side.
        for (up, down) in log_graph::dotted_edges(&self.parents, &visible) {
            if let (Some(&up), Some(&down)) = (shown_row.get(&up), shown_row.get(&down)) {
                parents[up].push((down, EdgeKind::Dotted));
            }
        }
        // `CollapsedGraph`'s additional edges.
        let collapsed_edges = collapsed.map(|collapsed| collapsed.edges.clone()).unwrap_or_default();
        for (up, down) in &collapsed_edges {
            let row = |hash: &String| self.rows.get(hash.as_str()).and_then(|all| shown_row.get(all)).copied();
            if let (Some(up), Some(down)) = (row(up), row(down)) {
                parents[up].push((down, EdgeKind::Dotted));
            }
        }
        let layout: Vec<i32> = shown.iter().map(|&row| layout.get(row).copied().unwrap_or(0)).collect();
        let colors: Vec<i32> = shown.iter().map(|&row| colors.get(row).copied().unwrap_or(log_graph::DEFAULT_COLOR)).collect();
        let graph = log_graph::rows(&parents, &layout, &colors, show_long_edges);
        let on_current_branch = refs.head.as_deref().map(|head| self.rows_reached_from(head, &rows)).unwrap_or_default();
        CommitRows {
            lite_graph: log_graph::LiteGraph::new(&parents),
            recommended_width: log_graph::recommended_width(&parents, show_long_edges),
            graph,
            graph_parents: parents,
            collapsible: collapsed.is_some(),
            collapsed_edges,
            on_current_branch,
            refs: refs.clone(),
            commits,
            ..CommitRows::default()
        }
    }

    /// The `shown` rows that `hash` reaches, through hidden ones too.
    pub(crate) fn rows_reached_from(&self, hash: &str, shown: &HashMap<&str, usize>) -> HashSet<usize> {
        let reached = self.reached_from(hash);
        self.hashes.iter().zip(reached).filter(|(_, reached)| *reached).filter_map(|(hash, _)| shown.get(hash).copied()).collect()
    }
}

impl WholeLog {
    /// The same with the graph of all commits, of which `graph` is what `Repository::commit_graph` tells.
    pub(crate) fn with_all_commits(self, graph: String) -> Self {
        Self { graph: Some(graph.into()), ..self }
    }

    pub(crate) fn graph(&self) -> PermanentGraph<'_> {
        match &self.graph {
            Some(graph) => PermanentGraph::parse(graph),
            None => PermanentGraph::of_commits(&self.commits),
        }
    }

    /// `ContainingBranchesGetter.GraphTask`: for each of `hashes` the branch references (the head,
    /// local and remote branches) whose commits reach it, in the labels' order.
    pub(crate) fn containing_branches(&self, hashes: &[&str]) -> Vec<Vec<String>> {
        let graph = self.graph();
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); graph.hashes.len()];
        for (child, parents) in graph.parents.iter().enumerate() {
            for parent in parents {
                children[*parent].push(child);
            }
        }
        hashes
            .iter()
            .map(|hash| {
                let reached = log_filters::reachable(&children, graph.rows.get(hash).copied());
                let reaches = |hash: &str| graph.rows.get(hash).is_some_and(|&row| reached[row]);
                self.refs.branches_where(reaches).into_iter().map(|branch| branch.name).collect()
            })
            .collect()
    }
}

pub(crate) enum LogDataEvent {
    /// The log starts being read again.
    Reading,
    /// It has been read, or reading it failed (`LogData::error`).
    Read,
}

pub(crate) struct LogData {
    project_root: PathBuf,
    repository: Option<Repository>,
    commit_limit: usize,
    log: WholeLog,
    /// The current user (`VcsLogUserResolver.resolveCurrentUser`): name and email.
    me: Option<(String, String)>,
    /// Only the current user authored and committed here (`VcsLogData.isSingleUser`), so the log
    /// doesn't bolden their commits.
    single_user: bool,
    /// The users the current user resolves to among the log's (`VcsLogUserResolver.resolveCurrentUser`).
    my_users: HashSet<log_filters::User>,
    /// Whether the log is being read (`VcsLogProgress`'s keys showing).
    loading: bool,
    error: Option<SharedString>,
}

impl gpui::EventEmitter<LogDataEvent> for LogData {}

impl LogData {
    pub(crate) fn new(project_root: PathBuf) -> Self {
        Self {
            repository: Repository::discover(&project_root),
            project_root,
            commit_limit: FIRST_COMMITS,
            log: WholeLog::default(),
            me: None,
            single_user: false,
            my_users: HashSet::new(),
            loading: false,
            error: None,
        }
    }

    pub(crate) fn repository(&self) -> Option<&Repository> {
        self.repository.as_ref()
    }

    pub(crate) fn log(&self) -> &WholeLog {
        &self.log
    }

    pub(crate) fn me(&self) -> Option<&(String, String)> {
        self.me.as_ref()
    }

    pub(crate) fn loading(&self) -> bool {
        self.loading
    }

    pub(crate) fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// The users whose commits show in bold (`MyCommitsHighlighter`): the current one, unless all
    /// commits are theirs.
    pub(crate) fn bold_users(&self) -> HashSet<log_filters::User> {
        if self.single_user { HashSet::new() } else { self.my_users.clone() }
    }

    /// Reads the log again, off the main thread.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        // There is one once the project is trusted, or `git init` made it.
        self.repository = self.repository.take().or_else(|| Repository::discover(&self.project_root));
        let Some(repository) = self.repository.clone() else { return };
        self.loading = true;
        cx.emit(LogDataEvent::Reading);
        let limit = self.commit_limit;
        let task = cx.background_spawn(async move {
            let commits = repository.log(limit)?;
            let refs = LogRefs {
                refs: repository.refs()?,
                remotes: repository.remotes()?,
                head: repository.head(),
                current_branch: repository.current_branch(),
                rebased_branch: repository.rebased_branch(),
            };
            Ok::<_, jolt_git::Error>((commits, refs, repository.user_name().zip(repository.user_email())))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((commits, refs, me)) => {
                        this.single_user = me.as_ref().is_some_and(|(name, email)| {
                            let is_me = |n: &str, e: &str| n == name && e.eq_ignore_ascii_case(email);
                            commits.iter().all(|c| is_me(&c.author, &c.author_email) && is_me(&c.committer, &c.committer_email))
                        });
                        let current = me.as_ref().map(|(name, email)| log_filters::User::new(name, email));
                        this.my_users = log_filters::UserResolver::new(&log_filters::all_users(&commits), current).current_users();
                        this.me = me;
                        this.log = WholeLog { commits: Arc::new(commits), refs: Arc::new(refs), graph: None };
                        this.error = None;
                    }
                    Err(error) => this.error = Some(error.to_string().into()),
                }
                cx.emit(LogDataEvent::Read);
            })
            .ok();
        })
        .detach();
    }

    /// Reads more commits if there may be older ones; whether it does.
    pub(crate) fn read_more(&mut self, cx: &mut Context<Self>) -> bool {
        if self.log.commits.len() < self.commit_limit {
            return false;
        }
        self.commit_limit *= 10;
        self.refresh(cx);
        true
    }
}
