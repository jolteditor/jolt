// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/PermanentGraphImpl.kt
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/permanent/PermanentCommitsInfoImpl.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/VcsLogJoiner.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/ContainingBranchesGetter.kt (GraphTask)

//! All commits of the log with the edges between them, in as little room as a log of a million commits needs.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use jolt_git::{Commit, CommitHash, TimedCommit};

use crate::commit_table::CommitRows;
use crate::known_commits::KnownCommits;
use crate::log_filters::User;
use crate::log_graph::{self, EdgeKind, Edges, ShownGraph};
use crate::log_refs::LogRefs;

/// `CollapsedGraph`'s changes to the graph: the commits collapsing hid, and the dotted
/// edges (upper and lower commit) standing in for them.
#[derive(Default)]
pub(crate) struct Collapsed {
    pub(crate) hidden: HashSet<CommitHash>,
    pub(crate) edges: Vec<(CommitHash, CommitHash)>,
}

/// Finds a commit's row by its hash.
#[derive(Default)]
struct HashIndex {
    /// Rows, each where its hash leads to or in the next free place after; a power of two of them.
    slots: Vec<u32>,
}

impl HashIndex {
    const FREE: u32 = u32::MAX;

    fn new(hashes: &[CommitHash]) -> Self {
        let mut this = Self { slots: vec![Self::FREE; (hashes.len() * 2).next_power_of_two()] };
        for (row, hash) in hashes.iter().enumerate() {
            if let Err(slot) = this.find(hash, hashes) {
                this.slots[slot] = row as u32;
            }
        }
        this
    }

    /// A hash's row, or the free place for it.
    fn find(&self, hash: &CommitHash, hashes: &[CommitHash]) -> Result<usize, usize> {
        let bytes = hash.as_bytes();
        // Hashes are as good as random.
        let number = bytes[bytes.len().saturating_sub(8)..].iter().fold(0, |number: u64, byte| number << 8 | u64::from(*byte));
        let last = self.slots.len() - 1;
        let mut slot = number as usize & last;
        loop {
            match self.slots[slot] {
                Self::FREE => return Err(slot),
                row if hashes[row as usize] == *hash => return Ok(row as usize),
                _ => slot = (slot + 1) & last,
            }
        }
    }
}

/// Collects commits, each before its parents, to make a graph of them.
#[derive(Default)]
pub(crate) struct GraphBuilder {
    hashes: Vec<CommitHash>,
    /// The parents of all, and where those of each commit end.
    parents: Vec<CommitHash>,
    ends: Vec<u32>,
    times: Vec<i64>,
    authors: Vec<u32>,
    users: Vec<User>,
    /// The users by the name and email that git tells.
    known_users: HashMap<String, u32>,
    key: String,
}

impl GraphBuilder {
    pub(crate) fn push(&mut self, commit: TimedCommit) {
        self.hashes.push(commit.hash);
        self.parents.extend(commit.parents);
        self.ends.push(self.parents.len() as u32);
        self.times.push(commit.time);
        self.key.clear();
        self.key.extend([commit.author, "\u{1F}", commit.author_email]);
        let author = match self.known_users.get(&self.key) {
            Some(author) => *author,
            None => {
                self.users.push(User::new(commit.author, commit.author_email));
                self.known_users.insert(self.key.clone(), self.users.len() as u32 - 1);
                self.users.len() as u32 - 1
            }
        };
        self.authors.push(author);
    }

    /// One read with its message, with these parents.
    fn push_commit(&mut self, commit: &Commit, parents: &[CommitHash]) {
        let Some(hash) = CommitHash::parse(&commit.hash) else { return };
        let (author, author_email) = (commit.author.as_str(), commit.author_email.as_str());
        self.push(TimedCommit { hash, parents, time: commit.commit_time, author, author_email });
    }

    pub(crate) fn of_commits(commits: &[Commit]) -> Self {
        let mut this = Self::default();
        for commit in commits {
            let parents: Vec<CommitHash> = commit.parents.iter().filter_map(|parent| CommitHash::parse(parent)).collect();
            this.push_commit(commit, &parents);
        }
        this
    }

    pub(crate) fn finish(self, refs: &LogRefs) -> PermanentGraph {
        let index = HashIndex::new(&self.hashes);
        let mut not_read: HashMap<u32, Vec<CommitHash>> = HashMap::new();
        let mut start = 0;
        let edges: Edges = self
            .ends
            .iter()
            .enumerate()
            .map(|(row, &end)| {
                let parents = &self.parents[start as usize..end as usize];
                start = end;
                // Those that aren't there come after the others.
                let (mut edges, mut others) = (Vec::with_capacity(parents.len()), Vec::new());
                for (which, parent) in parents.iter().enumerate() {
                    match index.find(parent, &self.hashes) {
                        Ok(parent) => edges.push((parent, EdgeKind::Usual)),
                        Err(_) => {
                            others.push((which, EdgeKind::NotRead));
                            not_read.entry(row as u32).or_default().push(*parent);
                        }
                    }
                }
                edges.extend(others);
                edges
            })
            .collect();
        let row = |hash: &str| CommitHash::parse(hash).and_then(|hash| index.find(&hash, &self.hashes).ok());
        let (heads, head_refs) = refs.graph_heads(row);
        let (layout, colors) = log_graph::layout_indexes(&edges, &heads, |row| head_refs.get(&row).cloned());
        let on_current_branch = edges.reached_from(refs.head.as_deref().and_then(row));
        PermanentGraph {
            index,
            hashes: self.hashes,
            edges: Arc::new(edges),
            not_read,
            times: self.times,
            authors: self.authors,
            users: self.users,
            layout: layout.into(),
            colors: colors.into(),
            on_current_branch,
        }
    }
}

/// All commits of the log, the newest first and each before its parents, with the edges between them.
#[derive(Default)]
pub(crate) struct PermanentGraph {
    hashes: Vec<CommitHash>,
    index: HashIndex,
    /// The edges between commits and their parents; those to parents that aren't here come after the others.
    edges: Arc<Edges>,
    /// The parents that aren't, by their commit's row.
    not_read: HashMap<u32, Vec<CommitHash>>,
    /// When each was committed, in seconds since the epoch.
    times: Vec<i64>,
    /// Each one's author among the `users`.
    authors: Vec<u32>,
    users: Vec<User>,
    /// `PermanentGraphInfo`'s layout and colors, which shown rows keep.
    layout: Arc<[i32]>,
    colors: Arc<[i32]>,
    /// Those that `HEAD` leads to.
    on_current_branch: Vec<bool>,
}

impl PermanentGraph {
    /// Commits without edges, as if none was another's parent.
    pub(crate) fn without_edges(commits: &[Commit], refs: &LogRefs) -> Self {
        let mut builder = GraphBuilder::default();
        for commit in commits {
            builder.push_commit(commit, &[]);
        }
        builder.finish(refs)
    }

    pub(crate) fn len(&self) -> usize {
        self.hashes.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.hashes.is_empty()
    }

    pub(crate) fn hash(&self, row: usize) -> CommitHash {
        self.hashes[row]
    }

    /// The row of a commit, by its whole hash.
    pub(crate) fn row_of(&self, hash: &str) -> Option<usize> {
        self.find(&CommitHash::parse(hash)?)
    }

    pub(crate) fn find(&self, hash: &CommitHash) -> Option<usize> {
        if self.hashes.is_empty() { None } else { self.index.find(hash, &self.hashes).ok() }
    }

    /// The rows whose hashes start so, in either case (`CommitIdByStringCondition`).
    pub(crate) fn rows_starting_with<'a>(&'a self, start: &'a str) -> impl Iterator<Item = usize> + 'a {
        (0..self.len()).filter(move |row| self.hashes[*row].starts_with(start))
    }

    /// When a row's commit was made, in seconds since the epoch.
    pub(crate) fn time(&self, row: usize) -> i64 {
        self.times[row]
    }

    /// Which of the [`users`](Self::users) made it.
    pub(crate) fn author(&self, row: usize) -> usize {
        self.authors[row] as usize
    }

    /// The authors of all commits, maybe some of them twice.
    pub(crate) fn users(&self) -> &[User] {
        &self.users
    }

    /// The hashes of all parents of the commit in `row`.
    pub(crate) fn parents(&self, row: usize) -> Vec<CommitHash> {
        let mut parents: Vec<CommitHash> = self.edges.nodes(row, false).map(|parent| self.hashes[parent]).collect();
        let not_read = self.edges.down(row).filter(|edge| edge.kind == EdgeKind::NotRead);
        for (edge, hash) in not_read.zip(self.not_read.get(&(row as u32)).into_iter().flatten()) {
            parents.insert(edge.down, *hash);
        }
        parents
    }

    /// The rows between two on ways from one to the other (`getMiddleNodes`).
    pub(crate) fn rows_between(&self, up: usize, down: usize) -> HashSet<usize> {
        self.edges.middle_nodes(up, down, true)
    }

    /// Which rows are of commits that those in `starts` lead to, themselves included (`getContainedInBranchCondition`).
    pub(crate) fn reached_from(&self, starts: impl IntoIterator<Item = usize>) -> Vec<bool> {
        self.edges.reached_from(starts)
    }

    pub(crate) fn is_on_current_branch(&self, row: usize) -> bool {
        self.on_current_branch[row]
    }

    /// `ContainingBranchesGetter.GraphTask`: for each of `hashes` the branch references (the head,
    /// local and remote branches) whose commits reach it, in the labels' order.
    pub(crate) fn containing_branches(&self, hashes: &[&str], refs: &LogRefs) -> Vec<Vec<String>> {
        hashes.chunks(u64::BITS as usize).flat_map(|hashes| self.branches_containing(hashes, refs)).collect()
    }

    fn branches_containing(&self, hashes: &[&str], refs: &LogRefs) -> Vec<Vec<String>> {
        let rows: Vec<Option<usize>> = hashes.iter().map(|hash| self.row_of(hash)).collect();
        // Which of them each row leads to, a bit for each: every row comes before those it leads to.
        let last = rows.iter().flatten().max().map_or(0, |last| last + 1);
        let mut leads_to = vec![0u64; last];
        for (index, row) in rows.iter().enumerate() {
            row.map(|row| leads_to[row] |= 1 << index);
        }
        for row in (0..last).rev() {
            leads_to[row] |= self.edges.nodes(row, false).filter(|parent| *parent < last).fold(0, |bits, parent| bits | leads_to[parent]);
        }
        let of = |index: usize| {
            let reaches = |hash: &str| self.row_of(hash).and_then(|row| leads_to.get(row)).is_some_and(|bits| bits >> index & 1 == 1);
            refs.branches_where(reaches).into_iter().map(|branch| branch.name).collect()
        };
        (0..hashes.len()).map(of).collect()
    }

    /// What a table shows of these commits (`createVisibleGraph`): the rows `shown`, in their order, or all of them; `collapsed`
    /// for a graph whose clicks collapse, and long edges whole or only at their ends (`ActionController.setLongEdgesHidden`).
    pub(crate) fn visible_rows(
        self: &Arc<Self>,
        shown: Option<Vec<u32>>,
        known: &KnownCommits,
        refs: &Arc<LogRefs>,
        collapsed: Option<&Collapsed>,
        show_long_edges: bool,
    ) -> CommitRows {
        let shown = shown.filter(|shown| shown.len() < self.len());
        let graph = match &shown {
            None => ShownGraph::new(self.edges.clone(), self.layout.clone(), self.colors.clone(), show_long_edges),
            Some(shown) => self.graph_of(shown, collapsed, show_long_edges),
        };
        CommitRows {
            whole: self.clone(),
            shown,
            known: known.clone(),
            graph,
            collapsible: collapsed.is_some(),
            collapsed_edges: collapsed.map(|collapsed| collapsed.edges.clone()).unwrap_or_default(),
            refs: refs.clone(),
            ..CommitRows::default()
        }
    }

    /// The graph of some rows alone. It keeps the edges between them, and joins them through hidden ones
    /// with dotted edges (`FilteredController`'s `CollapsedGraph` and `DottedFilterEdgesGenerator`).
    fn graph_of(&self, shown: &[u32], collapsed: Option<&Collapsed>, show_long_edges: bool) -> ShownGraph {
        const HIDDEN: u32 = u32::MAX;
        let mut shown_rows = vec![HIDDEN; self.len()];
        let mut visible = vec![false; self.len()];
        for (row, &of_all) in shown.iter().enumerate() {
            shown_rows[of_all as usize] = row as u32;
            visible[of_all as usize] = true;
        }
        // What collapsing hid isn't filtered out: its dotted edges are the collapse's own.
        for row in collapsed.iter().flat_map(|collapsed| &collapsed.hidden).filter_map(|hash| self.find(hash)) {
            visible[row] = true;
        }
        let shown_row = |of_all: usize| Some(shown_rows[of_all]).filter(|row| *row != HIDDEN).map(|row| row as usize);
        // A dotted edge also where a shown one joins the same commits: the `CollapsedGraph`
        // keeps both, side by side. Then its additional edges.
        let by_collapsing = collapsed.iter().flat_map(|collapsed| &collapsed.edges);
        let by_collapsing = by_collapsing.filter_map(|(up, down)| Some((self.find(up)?, self.find(down)?)));
        let dotted = log_graph::dotted_edges(&self.edges, &visible).into_iter().chain(by_collapsing);
        let mut dotted: Vec<(usize, usize)> = dotted.filter_map(|(up, down)| Some((shown_row(up)?, shown_row(down)?))).collect();
        dotted.sort_by_key(|(up, _)| *up);
        let mut dotted = dotted.into_iter().peekable();
        let edges = shown.iter().enumerate().map(|(row, &of_all)| {
            let usual = self.edges.down(of_all as usize).filter_map(|edge| match edge.kind {
                EdgeKind::NotRead => Some((edge.down, edge.kind)),
                kind => shown_row(edge.down).map(|down| (down, kind)),
            });
            let mut edges: Vec<(usize, EdgeKind)> = usual.collect();
            while let Some((_, down)) = dotted.next_if(|(up, _)| *up == row) {
                edges.push((down, EdgeKind::Dotted));
            }
            edges
        });
        let edges = Arc::new(edges.collect());
        let of_shown = |values: &[i32]| shown.iter().map(|&row| values[row as usize]).collect();
        ShownGraph::new(edges, of_shown(&self.layout), of_shown(&self.colors), show_long_edges)
    }

    /// The graph after the repository changed (`VcsLogJoiner.addCommits`): `recent` are its last commits as they are now, and
    /// `refs` its references, `before` those this graph was made with. None where these commits don't tell all that is new.
    pub(crate) fn joined_with(&self, recent: &[Commit], refs: &LogRefs, before: &LogRefs) -> Option<Self> {
        let parse = |hashes: &[String]| -> Vec<CommitHash> { hashes.iter().filter_map(|hash| CommitHash::parse(hash)).collect() };
        // The new ones, the newest first, with their parents.
        let mut added: Vec<(&Commit, Vec<CommitHash>)> = Vec::new();
        let mut added_rows: HashMap<CommitHash, usize> = HashMap::new();
        for commit in recent {
            let hash = CommitHash::parse(&commit.hash)?;
            if self.find(&hash).is_none() {
                added_rows.insert(hash, added.len());
                added.push((commit, parse(&commit.parents)));
            }
        }
        let is_known = |hash: &CommitHash| added_rows.contains_key(hash) || self.find(hash).is_some();
        // A tag can be of something else than a commit: what wasn't there before isn't now either.
        let is_no_commit = |hash: &CommitHash, text: &String| !is_known(hash) && before.refs.iter().any(|r| r.target == *text);
        let targets = refs.refs.iter().map(|r| &r.target).chain(&refs.head);
        let targets = targets.filter_map(|text| CommitHash::parse(text).filter(|hash| !is_no_commit(hash, text)));
        let targets: Vec<CommitHash> = targets.collect();
        if !targets.iter().chain(added.iter().flat_map(|(_, parents)| parents)).all(is_known) {
            return None;
        }
        // The new commits that are still there: all of those told are. Of the others those that something leads to.
        let of_added = added.iter().flat_map(|(_, parents)| parents);
        let reached = self.edges.reached_from(targets.iter().chain(of_added).filter_map(|hash| self.find(hash)));
        // `NewCommitIntegrator`: each new one before the first that is older, but also before its parents, and after its children.
        let mut waited_for: HashMap<usize, usize> = HashMap::new();
        for row in added.iter().flat_map(|(_, parents)| parents).filter_map(|parent| self.find(parent)) {
            *waited_for.entry(row).or_default() += 1;
        }
        let mut builder = GraphBuilder::default();
        let mut rows = (0..self.len()).filter(|&row| reached[row]).peekable();
        for (commit, parents) in &added {
            while let Some(row) = rows.next_if(|row| self.times[*row] > commit.commit_time && !waited_for.contains_key(row)) {
                self.push_row(row, &mut builder);
            }
            builder.push_commit(commit, parents);
            for row in parents.iter().filter_map(|parent| self.find(parent)) {
                if let Some(count) = waited_for.get_mut(&row) {
                    *count -= 1;
                    if *count == 0 {
                        waited_for.remove(&row);
                    }
                }
            }
        }
        rows.for_each(|row| self.push_row(row, &mut builder));
        Some(builder.finish(refs))
    }

    fn push_row(&self, row: usize, builder: &mut GraphBuilder) {
        let author = &self.users[self.author(row)];
        let parents = self.parents(row);
        builder.push(TimedCommit {
            hash: self.hashes[row],
            parents: &parents,
            time: self.times[row],
            author: &author.name,
            author_email: &author.email,
        });
    }
}

#[cfg(test)]
mod tests {
    use jolt_git::{Ref, RefKind};

    use super::*;
    use crate::test_support::hash;

    /// A commit by its number, made at that time.
    fn commit(number: usize, parents: &[usize]) -> Commit {
        Commit {
            hash: hash(number),
            parents: parents.iter().map(|parent| hash(*parent)).collect(),
            commit_time: number as i64,
            ..Commit::default()
        }
    }

    fn refs(heads: &[(&str, usize)]) -> LogRefs {
        let to_ref = |(name, number): &(&str, usize)| Ref {
            name: name.to_string(),
            kind: RefKind::LocalBranch,
            target: hash(*number),
            upstream: None,
        };
        LogRefs { refs: heads.iter().map(to_ref).collect(), head: heads.first().map(|(_, number)| hash(*number)), ..Default::default() }
    }

    fn numbers(graph: &PermanentGraph) -> Vec<usize> {
        graph.hashes.iter().map(|it| usize::from_str_radix(&it.to_string(), 16).unwrap()).collect()
    }

    /// Joining gives what reading everything would.
    fn joins(before: &PermanentGraph, after: &[Commit], recent: usize, refs: &LogRefs) {
        let joined = before.joined_with(&after[..recent], refs, &LogRefs::default()).expect("it joins");
        let whole = GraphBuilder::of_commits(after).finish(refs);
        assert_eq!(numbers(&joined), numbers(&whole));
        let parents = |graph: &PermanentGraph| (0..graph.len()).map(|row| graph.parents(row)).collect::<Vec<_>>();
        assert_eq!(parents(&joined), parents(&whole));
        assert_eq!((joined.layout, joined.colors, joined.on_current_branch), (whole.layout, whole.colors, whole.on_current_branch));
    }

    #[test]
    fn finds_rows_and_parents() {
        let commits = [commit(5, &[4, 90, 3]), commit(4, &[2]), commit(3, &[2]), commit(2, &[91])];
        let graph = GraphBuilder::of_commits(&commits).finish(&refs(&[("main", 4), ("other", 5)]));
        assert_eq!(graph.row_of(&hash(3)), Some(2));
        assert_eq!((graph.row_of(&hash(90)), graph.row_of("no hash")), (None, None));
        assert_eq!(graph.parents(0), [4, 90, 3].map(|number| CommitHash::parse(&hash(number)).unwrap()));
        assert_eq!(graph.on_current_branch, [false, true, false, true]);
        assert_eq!(
            graph.containing_branches(&[&hash(3), &hash(4), &hash(90)], &refs(&[("main", 4), ("other", 5)])),
            [vec!["other".to_owned()], ["HEAD", "main", "other"].map(str::to_owned).to_vec(), vec![],]
        );
        assert!(PermanentGraph::default().row_of(&hash(1)).is_none());
        let many: Vec<Commit> = (0..500).rev().map(|number| commit(number * 1024, &[])).collect();
        let many = GraphBuilder::of_commits(&many).finish(&LogRefs::default());
        assert!((0..500).all(|number| many.row_of(&hash(number * 1024)) == Some(499 - number)), "hashes that end alike");
    }

    #[test]
    fn new_commits_join_the_known_ones() {
        let before = [commit(9, &[7]), commit(8, &[6]), commit(7, &[5]), commit(6, &[5]), commit(5, &[])];
        let graph = GraphBuilder::of_commits(&before).finish(&refs(&[("main", 9), ("other", 8)]));
        // Two more, one of them merging.
        let after = [&[commit(11, &[10, 8]), commit(10, &[9])], &before[..]].concat();
        joins(&graph, &after, 3, &refs(&[("main", 11), ("other", 8)]));
        // The branch's last commit was made anew, and the other one's stay.
        let after = [&[commit(12, &[7])], &before[1..]].concat();
        joins(&graph, &after, 2, &refs(&[("main", 12), ("other", 8)]));
        // A branch is gone.
        let after = [commit(9, &[7]), commit(7, &[5]), commit(5, &[])];
        joins(&graph, &after, 1, &refs(&[("main", 9)]));
        // Not enough told: a parent, or what a branch leads to.
        let before = LogRefs::default();
        assert!(graph.joined_with(&[commit(12, &[11])], &refs(&[("main", 12)]), &before).is_none());
        let with_new = refs(&[("main", 10), ("new", 40)]);
        assert!(graph.joined_with(&[commit(10, &[9])], &with_new, &before).is_none());
        assert!(graph.joined_with(&[commit(10, &[9])], &with_new, &refs(&[("new", 40)])).is_some(), "it is no commit");
    }

    #[test]
    fn a_joined_commit_stays_before_its_parents() {
        let before = [commit(9, &[8]), commit(8, &[7]), commit(7, &[])];
        let graph = GraphBuilder::of_commits(&before).finish(&refs(&[("main", 9)]));
        // Made by a clock that is far behind.
        let mut late = commit(100, &[9]);
        late.commit_time = 1;
        let mut other = commit(101, &[8]);
        other.commit_time = 2;
        let joined =
            graph.joined_with(&[other.clone(), late.clone()], &refs(&[("main", 100), ("other", 101)]), &LogRefs::default()).unwrap();
        assert_eq!(numbers(&joined), [101, 100, 9, 8, 7]);
        // An old commit from elsewhere takes its place among the others.
        let mut old = commit(102, &[]);
        old.commit_time = 8;
        let joined = graph.joined_with(&[old], &refs(&[("main", 9), ("other", 102)]), &LogRefs::default()).unwrap();
        assert_eq!(numbers(&joined), [9, 102, 8, 7]);
    }
}
