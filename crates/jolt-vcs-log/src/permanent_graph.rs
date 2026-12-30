// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/graph-api/src/com/intellij/vcs/log/graph/PermanentGraph.kt
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/PermanentGraphImpl.kt
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/FirstParentController.kt
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/sort/SortedBaseController.java
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/collapsing/CollapsedActionManager.java
// - platform/vcs-log/graph/test/com/intellij/vcs/log/graph/impl/facade/FirstParentTest.kt
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/permanent/PermanentCommitsInfoImpl.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/VcsLogJoiner.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/ContainingBranchesGetter.kt (GraphTask)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/util/GraphOptionsUtil.kt

//! All commits of the log with the edges between them, in as little room as a log of a million commits needs.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use jolt_git::{Commit, CommitHash, TimedCommit};

use crate::graph::{self, EdgeKind, Edges, ShownGraph};
use crate::graph_sort;
use crate::refs::LogRefs;
use crate::users::User;

/// How the graph shows (`PermanentGraph.Options`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GraphOptions {
    /// Every commit before its parents, and besides by their times (`SortType.Normal`).
    #[default]
    ByDate,
    /// With what a merge brought in right below it (`SortType.Bek`).
    Topological,
    /// Of the parents of merges the first alone.
    FirstParent,
}

impl GraphOptions {
    pub const ALL: [Self; 3] = [Self::ByDate, Self::Topological, Self::FirstParent];

    /// As they are kept (`GraphOptionsUtil.toStringList`).
    pub fn kept(self) -> &'static [&'static str] {
        match self {
            Self::ByDate => &["Base", "Off"],
            Self::Topological => &["Base", "Standard"],
            Self::FirstParent => &["FirstParent"],
        }
    }

    pub fn from_kept(kept: &[String]) -> Option<Self> {
        Self::ALL.into_iter().find(|options| options.kept() == kept)
    }

    /// `presentationForTabTitle`.
    pub fn text_in_tab(self) -> &'static str {
        if self == Self::FirstParent { "--first-parent" } else { "" }
    }
}

/// `CollapsedGraph`'s changes to the graph: the commits collapsing hid, and the dotted
/// edges (upper and lower commit) standing in for them.
#[derive(Default, PartialEq)]
pub struct Collapsed {
    pub hidden: HashSet<CommitHash>,
    pub edges: Vec<(CommitHash, CommitHash)>,
}

/// What the graph of a table is like (the kinds of `LinearGraphController`).
#[derive(Clone, Copy, PartialEq)]
pub enum GraphKind<'a> {
    /// One whose clicks do nothing (`FilteredController`).
    Fixed,
    /// One whose clicks hide commits and show them again, with those that they hid (`CollapsedController`).
    Collapsible(&'a Collapsed),
    /// One with the edges to first parents alone (`FirstParentController`).
    FirstParents,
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
pub struct GraphBuilder {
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
    pub fn push(&mut self, commit: TimedCommit) {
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

    pub fn of_commits(commits: &[Commit]) -> Self {
        let mut this = Self::default();
        for commit in commits {
            let parents: Vec<CommitHash> = commit.parents.iter().filter_map(|parent| CommitHash::parse(parent)).collect();
            this.push_commit(commit, &parents);
        }
        this
    }

    pub fn finish(self, refs: &LogRefs) -> PermanentGraph {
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
        let (mut heads, head_refs) = refs.graph_heads(row);
        let branches: HashSet<usize> = refs.branch_targets().filter_map(row).collect();
        // `VcsLogGraphDataFactory`: branches, and what nothing leads to. A tag alone makes no head.
        heads.retain(|row| branches.contains(row) || edges.nodes(*row, true).next().is_none());
        let layout = graph::layout_indexes(&edges, &heads, |row| head_refs.get(&row).cloned());
        let on_current_branch = edges.reached_from(refs.head.as_deref().and_then(row));
        PermanentGraph {
            index,
            hashes: self.hashes,
            edges: Arc::new(edges),
            not_read,
            times: self.times,
            authors: self.authors,
            users: self.users,
            layout: layout.indexes.into(),
            colors: layout.colors.into(),
            heads: layout.heads,
            branches,
            on_current_branch,
            topological: OnceLock::new(),
        }
    }
}

/// All commits of the log, the newest first and each before its parents, with the edges between them.
#[derive(Default)]
pub struct PermanentGraph {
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
    /// The heads it was laid out from (`GraphLayoutImpl.getHeadNodeIndex`).
    heads: Vec<usize>,
    /// The rows of the commits that branches lead to, and `HEAD` (`getBranchNodeIds`).
    branches: HashSet<usize>,
    /// Those that `HEAD` leads to.
    on_current_branch: Vec<bool>,
    /// See [`Self::topological`].
    topological: OnceLock<Arc<PermanentGraph>>,
}

/// What a table shows of a graph (`VisibleGraph`).
pub struct VisibleGraph {
    /// All commits, of which it shows some.
    pub whole: Arc<PermanentGraph>,
    /// The rows there of those shown, in the same order, unless all are.
    pub shown: Option<Vec<u32>>,
    pub graph: ShownGraph,
    /// Whether clicks on the graph collapse it (`CollapsedController`), and the edges that stand for what they collapsed (upper
    /// and lower commit).
    pub is_collapsible: bool,
    pub collapsed_edges: Vec<(CommitHash, CommitHash)>,
}

impl PermanentGraph {
    /// Commits without edges, as if none was another's parent.
    pub fn without_edges(commits: &[Commit], refs: &LogRefs) -> Self {
        let mut builder = GraphBuilder::default();
        for commit in commits {
            builder.push_commit(commit, &[]);
        }
        builder.finish(refs)
    }

    pub fn len(&self) -> usize {
        self.hashes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hashes.is_empty()
    }

    pub fn hash(&self, row: usize) -> CommitHash {
        self.hashes[row]
    }

    /// The row of a commit, by its whole hash.
    pub fn row_of(&self, hash: &str) -> Option<usize> {
        self.find(&CommitHash::parse(hash)?)
    }

    pub fn find(&self, hash: &CommitHash) -> Option<usize> {
        if self.hashes.is_empty() { None } else { self.index.find(hash, &self.hashes).ok() }
    }

    /// The rows whose hashes start so, in either case (`CommitIdByStringCondition`).
    pub fn rows_starting_with<'a>(&'a self, start: &'a str) -> impl Iterator<Item = usize> + 'a {
        (0..self.len()).filter(move |row| self.hashes[*row].starts_with(start))
    }

    /// When a row's commit was made, in seconds since the epoch.
    pub fn time(&self, row: usize) -> i64 {
        self.times[row]
    }

    /// Which of the [`users`](Self::users) made it.
    pub fn author(&self, row: usize) -> usize {
        self.authors[row] as usize
    }

    /// The authors of all commits, maybe some of them twice.
    pub fn users(&self) -> &[User] {
        &self.users
    }

    /// The hashes of all parents of the commit in `row`.
    pub fn parents(&self, row: usize) -> Vec<CommitHash> {
        let mut parents: Vec<CommitHash> = self.edges.nodes(row, false).map(|parent| self.hashes[parent]).collect();
        let not_read = self.edges.down(row).filter(|edge| edge.kind == EdgeKind::NotRead);
        for (edge, hash) in not_read.zip(self.not_read.get(&(row as u32)).into_iter().flatten()) {
            parents.insert(edge.down, *hash);
        }
        parents
    }

    /// The same commits in the order of [`GraphOptions::Topological`] (`SortedBaseController`), which is worked out when it is
    /// asked for first.
    pub fn topological(&self) -> &Arc<Self> {
        self.topological.get_or_init(|| Arc::new(self.sorted()))
    }

    /// Whether that is known.
    pub fn is_sorted(&self) -> bool {
        self.topological.get().is_some()
    }

    fn sorted(&self) -> Self {
        fn moved<T: Clone, C: FromIterator<T>>(order: &[u32], values: &[T]) -> C {
            order.iter().map(|row| values[*row as usize].clone()).collect()
        }
        let order = graph_sort::sorted_rows(&self.edges, &self.layout, &self.heads, &self.times);
        let mut places = vec![0; order.len()];
        for (place, row) in order.iter().enumerate() {
            places[*row as usize] = place;
        }
        let edges = order.iter().map(|row| {
            self.edges.down(*row as usize).map(|edge| match edge.kind {
                EdgeKind::NotRead => (edge.down, edge.kind),
                kind => (places[edge.down], kind),
            })
        });
        let hashes: Vec<CommitHash> = moved(&order, &self.hashes);
        Self {
            index: HashIndex::new(&hashes),
            edges: Arc::new(edges.collect()),
            hashes,
            not_read: self.not_read.iter().map(|(row, parents)| (places[*row as usize] as u32, parents.clone())).collect(),
            times: moved(&order, &self.times),
            authors: moved(&order, &self.authors),
            users: self.users.clone(),
            layout: moved(&order, &self.layout),
            colors: moved(&order, &self.colors),
            heads: self.heads.iter().map(|row| places[*row]).collect(),
            branches: self.branches.iter().map(|row| places[*row]).collect(),
            on_current_branch: moved(&order, &self.on_current_branch),
            topological: OnceLock::new(),
        }
    }

    /// Which rows are on the ways down from `starts`, or from all branches, that take the first parent of each commit
    /// (`FirstParentController.getVisibleNodesAndHiddenEdges`).
    pub fn first_parents(&self, starts: Option<Vec<usize>>) -> Vec<bool> {
        let starts = starts.unwrap_or_else(|| {
            let is_start = |row: &usize| self.branches.contains(row) || self.edges.nodes(*row, true).next().is_none();
            (0..self.len()).filter(is_start).collect()
        });
        let mut reached = vec![false; self.len()];
        for start in starts {
            let mut next = Some(start);
            while let Some(row) = next.filter(|row| !std::mem::replace(&mut reached[*row], true)) {
                next = self.edges.nodes(row, false).next();
            }
        }
        reached
    }

    /// Whether it has no more than one parent here (`VcsLogFilterObject.noMerges`).
    pub fn is_no_merge(&self, row: usize) -> bool {
        self.edges.nodes(row, false).nth(1).is_none()
    }

    /// Hides the commits inside all linear branches (`CollapsedActionManager.COLLAPSE_ALL`) of the rows `shown`, or of all.
    pub fn all_collapsed(&self, shown: Option<&[u32]>) -> Collapsed {
        let mut is_hidden = vec![shown.is_some(); self.len()];
        shown.into_iter().flatten().for_each(|row| is_hidden[*row as usize] = false);
        let mut collapsed = Collapsed::default();
        for row in 0..self.len() {
            if is_hidden[row] {
                continue;
            }
            let Some((up, down)) = self.edges.long_down_fragment(row, &self.branches) else { continue };
            for row in self.rows_between(up, down) {
                if !std::mem::replace(&mut is_hidden[row], true) {
                    collapsed.hidden.insert(self.hashes[row]);
                }
            }
            collapsed.edges.push((self.hashes[up], self.hashes[down]));
        }
        collapsed
    }

    /// The rows between two on ways from one to the other (`getMiddleNodes`).
    pub fn rows_between(&self, up: usize, down: usize) -> HashSet<usize> {
        self.edges.middle_nodes(up, down, true)
    }

    /// Which rows are of commits that those in `starts` lead to, themselves included (`getContainedInBranchCondition`).
    pub fn reached_from(&self, starts: impl IntoIterator<Item = usize>) -> Vec<bool> {
        self.edges.reached_from(starts)
    }

    pub fn is_on_current_branch(&self, row: usize) -> bool {
        self.on_current_branch[row]
    }

    /// `ContainingBranchesGetter.GraphTask`: for each of `hashes` the branch references (the head,
    /// local and remote branches) whose commits reach it, in the labels' order.
    pub fn containing_branches(&self, hashes: &[&str], refs: &LogRefs) -> Vec<Vec<String>> {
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

    /// What a table shows of these commits (`createVisibleGraph`): the rows `shown`, in their order, or all of them, and long
    /// edges whole or only at their ends (`ActionController.setLongEdgesHidden`).
    pub fn visible_rows(self: &Arc<Self>, shown: Option<Vec<u32>>, kind: GraphKind, show_long_edges: bool) -> VisibleGraph {
        let shown = shown.filter(|shown| shown.len() < self.len());
        let collapsed = if let GraphKind::Collapsible(collapsed) = kind { Some(collapsed) } else { None };
        let edges = if kind == GraphKind::FirstParents { Arc::new(self.edges.to_first_parents()) } else { self.edges.clone() };
        let graph = match &shown {
            None => ShownGraph::new(edges, self.layout.clone(), self.colors.clone(), show_long_edges),
            Some(shown) => self.graph_of(&edges, shown, collapsed, show_long_edges),
        };
        VisibleGraph {
            whole: self.clone(),
            shown,
            graph,
            is_collapsible: collapsed.is_some(),
            collapsed_edges: collapsed.map(|collapsed| collapsed.edges.clone()).unwrap_or_default(),
        }
    }

    /// The graph of some rows alone. It keeps the `edges` between them, and joins them through hidden ones
    /// with dotted edges (`FilteredController`'s `CollapsedGraph` and `DottedFilterEdgesGenerator`).
    fn graph_of(&self, edges: &Edges, shown: &[u32], collapsed: Option<&Collapsed>, show_long_edges: bool) -> ShownGraph {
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
        let dotted = graph::dotted_edges(edges, &visible).into_iter().chain(by_collapsing);
        let mut dotted: Vec<(usize, usize)> = dotted.filter_map(|(up, down)| Some((shown_row(up)?, shown_row(down)?))).collect();
        dotted.sort_by_key(|(up, _)| *up);
        let mut dotted = dotted.into_iter().peekable();
        let edges = shown.iter().enumerate().map(|(row, &of_all)| {
            let usual = edges.down(of_all as usize).filter_map(|edge| match edge.kind {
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
    pub fn joined_with(&self, recent: &[Commit], refs: &LogRefs, before: &LogRefs) -> Option<Self> {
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

    /// A graph whose commits are the rows' numbers, `heads` first among its branches.
    fn graph(parents: &[&[usize]], heads: &[usize]) -> Arc<PermanentGraph> {
        // The newest first.
        let row = |row: usize, parents: &&[usize]| Commit { commit_time: 10_000 - row as i64, ..commit(row, parents) };
        let commits: Vec<Commit> = parents.iter().enumerate().map(|(number, parents)| row(number, parents)).collect();
        let names: Vec<String> = (0..heads.len()).map(|number| format!("b{number}")).collect();
        let heads: Vec<(&str, usize)> = names.iter().zip(heads).map(|(name, head)| (name.as_str(), *head)).collect();
        Arc::new(GraphBuilder::of_commits(&commits).finish(&refs(&heads)))
    }

    /// The commits of the rows, each with those that its edges lead to; dotted ones below zero.
    fn shown(graph: &Arc<PermanentGraph>, rows: Option<Vec<u32>>, kind: GraphKind) -> Vec<(usize, Vec<i32>)> {
        let rows = graph.visible_rows(rows, kind, true);
        let of_all = |row: usize| rows.shown.as_ref().map_or(row, |shown| shown[row] as usize);
        let number = |row: usize| usize::from_str_radix(&graph.hash(of_all(row)).to_string(), 16).unwrap();
        let end = |edge: graph::Edge| {
            let end = number(edge.down) as i32;
            if edge.kind == EdgeKind::Dotted { -end } else { end }
        };
        (0..rows.graph.edges().len()).map(|row| (number(row), rows.graph.edges().down(row).map(end).collect())).collect()
    }

    /// `FirstParentTest`.
    #[test]
    fn first_parents_alone() {
        let first = |parents: &[&[usize]], starts: &[usize], matching: Option<&[u32]>| {
            let graph = graph(parents, &[]);
            let reached = graph.first_parents(Some(starts.to_vec()));
            let rows = (0..graph.len() as u32).filter(|row| reached[*row as usize] && matching.is_none_or(|it| it.contains(row)));
            shown(&graph, Some(rows.collect()), GraphKind::FirstParents)
        };
        let simple_merge: &[&[usize]] = &[&[1], &[2, 3], &[4], &[4], &[]];
        assert_eq!(first(simple_merge, &[0], None), [(0, vec![1]), (1, vec![2]), (2, vec![4]), (4, vec![])]);
        assert_eq!(first(simple_merge, &[3], None), [(3, vec![4]), (4, vec![])]);
        assert_eq!(first(simple_merge, &[0], Some(&[1, 3, 4])), [(1, vec![-4]), (4, vec![])]);
        let two_branches: &[&[usize]] = &[&[2], &[5], &[3, 4], &[6], &[5], &[6], &[]];
        assert_eq!(first(two_branches, &[0, 1], None), [(0, vec![2]), (1, vec![5]), (2, vec![3]), (3, vec![6]), (5, vec![6]), (6, vec![])]);
        // The main branch merged into the feature, then that into the main one.
        let feature_branch_merges: &[&[usize]] = &[&[2], &[3], &[5, 3], &[4], &[6, 5], &[7], &[7], &[]];
        let all = [(0, vec![2]), (1, vec![3]), (2, vec![5]), (3, vec![4]), (4, vec![6]), (5, vec![7]), (6, vec![7]), (7, vec![])];
        assert_eq!(first(feature_branch_merges, &[0, 1], None), all);
        // From all branches and what nothing leads to.
        let graph = graph(&[&[2, 3], &[4], &[5], &[4], &[5], &[]], &[1]);
        assert_eq!(graph.first_parents(None), [true, true, true, false, true, true]);
    }

    #[test]
    fn sorted_with_its_edges() {
        let whole = graph(&[&[1, 2], &[3], &[4], &[5], &[5, 90], &[]], &[0, 4]);
        assert!(!whole.is_sorted());
        let sorted = whole.topological();
        assert!(whole.is_sorted() && Arc::ptr_eq(sorted, whole.topological()));
        assert_eq!(numbers(sorted), [0, 2, 4, 1, 3, 5]);
        for (row, number) in numbers(sorted).into_iter().enumerate() {
            assert_eq!(sorted.row_of(&hash(number)), Some(row));
            assert_eq!((sorted.parents(row), sorted.time(row)), (whole.parents(number), whole.time(number)));
            assert_eq!((sorted.layout[row], sorted.colors[row]), (whole.layout[number], whole.colors[number]));
            assert_eq!(sorted.is_on_current_branch(row), whole.is_on_current_branch(number));
        }
        assert_eq!(sorted.branches, HashSet::from([0, 2]));
        // Those of some rows go through the others that lie between.
        let rows = Some(vec![0, 3, 5]);
        assert_eq!(shown(sorted, rows, GraphKind::Fixed), [(0, vec![1]), (1, vec![-5]), (5, vec![])]);
    }

    #[test]
    fn linear_branches_collapse() {
        // A long branch merged into another one, on which a branch ends too.
        let whole = graph(&[&[1, 2], &[5], &[3], &[4], &[6], &[7], &[7], &[8], &[9], &[10], &[]], &[0, 8]);
        let collapsed = whole.all_collapsed(None);
        let left = |collapsed: &Collapsed, rows: std::ops::Range<u32>| -> Vec<u32> {
            rows.filter(|row| !collapsed.hidden.contains(&whole.hash(*row as usize))).collect()
        };
        let rows = left(&collapsed, 0..11);
        assert_eq!(shown(&whole, Some(rows), GraphKind::Collapsible(&collapsed)), [(0, vec![-8]), (8, vec![-10]), (10, vec![])]);
        // Of a branch alone.
        let of_branch: Vec<u32> = (8..11).collect();
        let collapsed = whole.all_collapsed(Some(&of_branch));
        let rows = left(&collapsed, 8..11);
        assert_eq!(shown(&whole, Some(rows), GraphKind::Collapsible(&collapsed)), [(8, vec![-10]), (10, vec![])]);
    }

    #[test]
    fn a_tag_makes_no_head() {
        let commits = [commit(3, &[2]), commit(2, &[1]), commit(1, &[])];
        let tag = |name: &str, number: usize| Ref { name: name.into(), kind: RefKind::Tag, target: hash(number), upstream: None };
        let refs = LogRefs { refs: vec![tag("a", 2), tag("b", 3)], ..Default::default() };
        let graph = GraphBuilder::of_commits(&commits).finish(&refs);
        assert_eq!((graph.heads.as_slice(), &graph.layout[..]), (&[0][..], &[1, 1, 1][..]));
        assert!(graph.branches.is_empty());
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
