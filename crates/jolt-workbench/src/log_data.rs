// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/VcsLogData.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/ContainingBranchesGetter.kt (GraphTask)
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/PermanentGraphImpl.kt

//! The log of the project's repository (`VcsLogData`), read once for every view that shows commits:
//! the log itself and the histories of files.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{AppContext as _, Context, SharedString};
use jolt_git::{Commit, Repository};

use crate::commit_table::CommitRows;
use crate::log_filters;
use crate::log_graph;
use crate::log_refs::LogRefs;

/// How many commits are read at first.
const FIRST_COMMITS: usize = 1000;

/// The commits read, newest first, and the repository's references.
#[derive(Clone, Default)]
pub(crate) struct WholeLog {
    pub(crate) commits: Rc<Vec<Commit>>,
    pub(crate) refs: Rc<LogRefs>,
}

/// `CollapsedGraph`'s changes to the graph, by commit: the commits collapsing hid, and the dotted
/// edges (upper and lower commit) standing in for them.
#[derive(Default)]
pub(crate) struct Collapsed {
    pub(crate) hidden: HashSet<String>,
    pub(crate) edges: Vec<(String, String)>,
}

impl WholeLog {
    /// Each commit's row.
    pub(crate) fn rows(&self) -> HashMap<&str, usize> {
        self.commits.iter().enumerate().map(|(row, commit)| (commit.hash.as_str(), row)).collect()
    }

    /// Each commit's parents, by row, as far as they are read.
    pub(crate) fn parents(&self, rows: &HashMap<&str, usize>) -> Vec<Vec<usize>> {
        self.commits.iter().map(|commit| commit.parents.iter().filter_map(|parent| rows.get(parent.as_str()).copied()).collect()).collect()
    }

    /// The rows of `commits`, some of the log's in its order, with their graph
    /// (`PermanentGraphImpl.createVisibleGraph`); `collapsed` for a graph whose clicks collapse.
    pub(crate) fn visible_rows(&self, commits: Vec<Commit>, collapsed: Option<&Collapsed>) -> CommitRows {
        let rows: HashMap<&str, usize> = commits.iter().enumerate().map(|(row, commit)| (commit.hash.as_str(), row)).collect();
        // The whole graph's layout and colors (`PermanentGraphInfo`), which the shown rows keep.
        let all_rows = self.rows();
        let all_parents = self.parents(&all_rows);
        let (heads, head_refs) = self.refs.graph_heads(&all_rows);
        let (layout, colors) = log_graph::layout_indexes(&all_parents, &heads, |row| head_refs.get(&row).cloned());
        let shown: Vec<usize> = commits.iter().map(|commit| all_rows.get(commit.hash.as_str()).copied().unwrap_or(0)).collect();
        // A filtered log keeps the edges between shown commits, and joins them through hidden ones
        // with dotted edges (`FilteredController`'s `CollapsedGraph` and `DottedFilterEdgesGenerator`).
        let mut visible = vec![false; self.commits.len()];
        for &row in &shown {
            if let Some(visible) = visible.get_mut(row) {
                *visible = true;
            }
        }
        // What collapsing hid isn't filtered out: its dotted edges are the collapse's own.
        for hash in collapsed.iter().flat_map(|collapsed| &collapsed.hidden) {
            if let Some(&row) = all_rows.get(hash.as_str()) {
                visible[row] = true;
            }
        }
        let shown_row: HashMap<usize, usize> = shown.iter().enumerate().map(|(row, &all)| (all, row)).collect();
        let mut parents: Vec<Vec<(usize, bool)>> = shown
            .iter()
            .map(|&all| {
                let parents = all_parents.get(all).into_iter().flatten();
                parents.filter_map(|parent| shown_row.get(parent).map(|&row| (row, false))).collect()
            })
            .collect();
        // A dotted edge also where a shown one joins the same commits: the `CollapsedGraph`
        // keeps both, side by side.
        for (up, down) in log_graph::dotted_edges(&all_parents, &visible) {
            if let (Some(&up), Some(&down)) = (shown_row.get(&up), shown_row.get(&down)) {
                parents[up].push((down, true));
            }
        }
        // `CollapsedGraph`'s additional edges.
        let collapsed_edges = collapsed.map(|collapsed| collapsed.edges.clone()).unwrap_or_default();
        for (up, down) in &collapsed_edges {
            let row = |hash: &String| all_rows.get(hash.as_str()).and_then(|all| shown_row.get(all)).copied();
            if let (Some(up), Some(down)) = (row(up), row(down)) {
                parents[up].push((down, true));
            }
        }
        let layout: Vec<i32> = shown.iter().map(|&row| layout.get(row).copied().unwrap_or(0)).collect();
        let colors: Vec<i32> = shown.iter().map(|&row| colors.get(row).copied().unwrap_or(log_graph::DEFAULT_COLOR)).collect();
        let graph = log_graph::rows(&parents, &layout, &colors);
        // The commits HEAD reaches, through hidden ones too.
        let head = self.refs.head.as_deref().and_then(|head| all_rows.get(head)).copied();
        let on_current_branch = log_filters::reachable(&all_parents, head)
            .iter()
            .enumerate()
            .filter(|(_, reached)| **reached)
            .filter_map(|(row, _)| rows.get(self.commits[row].hash.as_str()).copied())
            .collect();
        CommitRows {
            lite_graph: log_graph::LiteGraph::new(&parents),
            recommended_width: log_graph::recommended_width(&graph),
            graph,
            graph_parents: parents,
            collapsible: collapsed.is_some(),
            collapsed_edges,
            on_current_branch,
            refs: self.refs.clone(),
            commits,
            ..CommitRows::default()
        }
    }

    /// `ContainingBranchesGetter.GraphTask`: for each of `hashes` the branch references (the head,
    /// local and remote branches) whose commits reach it, in the labels' order.
    pub(crate) fn containing_branches(&self, hashes: &[&str]) -> Vec<Vec<String>> {
        let rows = self.rows();
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); self.commits.len()];
        for (child, parents) in self.parents(&rows).into_iter().enumerate() {
            for parent in parents {
                children[parent].push(child);
            }
        }
        hashes
            .iter()
            .map(|hash| {
                let reached = log_filters::reachable(&children, rows.get(hash).copied());
                let reaches = |hash: &str| rows.get(hash).is_some_and(|&row| reached[row]);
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
                        this.log = WholeLog { commits: Rc::new(commits), refs: Rc::new(refs) };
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
