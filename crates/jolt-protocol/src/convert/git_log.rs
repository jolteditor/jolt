//! Those of `proto/git_log.proto`.

use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

use jolt_git::{CommitHash, Ref, RefKind};
use jolt_vcs_log::filters::{DateFilter, Filters};
use jolt_vcs_log::graph::{Edge, EdgeHalf, EdgeKind, GraphElement, Row};
use jolt_vcs_log::{AppliedText, CommitCount, CommitPlace, GraphOptions, KeptRows, LogQuery, LogRefs, LogRow, Person, ShortCommit};

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    ChangeGitLogView, ChangedGitLogView, FindGitLogCommit, FindGitLogFragment, FollowGitLogRows, GitLogKept, GitLogRows, GitLogRowsWanted,
    GitLogState, GitLogView, GitLogViewChange, ReadGitLogHashes, ReadGitLogRows, ReadGitLogUsers, RefreshGitLog, ShowGitLog, WatchGitLog,
};
use crate::wire;

values! {
    RefKind = GitRefKind {
        LocalBranch = LocalBranch,
        RemoteBranch = RemoteBranch,
        Tag = Tag,
    }
    GraphOptions = GitLogOrder {
        ByDate = ByDate,
        Topological = Topological,
        FirstParent = FirstParent,
    }
    EdgeKind = GitGraphEdgeKind {
        Usual = Usual,
        Dotted = Dotted,
        NotRead = NotRead,
    }
}

messages! {
    WatchGitLog = WatchGitLog { folder }
    GitLogState = GitLogState { number, reading, is_loading, error, refs, me, are_all_mine }
    LogRefs = GitLogRefs { refs, remotes, head, current_branch, rebased_branch }
    Ref = GitRef { name, kind, target, upstream }
    Person = GitPerson { name, email }
    RefreshGitLog = RefreshGitLog { folder }
    ShowGitLog = ShowGitLog { folder, query, wanted }
    GitLogRowsWanted = GitLogRowsWanted { least, most, kept, around }
    GitLogKept = GitLogKept { view, rows }
    KeptRows = GitLogKeptRows { ranges, others }
    GitLogView = GitLogView {
        number, reading, rows, graph_width, is_collapsible, can_request_more, stage, error, first, kept,
    }
    ReadGitLogRows = ReadGitLogRows { view, start, end }
    ChangeGitLogView = ChangeGitLogView { view, change, wanted }
    FindGitLogFragment = FindGitLogFragment { view, element }
    FindGitLogCommit = FindGitLogCommit { view, hash, is_start, or_before }
    ReadGitLogHashes = ReadGitLogHashes { view, rows }
    FollowGitLogRows = FollowGitLogRows { before, view, rows }
    ReadGitLogUsers = ReadGitLogUsers { folder }
}

wrapped! {
    Option<GitLogState> = WatchGitLogAnswer { state }
    u64 = RefreshGitLogAnswer { state }
    Vec<String> = GitLogFilterValues { values }
    Option<usize> = GitLogKeptRow { row }
    Option<GitLogView> = ShowGitLogAnswer { view }
    Option<GitLogRows> = ReadGitLogRowsAnswer { rows }
    ChangedGitLogView = ChangeGitLogViewAnswer { answer }
    Vec<Range<usize>> = FindGitLogFragmentAnswer { rows }
    Option<CommitPlace> = FindGitLogCommitAnswer { place }
    Vec<CommitHash> = GitLogHashes { hashes }
    Option<Vec<CommitHash>> = ReadGitLogHashesAnswer { hashes }
    Option<KeptRows> = FollowGitLogRowsAnswer { rows }
    Vec<String> = ReadGitLogUsersAnswer { names }
}

impl Field<wire::GitLogRange> for Range<usize> {
    fn into_wire(self) -> wire::GitLogRange {
        wire::GitLogRange { start: self.start.into_wire(), end: self.end.into_wire() }
    }

    fn from_wire(wire::GitLogRange { start, end }: wire::GitLogRange) -> Result<Self, Unknown> {
        Ok(read(start, "start")?..read(end, "end")?)
    }
}

impl Field<Vec<u8>> for CommitHash {
    fn into_wire(self) -> Vec<u8> {
        self.as_bytes().to_vec()
    }

    fn from_wire(wire: Vec<u8>) -> Result<Self, Unknown> {
        Self::from_bytes(&wire).ok_or(NOT_KNOWN)
    }
}

impl Field<u32> for CommitCount {
    fn into_wire(self) -> u32 {
        self.stage() as u32
    }

    fn from_wire(wire: u32) -> Result<Self, Unknown> {
        Ok(Self::of_stage(wire as usize))
    }
}

/// A local branch's upstream: its remote, and the branch with the remote's name.
impl Field<wire::GitUpstream> for (String, String) {
    fn into_wire(self) -> wire::GitUpstream {
        wire::GitUpstream { remote: self.0, branch: self.1 }
    }

    fn from_wire(wire::GitUpstream { remote, branch }: wire::GitUpstream) -> Result<Self, Unknown> {
        Ok((remote, branch))
    }
}

impl Field<Option<wire::GitLogQuery>> for LogQuery {
    fn into_wire(self) -> Option<wire::GitLogQuery> {
        let Self { text: AppliedText { text, is_regex, match_case }, filters, options, count, show_long_edges } = self;
        let Filters { branch, user, date, paths, root, no_merges } = filters;
        let DateFilter { after, before } = date.unwrap_or_default();
        Some(wire::GitLogQuery {
            text,
            is_regex,
            match_case,
            branches: branch.into_wire(),
            users: user.into_wire(),
            paths: paths.into_wire(),
            after,
            before,
            is_of_folder: root.is_some(),
            no_merges,
            order: options.into_wire(),
            stage: count.into_wire(),
            show_long_edges,
        })
    }

    fn from_wire(wire: Option<wire::GitLogQuery>) -> Result<Self, Unknown> {
        let wire = wire.ok_or(NOT_KNOWN)?;
        let date = DateFilter { after: wire.after, before: wire.before };
        Ok(Self {
            text: AppliedText { text: wire.text, is_regex: wire.is_regex, match_case: wire.match_case },
            filters: Filters {
                branch: read(wire.branches, "branches")?,
                user: read(wire.users, "users")?,
                date: Some(date).filter(|date| *date != DateFilter::default()),
                paths: read(wire.paths, "paths")?,
                // Which folder it is makes no difference to what shows.
                root: wire.is_of_folder.then(Default::default),
                no_merges: wire.no_merges,
            },
            options: read(wire.order, "order")?,
            count: read(wire.stage, "stage")?,
            show_long_edges: wire.show_long_edges,
        })
    }
}

/// Things that others refer to by their place among them.
struct Table<T> {
    all: Vec<T>,
    places: HashMap<T, u32>,
}

impl<T: Clone + Eq + Hash> Table<T> {
    fn new() -> Self {
        Self { all: Vec::new(), places: HashMap::new() }
    }

    fn place(&mut self, it: T) -> u32 {
        *self.places.entry(it).or_insert_with_key(|it| {
            self.all.push(it.clone());
            self.all.len() as u32 - 1
        })
    }
}

/// What is true of half an edge.
const DOWN: u32 = 1;
const ARROW: u32 = 2;
const TERMINAL: u32 = 4;

impl Field<wire::GitLogRows> for GitLogRows {
    fn into_wire(self) -> wire::GitLogRows {
        let (mut people, mut edges) = (Table::new(), Table::new());
        let rows = self.rows.into_iter().map(|row| {
            let LogRow { commit, graph: Row { node, node_color, edges: halves }, is_mine, is_on_current_branch, matches, links } = row;
            let halves = halves.into_iter().flat_map(|EdgeHalf { from, to, down, color, edge, arrow, terminal }| {
                let flags = [(down, DOWN), (arrow, ARROW), (terminal, TERMINAL)];
                let flags = flags.into_iter().filter(|(is_set, _)| *is_set).map(|(_, flag)| flag).sum();
                [edges.place((edge, color)), from as u32, to as u32, flags]
            });
            wire::GitLogRow {
                halves: halves.collect(),
                hash: commit.hash.into_wire(),
                parents: commit.parents as u32,
                author: people.place(commit.author),
                committer: people.place(commit.committer),
                author_time: commit.author_time,
                commit_time: commit.commit_time,
                subject: commit.subject,
                is_mine,
                is_on_current_branch,
                matches: matches.into_wire(),
                links: links
                    .into_iter()
                    .map(|(range, hash)| wire::GitLogLink { range: Some(range.into_wire()), hash: hash.into_wire() })
                    .collect(),
                node: node as u32,
                node_color,
            }
        });
        wire::GitLogRows {
            start: self.start.into_wire(),
            rows: rows.collect(),
            edges: edges.all.into_iter().map(|(edge, color)| wire::GitGraphEdge { color, ..edge.into_wire() }).collect(),
            people: people.all.into_wire(),
        }
    }

    fn from_wire(wire::GitLogRows { start, rows, edges, people }: wire::GitLogRows) -> Result<Self, Unknown> {
        let people: Vec<Person> = read(people, "people")?;
        let person = |place: u32| people.get(place as usize).cloned().ok_or(Unknown("people"));
        let edges: Vec<(Edge, i32)> =
            edges.into_iter().map(|edge| Ok((read(edge, "edges")?, edge.color))).collect::<Result<_, Unknown>>()?;
        let half = |half: &[u32]| {
            let [edge, from, to, flags] = half else { return Err(Unknown("halves")) };
            let (edge, color) = *edges.get(*edge as usize).ok_or(Unknown("edges"))?;
            let is = |flag| flags & flag != 0;
            Ok(EdgeHalf { from: *from as usize, to: *to as usize, down: is(DOWN), color, edge, arrow: is(ARROW), terminal: is(TERMINAL) })
        };
        let row = |row: wire::GitLogRow| {
            let link = |link: wire::GitLogLink| Ok((read(link.range.ok_or(Unknown("range"))?, "range")?, read(link.hash, "hash")?));
            let subject = row.subject;
            Ok(LogRow {
                graph: Row {
                    node: row.node as usize,
                    node_color: row.node_color,
                    edges: row.halves.chunks(4).map(half).collect::<Result<_, Unknown>>()?,
                },
                is_mine: row.is_mine,
                is_on_current_branch: row.is_on_current_branch,
                matches: read(row.matches, "matches")?,
                links: row.links.into_iter().map(link).collect::<Result<_, Unknown>>()?,
                commit: ShortCommit {
                    hash: read(row.hash, "hash")?,
                    parents: row.parents as usize,
                    author: person(row.author)?,
                    author_time: row.author_time,
                    committer: person(row.committer)?,
                    commit_time: row.commit_time,
                    subject,
                },
            })
        };
        Ok(Self { start: read(start, "start")?, rows: rows.into_iter().map(row).collect::<Result<_, Unknown>>()? })
    }
}

required!(GitLogRows = GitLogRows);

/// Without its color.
impl Field<wire::GitGraphEdge> for Edge {
    fn into_wire(self) -> wire::GitGraphEdge {
        wire::GitGraphEdge { up: self.up.into_wire(), down: self.down.into_wire(), kind: self.kind.into_wire(), color: 0 }
    }

    fn from_wire(wire: wire::GitGraphEdge) -> Result<Self, Unknown> {
        Ok(Self { up: read(wire.up, "up")?, down: read(wire.down, "down")?, kind: read(wire.kind, "kind")? })
    }
}

impl Field<wire::GitGraphElement> for GraphElement {
    fn into_wire(self) -> wire::GitGraphElement {
        use wire::git_graph_element::Element;
        let element = match self {
            Self::Node(row) => Element::Node(row.into_wire()),
            Self::Edge(edge) => Element::Edge(edge.into_wire()),
        };
        wire::GitGraphElement { element: Some(element) }
    }

    fn from_wire(wire::GitGraphElement { element }: wire::GitGraphElement) -> Result<Self, Unknown> {
        use wire::git_graph_element::Element;
        Ok(match element.ok_or(NOT_KNOWN)? {
            Element::Node(row) => Self::Node(Field::from_wire(row)?),
            Element::Edge(edge) => Self::Edge(Field::from_wire(edge)?),
        })
    }
}

required!(GraphElement = GitGraphElement);

impl Field<Option<wire::change_git_log_view::Change>> for GitLogViewChange {
    fn into_wire(self) -> Option<wire::change_git_log_view::Change> {
        use wire::change_git_log_view::Change;
        Some(match self {
            Self::Clicked(element) => Change::Clicked(element.into_wire()),
            Self::CollapseAll(is_collapsed) => Change::CollapseAll(is_collapsed),
            Self::LongEdges(are_shown) => Change::LongEdges(are_shown),
        })
    }

    fn from_wire(wire: Option<wire::change_git_log_view::Change>) -> Result<Self, Unknown> {
        use wire::change_git_log_view::Change;
        Ok(match wire.ok_or(NOT_KNOWN)? {
            Change::Clicked(element) => Self::Clicked(Field::from_wire(element)?),
            Change::CollapseAll(is_collapsed) => Self::CollapseAll(is_collapsed),
            Change::LongEdges(are_shown) => Self::LongEdges(are_shown),
        })
    }
}

impl Field<Option<wire::change_git_log_view_answer::Answer>> for ChangedGitLogView {
    fn into_wire(self) -> Option<wire::change_git_log_view_answer::Answer> {
        use wire::change_git_log_view_answer::Answer;
        Some(match self {
            Self::View(view) => Answer::View(view.into_wire()),
            Self::Unchanged => Answer::Unchanged(wire::GitLogUnchanged {}),
            Self::Gone => Answer::Gone(wire::GitLogViewGone {}),
        })
    }

    fn from_wire(wire: Option<wire::change_git_log_view_answer::Answer>) -> Result<Self, Unknown> {
        use wire::change_git_log_view_answer::Answer;
        Ok(match wire.ok_or(NOT_KNOWN)? {
            Answer::View(view) => Self::View(Field::from_wire(view)?),
            Answer::Unchanged(wire::GitLogUnchanged {}) => Self::Unchanged,
            Answer::Gone(wire::GitLogViewGone {}) => Self::Gone,
        })
    }
}

/// None once the view is gone.
impl Field<Option<wire::find_git_log_commit_answer::Place>> for Option<CommitPlace> {
    fn into_wire(self) -> Option<wire::find_git_log_commit_answer::Place> {
        use wire::find_git_log_commit_answer::Place;
        Some(match self {
            None => Place::Gone(wire::GitLogViewGone {}),
            Some(CommitPlace::Row(row)) => Place::Row(row.into_wire()),
            Some(CommitPlace::Collapsed(hash)) => Place::Collapsed(hash.into_wire()),
            Some(CommitPlace::FilteredOut(hash)) => Place::FilteredOut(hash.into_wire()),
            Some(CommitPlace::Unknown) => Place::Unknown(wire::GitCommitUnknown {}),
        })
    }

    fn from_wire(wire: Option<wire::find_git_log_commit_answer::Place>) -> Result<Self, Unknown> {
        use wire::find_git_log_commit_answer::Place;
        Ok(match wire.ok_or(NOT_KNOWN)? {
            Place::Gone(wire::GitLogViewGone {}) => None,
            Place::Row(row) => Some(CommitPlace::Row(Field::from_wire(row)?)),
            Place::Collapsed(hash) => Some(CommitPlace::Collapsed(Field::from_wire(hash)?)),
            Place::FilteredOut(hash) => Some(CommitPlace::FilteredOut(Field::from_wire(hash)?)),
            Place::Unknown(wire::GitCommitUnknown {}) => Some(CommitPlace::Unknown),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(text: &str) -> CommitHash {
        CommitHash::parse(text).unwrap()
    }

    #[test]
    fn queries_arrive_as_they_were_sent() {
        let values = |values: &[&str]| Some(values.iter().map(|value| value.to_string()).collect());
        let filters = Filters {
            branch: values(&["main", "-side"]),
            user: values(&[]),
            date: Some(DateFilter { after: Some(-1), before: None }),
            paths: values(&["src/"]),
            root: Some(Default::default()),
            no_merges: true,
        };
        let query = LogQuery {
            text: AppliedText { text: "fix".into(), is_regex: true, match_case: false },
            filters,
            options: GraphOptions::FirstParent,
            count: CommitCount::of_stage(2),
            show_long_edges: true,
        };
        for query in [query, LogQuery::default()] {
            assert_eq!(LogQuery::from_wire(query.clone().into_wire()), Ok(query));
        }
        let unknown = LogQuery::from_wire(Some(wire::GitLogQuery { order: 9, ..Default::default() }));
        assert_eq!(unknown, Err(Unknown("order")));
    }

    #[test]
    fn rows_arrive_as_they_were_sent() {
        let person = |name: &str| Person { name: name.into(), email: format!("{name}@example.com") };
        let edge = |up, down, kind| Edge { up, down, kind };
        let half = |edge, to, down, arrow, terminal| EdgeHalf { from: 1, to, down, color: -7, edge, arrow, terminal };
        let long = edge(3, 500, EdgeKind::Usual);
        let row = |graph: Row, author: &str| LogRow {
            commit: ShortCommit {
                hash: hash("12ab"),
                parents: 2,
                author: person(author),
                author_time: -5,
                committer: person("ann"),
                commit_time: 1_700_000_000,
                subject: "fixup! it".into(),
            },
            graph,
            is_mine: true,
            is_on_current_branch: false,
            matches: vec![0..2, 7..9],
            links: vec![(0..6, hash("34cd"))],
        };
        let halves = vec![half(long, 0, true, false, false), half(long, 1, false, true, true)];
        let first = row(Row { node: 0, node_color: 9, edges: halves }, "bob");
        let second = row(Row { node: 2, node_color: 0, edges: vec![half(long, 3, true, true, false)] }, "ann");
        let rows = GitLogRows { start: 40, rows: vec![first, second] };
        let wire: wire::GitLogRows = rows.clone().into_wire();
        assert_eq!((wire.edges.len(), wire.people.len()), (1, 2), "each is told once");
        assert_eq!(GitLogRows::from_wire(wire.clone()), Ok(rows));
        assert_eq!(GitLogRows::from_wire(wire::GitLogRows { edges: Vec::new(), ..wire.clone() }), Err(Unknown("edges")));
        assert_eq!(GitLogRows::from_wire(wire::GitLogRows { people: Vec::new(), ..wire }), Err(Unknown("people")));
    }

    #[test]
    fn places_and_elements_arrive_as_they_were_sent() {
        let places = [
            None,
            Some(CommitPlace::Row(0)),
            Some(CommitPlace::Collapsed(hash("12"))),
            Some(CommitPlace::FilteredOut(hash("34"))),
            Some(CommitPlace::Unknown),
        ];
        for place in places {
            assert_eq!(Option::<CommitPlace>::from_wire(wire::FindGitLogCommitAnswer { place: place.into_wire() }), Ok(place));
        }
        let edge = Edge { up: 0, down: 1, kind: EdgeKind::NotRead };
        for what in [
            GitLogViewChange::Clicked(GraphElement::Edge(edge)),
            GitLogViewChange::Clicked(GraphElement::Node(0)),
            GitLogViewChange::CollapseAll(false),
            GitLogViewChange::LongEdges(true),
        ] {
            assert_eq!(GitLogViewChange::from_wire(what.into_wire()), Ok(what));
        }
        let kept = KeptRows { ranges: vec![0..3, 5..6], others: vec![None, Some(0)] };
        let wire: wire::GitLogKeptRows = kept.clone().into_wire();
        assert_eq!(KeptRows::from_wire(wire), Ok(kept));
    }
}
