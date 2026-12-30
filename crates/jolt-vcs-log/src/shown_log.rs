// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/collapsing/CollapsedActionManager.java
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/VisibleGraphImpl.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/SelectionSnapshot.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/VisiblePack.kt
// - plugins/git4idea/backend/src/log/GitLinkToCommitResolver.kt

//! What a table shows of the log, from which it asks for some rows at a time. It doesn't change: other filters, a click on the
//! graph or new commits make another one.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use jolt_git::{Commit, CommitHash, Repository};

use crate::filterer::{AppliedText, CommitCount, Filtered, LogFilterer};
use crate::filters::Filters;
use crate::graph::{EdgeKind, GraphElement, Row};
use crate::known_commits::KnownCommits;
use crate::permanent_graph::{Collapsed, GraphKind, GraphOptions, PermanentGraph, VisibleGraph};
use crate::text_filter::TextFilter;
use crate::users::{self, User};
use crate::whole_log::WholeLog;

/// What a table asks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogQuery {
    pub text: AppliedText,
    pub filters: Filters,
    pub options: GraphOptions,
    pub count: CommitCount,
    /// Whether long edges show whole.
    pub show_long_edges: bool,
}

/// A commit without its whole message (`VcsShortCommitDetails`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortCommit {
    pub hash: CommitHash,
    /// How many parents it has.
    pub parents: usize,
    pub author: Person,
    /// In seconds since the epoch, as the other time.
    pub author_time: i64,
    pub committer: Person,
    pub commit_time: i64,
    pub subject: String,
}

/// Who made a commit, as git tells them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Person {
    pub name: String,
    pub email: String,
}

impl Person {
    /// `VcsUserUtil.getUserName`
    fn shown_name(&self) -> String {
        users::user_name(&self.name, &self.email)
    }
}

impl ShortCommit {
    fn new(hash: CommitHash, commit: &Commit) -> Self {
        let person = |name: &String, email: &String| Person { name: name.clone(), email: email.clone() };
        Self {
            hash,
            parents: commit.parents.len(),
            author: person(&commit.author, &commit.author_email),
            author_time: commit.author_time,
            committer: person(&commit.committer, &commit.committer_email),
            commit_time: commit.commit_time,
            subject: commit.subject.clone(),
        }
    }

    /// `CommitPresentationUtil.getAuthorPresentation`: the author's name, with an asterisk when someone else committed it
    /// (`vcs.log.git.committers.robots`, empty by default, would exempt robots).
    pub fn author_presentation(&self) -> String {
        let (author, committer) = (self.author.shown_name(), self.committer.shown_name());
        let is_same = users::name_in_standard_form(&author) == users::name_in_standard_form(&committer);
        if is_same { author } else { format!("{author}*") }
    }

    /// The subject as its cell shows it.
    pub fn shown_subject(&self) -> Cow<'_, str> {
        shown_subject(&self.subject)
    }
}

/// `RealCommitRendererComponent.appendText`
fn shown_subject(subject: &str) -> Cow<'_, str> {
    let subject = subject.trim_matches(|c| c <= ' ');
    if subject.contains('\t') { subject.replace('\t', " ").into() } else { subject.into() }
}

/// A row of a table with commits.
#[derive(Clone, Debug, PartialEq)]
pub struct LogRow {
    pub commit: ShortCommit,
    pub graph: Row,
    /// Whether the current user made the commit (`MyCommitsHighlighter`).
    pub is_mine: bool,
    /// Whether `HEAD` leads to it (`CurrentBranchHighlighter`).
    pub is_on_current_branch: bool,
    /// What the text filter matches in the subject as it shows.
    pub matches: Vec<Range<usize>>,
    /// The parts of the subject as it shows that lead to other commits.
    pub links: Vec<(Range<usize>, CommitHash)>,
}

/// Commits with their graph, and what highlights them.
pub struct ShownCommits {
    visible: VisibleGraph,
    known: KnownCommits,
    /// The users that are the current one.
    mine: Arc<HashSet<User>>,
    highlight: Option<TextFilter>,
}

impl ShownCommits {
    pub fn new(visible: VisibleGraph, known: KnownCommits, mine: Arc<HashSet<User>>) -> Self {
        Self { visible, known, mine, highlight: None }
    }

    pub fn len(&self) -> usize {
        self.visible.shown.as_ref().map_or(self.visible.whole.len(), Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The graph's recommended width in elements.
    pub fn recommended_width(&self) -> usize {
        self.visible.graph.recommended_width
    }

    /// A row's one among all commits.
    fn whole_row(&self, row: usize) -> usize {
        self.visible.shown.as_ref().map_or(row, |shown| shown[row] as usize)
    }

    pub fn hash(&self, row: usize) -> CommitHash {
        self.visible.whole.hash(self.whole_row(row))
    }

    /// The row of a commit, if it is shown.
    pub fn find(&self, hash: &CommitHash) -> Option<usize> {
        let of_all = self.visible.whole.find(hash)?;
        self.visible.shown.as_ref().map_or(Some(of_all), |shown| shown.binary_search(&(of_all as u32)).ok())
    }

    /// How many of these rows have their messages in memory.
    fn known_among(&self, rows: Range<usize>) -> usize {
        rows.filter(|row| self.known.get(&self.hash(*row)).is_some()).count()
    }

    /// Rows with their commits, which are read if they have to be. There are fewer where the commits end.
    pub fn rows(&self, rows: Range<usize>, repository: &Repository) -> jolt_git::Result<Vec<LogRow>> {
        let rows = rows.start.min(self.len())..rows.end.min(self.len());
        let hashes: Vec<CommitHash> = rows.clone().map(|row| self.hash(row)).collect();
        let commits = self.known.read_all(&hashes, repository)?;
        let searched = rows.len().max(SEARCHED_COMMITS);
        let graph = self.visible.graph.rows(rows.clone());
        let made = rows.zip(hashes).zip(commits).zip(graph).map(|(((row, hash), commit), graph)| {
            let subject = shown_subject(&commit.subject);
            LogRow {
                graph,
                is_mine: self.mine.contains(&User::new(&commit.author, &commit.author_email)),
                is_on_current_branch: self.visible.whole.is_on_current_branch(self.whole_row(row)),
                matches: self.highlight.as_ref().map(|filter| filter.matching_ranges(&subject)).unwrap_or_default(),
                links: self.links(row, &subject, searched),
                commit: ShortCommit::new(hash, &commit),
            }
        });
        Ok(made.collect())
    }

    /// The prefixes in the subject of a row's commit that are about another one below it (`GitLinkToCommitResolver.resolveLinks`),
    /// among as many as `depth` commits.
    fn links(&self, row: usize, subject: &str, depth: usize) -> Vec<(Range<usize>, CommitHash)> {
        let mut links = Vec::new();
        let (mut subject, mut offset) = (subject, 0);
        while let Some((prefix, rest)) = split_prefix(subject) {
            if let Some(target) = self.commit_below(row, rest, depth) {
                links.push((offset..offset + prefix.len(), self.hash(target)));
            }
            offset += prefix.len() + 1;
            subject = rest;
        }
        links
    }

    /// Where a commit of this `graph`, which may have more commits than show, is. By the start of a hash it is the first one that
    /// shows, else the first of all (`VcsLogNavigationUtil.getCommitRow`). With `or_before` it is the first one that shows of those
    /// that the commit leads to if it doesn't itself (`findVisibleAncestorRow`).
    pub(crate) fn place_in(&self, graph: &PermanentGraph, hash: &str, is_start: bool, or_before: bool) -> CommitPlace {
        let starting = |graph: &PermanentGraph| graph.rows_starting_with(hash).map(|row| graph.hash(row)).collect::<Vec<_>>();
        let hash = if is_start {
            let mut hashes = starting(&self.visible.whole);
            hashes.extend(starting(graph));
            hashes.iter().find(|hash| self.find(hash).is_some()).or(hashes.first()).copied()
        } else {
            CommitHash::parse(hash)
        };
        let Some(hash) = hash else { return CommitPlace::Unknown };
        if let Some(row) = self.find(&hash) {
            return CommitPlace::Row(row);
        }
        let Some(row) = graph.find(&hash) else { return CommitPlace::Unknown };
        let before = || {
            let reached = graph.reached_from([row]);
            (0..self.len()).find(|row| graph.find(&self.hash(*row)).is_some_and(|row| reached[row]))
        };
        or_before.then(before).flatten().map_or(CommitPlace::FilteredOut(hash), CommitPlace::Row)
    }

    /// Where rows of `before` are now. Those whose commits don't show any more are gone.
    pub fn rows_from(&self, before: &Self, rows: &KeptRows) -> KeptRows {
        let place = |row: usize| (row < before.len()).then(|| self.find(&before.hash(row))).flatten();
        let mut now: Vec<usize> = rows.ranges.iter().cloned().flatten().filter_map(place).collect();
        now.sort_unstable();
        KeptRows { ranges: ranges(now), others: rows.others.iter().map(|row| row.and_then(place)).collect() }
    }

    /// The commits of these rows, in the order of the ranges.
    pub fn hashes(&self, rows: &[Range<usize>]) -> Vec<CommitHash> {
        let len = self.len();
        rows.iter().flat_map(|rows| rows.start.min(len)..rows.end.min(len)).map(|row| self.hash(row)).collect()
    }

    /// The first commit with this subject below `row` (`resolveHash`), before the first merge (`iterateCommits` with `DfsWalk`),
    /// and before the first that isn't in memory.
    fn commit_below(&self, row: usize, subject: &str, depth: usize) -> Option<usize> {
        let mut seen = HashSet::from([row]);
        let mut path = vec![row];
        let mut at = row;
        loop {
            let commit = self.known.get(&self.hash(at))?;
            if seen.len() > depth.min(self.len()) || commit.parents.len() > 1 {
                return None;
            }
            if commit.subject == subject {
                return Some(at);
            }
            at = loop {
                let next = self.visible.graph.edges().nodes(*path.last()?, false).find(|parent| !seen.contains(parent));
                match next {
                    Some(next) => break next,
                    None => path.pop(),
                };
            };
            seen.insert(at);
            path.push(at);
        }
    }
}

/// `GitLinkToCommitResolver.prefixes`
const PREFIXES: [&str; 3] = ["fixup!", "squash!", "amend!"];

/// `vcs.log.render.commit.links.process.chunk`: how many commits are searched at least for the one that a prefix is about.
const SEARCHED_COMMITS: usize = 50;

/// The prefix that a subject starts with, and what comes after it.
fn split_prefix(subject: &str) -> Option<(&str, &str)> {
    let prefix = PREFIXES.into_iter().find(|prefix| subject.starts_with(prefix))?;
    let rest = subject[prefix.len()..].strip_prefix(' ')?;
    (!rest.trim().is_empty()).then_some((prefix, rest))
}

/// Where a commit is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommitPlace {
    Row(usize),
    /// It shows once nothing is collapsed.
    Collapsed(CommitHash),
    /// The filters leave it out.
    FilteredOut(CommitHash),
    /// The log doesn't have it.
    Unknown,
}

/// Rows that are followed into what shows next, by their commits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeptRows {
    /// Many, in no order.
    pub ranges: Vec<Range<usize>>,
    /// Some whose place in this list tells what they are.
    pub others: Vec<Option<usize>>,
}

/// What a table shows of the log (`VisiblePack`).
pub struct ShownLog {
    pub filtered: Arc<Filtered>,
    pub commits: ShownCommits,
    collapsed: Collapsed,
    show_long_edges: bool,
}

impl ShownLog {
    /// With nothing collapsed (`PermanentGraphImpl.createVisibleGraph`).
    pub fn new(filtered: Arc<Filtered>, mine: Arc<HashSet<User>>, show_long_edges: bool) -> Self {
        Self::with_collapsed(filtered, mine, show_long_edges, Collapsed::default())
    }

    /// The commits that the filters left without those that the graph has collapsed.
    fn with_collapsed(filtered: Arc<Filtered>, mine: Arc<HashSet<User>>, show_long_edges: bool, collapsed: Collapsed) -> Self {
        let graph = &filtered.graph;
        let hidden: HashSet<u32> = collapsed.hidden.iter().filter_map(|hash| graph.find(hash)).map(|row| row as u32).collect();
        let shown = match &filtered.rows {
            shown if hidden.is_empty() => shown.clone(),
            Some(shown) => Some(shown.iter().copied().filter(|row| !hidden.contains(row)).collect()),
            None => Some((0..graph.len() as u32).filter(|row| !hidden.contains(row)).collect()),
        };
        let kind = match filtered.options {
            GraphOptions::FirstParent => GraphKind::FirstParents,
            _ if filtered.is_collapsible() => GraphKind::Collapsible(&collapsed),
            _ => GraphKind::Fixed,
        };
        let visible = graph.visible_rows(shown, kind, show_long_edges);
        let highlight = filtered.highlight.clone();
        let commits = ShownCommits { visible, known: filtered.log.known.clone(), mine, highlight };
        Self { filtered, commits, collapsed, show_long_edges }
    }

    /// The same commits with others collapsed.
    fn collapsing(&self, collapsed: Collapsed) -> Self {
        Self::with_collapsed(self.filtered.clone(), self.commits.mine.clone(), self.show_long_edges, collapsed)
    }

    /// With long edges whole or not. None if they are like that already.
    pub fn with_long_edges(&self, are_shown: bool) -> Option<Self> {
        if are_shown == self.show_long_edges {
            return None;
        }
        let collapsed = Collapsed { hidden: self.collapsed.hidden.clone(), edges: self.collapsed.edges.clone() };
        Some(Self::with_collapsed(self.filtered.clone(), self.commits.mine.clone(), are_shown, collapsed))
    }

    /// Whether clicks on the graph collapse it.
    pub fn is_collapsible(&self) -> bool {
        self.commits.visible.is_collapsible
    }

    /// With nothing collapsed.
    pub fn expanded(&self) -> Self {
        self.collapsing(Collapsed::default())
    }

    /// With the commits inside all linear branches hidden (`CollapsedActionManager.COLLAPSE_ALL`).
    pub fn all_collapsed(&self) -> Self {
        self.collapsing(self.filtered.graph.all_collapsed(self.filtered.rows.as_deref()))
    }

    /// The rows a fragment can't pass through (`PermanentGraphInfo.getBranchNodeIds`, the commits of `RefsModel.branches`: `HEAD`,
    /// local and remote branches).
    fn pinned_rows(&self) -> HashSet<usize> {
        let targets = self.filtered.log.refs.branch_targets();
        targets.filter_map(|hash| self.commits.find(&CommitHash::parse(hash)?)).collect()
    }

    /// `CollapsedActionManager.getDottedEdge`, for a collapse's own edges (`isForDelegateGraph`): the element if it is one, else the
    /// first at the node.
    fn collapse_edge(&self, element: GraphElement) -> Option<(usize, usize)> {
        let edge = match element {
            GraphElement::Edge(edge) => (edge.kind == EdgeKind::Dotted).then_some((edge.up, edge.down)),
            GraphElement::Node(node) => {
                let edges = self.commits.visible.graph.edges();
                edges.up(node).chain(edges.down(node)).find(|edge| edge.kind == EdgeKind::Dotted).map(|edge| (edge.up, edge.down))
            }
        }?;
        self.collapsed.edges.contains(&(self.commits.hash(edge.0), self.commits.hash(edge.1))).then_some(edge)
    }

    /// Whether the graph has this element. One that was asked about may be of what showed before.
    fn has(&self, element: GraphElement) -> bool {
        let row = match element {
            GraphElement::Node(node) => node,
            GraphElement::Edge(edge) => edge.up.max(if edge.kind == EdgeKind::NotRead { 0 } else { edge.down }),
        };
        self.is_collapsible() && row < self.commits.len()
    }

    /// What a click on an element of the graph makes of it: the commits between a collapse's ends shown again
    /// (`LINEAR_EXPAND_CASE`), or its linear fragment collapsed, the commits inside hidden behind a dotted edge
    /// (`LINEAR_COLLAPSE_CASE` with `getLongFragment`). None if it does nothing there.
    pub fn clicked(&self, element: GraphElement) -> Option<Self> {
        if !self.has(element) {
            return None;
        }
        let (commits, whole) = (&self.commits, &self.commits.visible.whole);
        let mut collapsed = Collapsed { hidden: self.collapsed.hidden.clone(), edges: self.collapsed.edges.clone() };
        if let Some((up, down)) = self.collapse_edge(element) {
            for row in whole.rows_between(commits.whole_row(up), commits.whole_row(down)) {
                collapsed.hidden.remove(&whole.hash(row));
            }
            let ends = (commits.hash(up), commits.hash(down));
            collapsed.edges.retain(|edge| *edge != ends);
        } else {
            let edges = commits.visible.graph.edges();
            let (up, down) = edges.long_fragment_of(element, &self.pinned_rows())?;
            let hidden: HashSet<CommitHash> = edges.middle_nodes(up, down, true).into_iter().map(|row| commits.hash(row)).collect();
            collapsed.edges.retain(|(a, b)| !hidden.contains(a) && !hidden.contains(b));
            collapsed.hidden.extend(hidden);
            collapsed.edges.push((commits.hash(up), commits.hash(down)));
        }
        Some(self.collapsing(collapsed))
    }

    /// The rows that the pointer over an element highlights: what a click there would collapse (`getPartLongFragment`), or the ends
    /// of what it would expand.
    pub fn fragment(&self, element: GraphElement) -> Vec<usize> {
        if !self.has(element) {
            return Vec::new();
        }
        if let Some((up, down)) = self.collapse_edge(element) {
            return vec![up, down];
        }
        let edges = self.commits.visible.graph.edges();
        let fragment = edges.part_long_fragment(element, &self.pinned_rows());
        let mut rows: Vec<usize> = fragment.into_iter().flat_map(|(up, down)| edges.middle_nodes(up, down, false)).collect();
        rows.sort_unstable();
        rows
    }

    /// Where a commit is, by its hash or the start of one ([`ShownCommits::place_in`]).
    pub fn place_of(&self, hash: &str, is_start: bool, or_before: bool) -> CommitPlace {
        match self.commits.place_in(&self.commits.visible.whole, hash, is_start, or_before) {
            CommitPlace::FilteredOut(hash) if self.collapsed.hidden.contains(&hash) => CommitPlace::Collapsed(hash),
            place => place,
        }
    }

    /// The first rows to give at once: `most` if not more than half of these have to be read, which doesn't take long, else `least`.
    pub fn first_rows(&self, least: usize, most: usize) -> Range<usize> {
        let first = 0..most.min(self.commits.len());
        if self.commits.known_among(first.clone()) * 2 >= first.len() { first } else { 0..least }
    }
}

/// Rows in their order as ranges.
pub fn ranges(rows: impl IntoIterator<Item = usize>) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for row in rows {
        match ranges.last_mut() {
            Some(last) if last.end == row => last.end += 1,
            _ => ranges.push(row..row + 1),
        }
    }
    ranges
}

impl LogQuery {
    /// What lets the commits through that it asks for.
    pub fn filterer(&self, log: WholeLog, repository: &Repository, me: Option<User>) -> LogFilterer {
        let Self { text, filters, options, count, .. } = self.clone();
        LogFilterer { log, repository: Some(repository.clone()), me, text, filters, options, count }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{git, repository};
    use crate::whole_log::{Read, read_recent};

    /// Commits without changes, with their subjects in `messages`.
    fn commit(repository: &Repository, messages: &[&str]) {
        messages.iter().for_each(|message| _ = git(repository.root(), &["commit", "-q", "--allow-empty", "-m", message]));
    }

    fn read(repository: &Repository) -> WholeLog {
        let Read { log, recent, .. } = read_recent(repository, None).unwrap();
        log.known.set_top(recent);
        log
    }

    fn show(log: &WholeLog, repository: &Repository, query: &LogQuery) -> ShownLog {
        let filtered = query.filterer(log.clone(), repository, None).filter(&Default::default()).unwrap();
        ShownLog::new(Arc::new(filtered), Arc::default(), query.show_long_edges)
    }

    fn subjects(shown: &ShownLog, repository: &Repository) -> Vec<String> {
        shown.commits.rows(0..usize::MAX, repository).unwrap().into_iter().map(|row| row.commit.subject).collect()
    }

    #[test]
    fn a_click_collapses_and_the_next_one_expands() {
        let (_folder, repository) = repository(&[("a", "a\n")]);
        commit(&repository, &["second", "third", "fourth"]);
        let log = read(&repository);
        let shown = show(&log, &repository, &LogQuery::default());
        assert_eq!(subjects(&shown, &repository), ["fourth", "third", "second", "first"]);
        assert_eq!(shown.fragment(GraphElement::Node(1)), [0, 1, 2, 3]);
        let collapsed = shown.clicked(GraphElement::Node(1)).unwrap();
        assert_eq!(subjects(&collapsed, &repository), ["fourth", "first"]);
        assert_eq!(collapsed.commits.rows(0..1, &repository).unwrap()[0].graph.edges[0].edge.kind, EdgeKind::Dotted);

        // What was selected follows its commits, and the hidden ones are told to be so.
        let kept = KeptRows { ranges: vec![1..4], others: vec![Some(3), Some(1), None, Some(9)] };
        let now = collapsed.commits.rows_from(&shown.commits, &kept);
        assert_eq!(now, KeptRows { ranges: vec![1..2], others: vec![Some(1), None, None, None] });
        let third = shown.commits.hash(1);
        assert_eq!(collapsed.place_of(&third.to_string(), false, false), CommitPlace::Collapsed(third));
        assert_eq!(collapsed.place_of(&third.to_string()[..10], true, false), CommitPlace::Collapsed(third));
        assert_eq!(collapsed.expanded().place_of(&third.to_string(), false, false), CommitPlace::Row(1));
        assert_eq!(shown.place_of("1234567", true, false), CommitPlace::Unknown);

        assert_eq!(collapsed.fragment(GraphElement::Node(0)), [0, 1]);
        let expanded = collapsed.clicked(GraphElement::Node(0)).unwrap();
        assert_eq!(expanded.commits.len(), 4);
        assert_eq!(shown.all_collapsed().commits.len(), 2);
        // An element of what showed before.
        assert!(collapsed.clicked(GraphElement::Node(3)).is_none() && collapsed.fragment(GraphElement::Node(3)).is_empty());
    }

    #[test]
    fn rows_tell_what_marks_them() {
        let (_folder, repository) = repository(&[("a", "a\n")]);
        commit(&repository, &["add it", "fixup! add it", "fixup! fixup! add it", "fixup! what isn't there"]);
        git(repository.root(), &["checkout", "-q", "-b", "side", "HEAD~4"]);
        commit(&repository, &["aside"]);
        let log = read(&repository);
        let text = AppliedText { text: "add".into(), ..AppliedText::default() };
        let shown = show(&log, &repository, &LogQuery { text, ..LogQuery::default() });
        assert!(!shown.is_collapsible() && shown.clicked(GraphElement::Node(1)).is_none());
        let rows = shown.commits.rows(0..usize::MAX, &repository).unwrap();
        let marks = |row: &LogRow| (row.commit.subject.clone(), row.matches.clone(), row.is_on_current_branch);
        let expected = [("fixup! fixup! add it", 14..17), ("fixup! add it", 7..10), ("add it", 0..3)];
        assert_eq!(rows.iter().map(marks).collect::<Vec<_>>(), expected.map(|(subject, at)| (subject.to_owned(), vec![at], false)));
        assert_eq!(rows[0].links, [(0..6, rows[1].commit.hash), (7..13, rows[2].commit.hash)]);
        assert_eq!((&rows[1].links[..], rows[2].links.len()), (&[(0..6, rows[2].commit.hash)][..], 0));
        let aside = git(repository.root(), &["rev-parse", "side"]);
        assert!(matches!(shown.place_of(&aside, false, false), CommitPlace::FilteredOut(_)));
    }

    #[test]
    fn commits_that_are_not_in_memory_are_read() {
        let (_folder, repository) = repository(&[("a", "a\n")]);
        commit(&repository, &["second", "third"]);
        let log = read(&repository);
        let recent = repository.recent_commits(1).unwrap().commits;
        let log = WholeLog { known: KnownCommits::new(recent), ..log };
        let shown = show(&log, &repository, &LogQuery::default());
        // One is.
        assert_eq!((shown.first_rows(1, 10), shown.first_rows(1, 2)), (0..1, 0..2));
        assert_eq!(subjects(&shown, &repository), ["third", "second", "first"]);
        assert_eq!(shown.first_rows(0, 10), 0..3);
    }

    #[test]
    fn authors_have_a_mark_if_another_committed() {
        let commit = |committer: &str| {
            let person = |name: &str| Person { name: name.into(), email: format!("{name}@example.com") };
            let hash = CommitHash::parse("12").unwrap();
            let (author, committer) = (person("Chandler Newman"), person(committer));
            ShortCommit { hash, parents: 0, author, author_time: 0, committer, commit_time: 0, subject: String::new() }
        };
        assert_eq!(commit("GitHub").author_presentation(), "Chandler Newman*");
        assert_eq!(commit("chandler.newman").author_presentation(), "Chandler Newman");
    }
}
