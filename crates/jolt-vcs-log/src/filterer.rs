// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/VcsLogFiltererImpl.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/visible/CommitCountStage.kt

//! Which commits the log's filters let through. Branches, users and dates are told by the graph in memory. The messages of all
//! commits and what they changed aren't there: git looks for these, for few commits at first and for more as they are asked for.

use std::collections::HashSet;
use std::sync::Arc;

use jolt_git::{LogQuery, Progress, QueryText, RefKind, Repository};

use crate::filters::{self, BranchFilter, DateFilter, Filters};
use crate::permanent_graph::{GraphOptions, PermanentGraph};
use crate::text_filter::{self, TextFilter};
use crate::users::{User, UserResolver};
use crate::whole_log::WholeLog;

/// The text filter with its options.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppliedText {
    pub text: String,
    pub is_regex: bool,
    pub match_case: bool,
}

impl AppliedText {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }

    fn query(&self) -> QueryText {
        let is_regex = matches!(self.filter(), TextFilter::Regex(_));
        QueryText { text: self.text.clone(), is_regex, match_case: self.match_case }
    }

    fn filter(&self) -> TextFilter {
        TextFilter::from_pattern(&self.text, self.is_regex, self.match_case)
    }
}

/// How many commits are looked for (`CommitCountStage`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommitCount(usize);

impl CommitCount {
    /// `INITIAL`.
    const STAGES: [usize; 4] = [5, 100, 2000, usize::MAX];

    fn count(self) -> usize {
        Self::STAGES[self.0]
    }

    fn is_initial(self) -> bool {
        self.0 == 0
    }

    pub fn next(self) -> Self {
        Self::of_stage(self.0 + 1)
    }

    /// Its place among the stages, from few commits to all.
    pub fn stage(self) -> usize {
        self.0
    }

    pub fn of_stage(stage: usize) -> Self {
        Self(stage.min(Self::STAGES.len() - 1))
    }
}

/// What to filter, and by what.
#[derive(Clone)]
pub struct LogFilterer {
    pub log: WholeLog,
    pub repository: Option<Repository>,
    pub me: Option<User>,
    pub text: AppliedText,
    pub filters: Filters,
    pub options: GraphOptions,
    pub count: CommitCount,
}

/// What is left of the log.
#[derive(Default)]
pub struct Filtered {
    pub log: WholeLog,
    /// The filters that it is left by.
    pub text: AppliedText,
    pub filters: Filters,
    pub options: GraphOptions,
    /// All commits in the order they show in.
    pub graph: Arc<PermanentGraph>,
    /// The rows there of the commits left, unless all are.
    pub rows: Option<Vec<u32>>,
    /// Whose matches in subjects the table highlights.
    pub highlight: Option<TextFilter>,
    /// Whether there may be more (`VisiblePack.getCanRequestMore`), and how many were looked for.
    pub can_request_more: bool,
    pub count: CommitCount,
    /// Why git didn't tell (`ErrorVisiblePack`).
    pub error: Option<String>,
}

impl Filtered {
    pub fn has_filters(&self) -> bool {
        !self.text.is_empty() || !self.filters.is_empty()
    }

    /// The commits filtered by branches alone (`VisiblePackBuilder` matches no commits), so the graph is `CollapsedController`'s,
    /// whose clicks collapse; other filters make it `FilteredController`'s, which takes no actions, and so does First Parent.
    pub fn is_collapsible(&self) -> bool {
        self.options != GraphOptions::FirstParent && self.text.is_empty() && Filters { branch: None, ..self.filters.clone() }.is_empty()
    }
}

struct Found {
    rows: Vec<u32>,
    can_request_more: bool,
    count: CommitCount,
}

impl Found {
    fn all(rows: Vec<u32>, count: CommitCount) -> Self {
        Self { rows, can_request_more: false, count }
    }
}

impl LogFilterer {
    /// Whether it takes no time.
    pub fn is_in_memory(&self) -> bool {
        self.filters.paths.is_none()
            && (self.text.is_empty() || self.log.has_all_messages())
            && (self.options != GraphOptions::Topological || self.log.graph.is_sorted())
    }

    /// The commits that the filters let through; none once `progress` is cancelled.
    pub fn filter(self, progress: &Progress) -> Option<Filtered> {
        let has_text = !self.text.is_empty();
        if !has_text && self.filters.is_empty() {
            let (graph, rows) = self.shown(None, None);
            let Self { log, options, count, .. } = self;
            return Some(Filtered { log, options, graph, rows, count, ..Filtered::default() }).filter(|_| !progress.is_cancelled());
        }
        let mut heads = None;
        let mut highlight = has_text.then(|| self.text.filter());
        let mut found = Ok(None);
        // Hashes show whether they match other filters or not.
        if let Some(hashes) = text_filter::hashes(&self.text.text).filter(|_| has_text) {
            found = self.by_hashes(&hashes, progress);
            if !matches!(found, Ok(None)) {
                highlight = Some(TextFilter::from_patterns(hashes));
            }
        }
        if matches!(found, Ok(None)) && !progress.is_cancelled() {
            let others = OtherFilters::new(&self);
            heads = others.heads(&self);
            found = self.by_details(highlight.as_ref(), has_text.then(|| self.text.query()), &others, progress);
        }
        if progress.is_cancelled() {
            return None;
        }
        let (found, error) = match found {
            Ok(found) => (found, None),
            Err(error) => (None, Some(error.presentable())),
        };
        let Found { rows, can_request_more, count } = found.unwrap_or_else(|| Found::all(Vec::new(), self.count));
        let (graph, rows) = self.shown(Some(rows), heads);
        let Self { log, text, filters, options, .. } = self;
        Some(Filtered { log, text, filters, options, graph, rows, highlight, can_request_more, count, error })
            .filter(|_| !progress.is_cancelled())
    }

    /// The commits in the order they show in, and which of them do, of those in `rows` or of all (`createFilteredController`).
    /// `heads` are the rows that the branches shown start from, unless all do.
    fn shown(&self, rows: Option<Vec<u32>>, heads: Option<Vec<usize>>) -> (Arc<PermanentGraph>, Option<Vec<u32>>) {
        let graph = &self.log.graph;
        match self.options {
            GraphOptions::ByDate => (graph.clone(), rows),
            GraphOptions::Topological => {
                let sorted = graph.topological();
                let place = |row: u32| sorted.find(&graph.hash(row as usize)).map(|row| row as u32);
                let rows = rows.map(|rows| {
                    let mut rows: Vec<u32> = rows.into_iter().filter_map(place).collect();
                    rows.sort_unstable();
                    rows
                });
                (sorted.clone(), rows)
            }
            GraphOptions::FirstParent => {
                let is_shown = graph.first_parents(heads);
                let rows = rows.unwrap_or_else(|| (0..graph.len() as u32).collect());
                (graph.clone(), Some(rows.into_iter().filter(|row| is_shown[*row as usize]).collect()))
            }
        }
    }

    /// `applyHashFilter`: the commits whose hashes start so, then with them those whose messages have one of these.
    fn by_hashes(&self, hashes: &[String], progress: &Progress) -> jolt_git::Result<Option<Found>> {
        let graph = &self.log.graph;
        let starts = |row: &u32| hashes.iter().any(|start| graph.hash(*row as usize).starts_with(start));
        let named: Vec<u32> = (0..graph.len() as u32).filter(starts).collect();
        if self.count.is_initial() && !self.log.has_all_messages() {
            return Ok((!named.is_empty()).then(|| Found { rows: named, can_request_more: true, count: self.count.next() }));
        }
        let query = QueryText { text: hashes.join("|"), is_regex: hashes.len() > 1, match_case: false };
        let all = OtherFilters::default();
        let Some(mut found) = self.by_details(Some(&TextFilter::from_patterns(hashes.to_vec())), Some(query), &all, progress)? else {
            return Ok(None);
        };
        found.rows.extend(named);
        found.rows.sort_unstable();
        found.rows.dedup();
        Ok((!found.rows.is_empty()).then_some(found))
    }

    /// `filterByDetails`: what `text` and the `others` let through, and the Paths filter if they are of it.
    fn by_details(
        &self,
        text: Option<&TextFilter>,
        query: Option<QueryText>,
        others: &OtherFilters,
        progress: &Progress,
    ) -> jolt_git::Result<Option<Found>> {
        let graph = &self.log.graph;
        let rows = || (0..graph.len() as u32).filter(|row| others.match_row(graph, *row as usize));
        let paths = self.filters.paths.as_ref().filter(|_| others.are_set);
        if paths.is_none() {
            let Some(text) = text else { return Ok(Some(Found::all(rows().collect(), self.count))) };
            if self.log.has_all_messages() {
                let matches = |row: &u32| self.message_matches(text, *row).unwrap_or(false);
                return Ok(Some(Found::all(rows().filter(matches).collect(), self.count)));
            }
        }
        let mut count = self.count;
        if count.is_initial() {
            // `filterDetailsInMemory`, which doesn't know what commits changed.
            if let (Some(text), None) = (text, paths) {
                // Up to the first one that isn't known.
                let known = (0..graph.len() as u32).map_while(|row| Some((row, self.message_matches(text, row)?)));
                let matching = known.filter(|(row, matches)| *matches && others.match_row(graph, *row as usize));
                let rows: Vec<u32> = matching.map(|(row, _)| row).collect();
                if rows.len() >= count.count() {
                    return Ok(Some(Found { rows, can_request_more: true, count }));
                }
            }
            count = count.next();
        }
        let Some(repository) = &self.repository else { return Ok(None) };
        let Some((starts, mut is_exact)) = others.starts(graph) else { return Ok(Some(Found::all(Vec::new(), count))) };
        let authors = others.authors(graph).filter(|_| !query.as_ref().is_some_and(|query| query.match_case));
        is_exact &= others.users.is_none() || authors.is_some();
        // No more than can be shown.
        let limit = count.count().min(graph.len());
        let query = LogQuery {
            starts,
            after: others.date.and_then(|date| date.after),
            before: others.date.and_then(|date| date.before),
            text: query,
            authors: authors.unwrap_or_default(),
            paths: paths.into_iter().flatten().map(|path| filters::plain_path(path).to_owned()).collect(),
            limit: is_exact.then_some(limit + 1),
            first_parents: self.options == GraphOptions::FirstParent,
            no_merges: others.no_merges,
        };
        let Some(hashes) = repository.find_commits(&query, progress)? else { return Ok(None) };
        let can_request_more = is_exact && hashes.len() > limit;
        let mut rows: Vec<u32> =
            hashes.iter().filter_map(|hash| graph.find(hash)).filter(|row| others.match_row(graph, *row)).map(|row| row as u32).collect();
        rows.sort_unstable();
        rows.dedup();
        Ok(Some(Found { rows, can_request_more, count }))
    }

    /// Whether a commit's message has a text, if it is known.
    fn message_matches(&self, text: &TextFilter, row: u32) -> Option<bool> {
        Some(text.matches(&self.log.known.get(&self.log.graph.hash(row as usize))?.message))
    }
}

/// The filters that the graph in memory is enough for.
#[derive(Default)]
struct OtherFilters {
    /// Whether they are the log's, and not none for commits told by their hashes.
    are_set: bool,
    branches: Option<Branches>,
    /// Which of the graph's users are let through.
    users: Option<Vec<bool>>,
    date: Option<DateFilter>,
    no_merges: bool,
}

/// What the Branch filter shows: the commits that `heads` lead to, and those that the ends of ranges do and their starts don't.
struct Branches {
    heads: Vec<usize>,
    ranges: Vec<(Option<usize>, Option<usize>)>,
    reached: Vec<bool>,
}

impl OtherFilters {
    fn new(filterer: &LogFilterer) -> Self {
        let LogFilterer { log, me, filters, .. } = filterer;
        let users = filters.user.as_ref().map(|values| {
            let matches = UserResolver::new(&log.users(), me.clone()).matching(values);
            log.graph.users().iter().map(matches).collect()
        });
        let branches = filters.branch.as_ref().map(|values| Branches::new(values, log));
        Self { are_set: true, branches, users, date: filters.date, no_merges: filters.no_merges }
    }

    /// `getMatchingHeads`: what shows starts from there. With ranges the commits that the Branch filter lets through are told one
    /// by one, and so are those of the Paths filter.
    fn heads(&self, filterer: &LogFilterer) -> Option<Vec<usize>> {
        let LogFilterer { log: WholeLog { graph, refs, .. }, filters, .. } = filterer;
        match &self.branches {
            Some(branches) if branches.ranges.is_empty() => return Some(branches.heads.clone()),
            None if filters.paths.is_none() => return None,
            _ => {}
        }
        let targets = refs.refs.iter().map(|r| r.target.as_str()).chain(refs.head.as_deref());
        Some(targets.filter_map(|hash| graph.row_of(hash)).collect())
    }

    fn match_row(&self, graph: &PermanentGraph, row: usize) -> bool {
        self.branches.as_ref().is_none_or(|branches| branches.reached[row])
            && self.users.as_ref().is_none_or(|users| users[graph.author(row)])
            && self.date.is_none_or(|date| date.matches(graph.time(row)))
            && !(self.no_merges && !graph.is_no_merge(row))
    }

    /// What git is to start from, all references if nothing is told, and whether that leads to nothing else than what
    /// is let through. None if nothing is.
    fn starts(&self, graph: &PermanentGraph) -> Option<(Vec<String>, bool)> {
        // Longer commands may be too long for the system.
        const MOST: usize = 200;
        let Some(branches) = &self.branches else { return Some((Vec::new(), true)) };
        let hash = |row: usize| graph.hash(row).to_string();
        if let ([], [(from, Some(to))]) = (branches.heads.as_slice(), branches.ranges.as_slice()) {
            let range = from.map_or_else(|| hash(*to), |from| format!("{}..{}", hash(from), hash(*to)));
            return Some((vec![range], true));
        }
        let starts: HashSet<usize> = branches.heads.iter().copied().chain(branches.ranges.iter().filter_map(|(_, to)| *to)).collect();
        match starts.len() {
            0 => None,
            count if count > MOST => Some((Vec::new(), false)),
            _ => Some((starts.into_iter().map(hash).collect(), branches.ranges.is_empty())),
        }
    }

    /// The names and emails of the authors, unless they are too many.
    fn authors(&self, graph: &PermanentGraph) -> Option<Vec<(String, String)>> {
        const MOST: usize = 50;
        let users = graph.users().iter().zip(self.users.as_ref()?).filter(|(_, matches)| **matches).map(|(user, _)| user);
        let users: HashSet<&User> = users.collect();
        (1..=MOST).contains(&users.len()).then(|| users.into_iter().map(|user| (user.name.clone(), user.email.clone())).collect())
    }
}

impl Branches {
    /// `getMatchingHeads`, with the revision and range filters.
    fn new(values: &[String], log: &WholeLog) -> Self {
        let (graph, refs) = (&log.graph, &log.refs.refs);
        let head = log.refs.head.as_deref().and_then(|hash| graph.row_of(hash));
        // A ref or a hash to its row (`VcsLogRefs`, `findCommitId`).
        let resolve = |name: &str| -> Option<usize> {
            if name == "HEAD" {
                return head;
            }
            let branch = refs.iter().find(|r| r.name == name && r.kind != RefKind::Tag);
            let named = branch.or_else(|| refs.iter().find(|r| r.name == name));
            named.and_then(|r| graph.row_of(&r.target)).or_else(|| graph.row_of(name))
        };
        let filter = BranchFilter::new(values, &filters::branch_names(refs));
        let mut heads: Vec<usize> = Vec::new();
        if filter.has_branches() {
            heads.extend(head.filter(|_| filter.matches("HEAD")));
            let matching = refs.iter().filter(|r| r.kind != RefKind::Tag && filter.matches(&r.name));
            heads.extend(matching.filter_map(|r| graph.row_of(&r.target)));
        }
        heads.extend(filter.revisions.iter().filter_map(|hash| graph.row_of(hash)));
        let mut reached = graph.reached_from(heads.iter().copied());
        // `VcsLogRangeFilter`: what the range's end reaches and its start doesn't.
        let ranges: Vec<_> = filter.ranges.iter().map(|(from, to)| (resolve(from), resolve(to))).collect();
        for (from, to) in &ranges {
            let (from, to) = (graph.reached_from(*from), graph.reached_from(*to));
            for row in 0..reached.len() {
                reached[row] |= to[row] && !from[row];
            }
        }
        Self { heads, ranges, reached }
    }
}

#[cfg(test)]
mod tests {
    use jolt_git::Commit;

    use super::*;
    use crate::known_commits::KnownCommits;
    use crate::test_support::{git, repository};

    /// Twelve commits on two branches by two people, two of which change `kept`; as many as `known` have their messages in memory.
    fn log(known: usize) -> (tempfile::TempDir, Repository, WholeLog) {
        let (folder, repository) = repository(&[("a", "one\n")]);
        let path = folder.path();
        let commit = |number: usize, message: &str| {
            let date = format!("{} +0000", 1_700_000_000 + number * 100);
            if number % 5 == 0 {
                std::fs::write(path.join("kept"), message).unwrap();
                git(path, &["add", "-A"]);
            }
            let (name, email) = if number % 3 == 0 { ("Ann B.", "Ann@Example.com") } else { ("Bob", "bob@example.com") };
            let output = std::process::Command::new("git")
                .current_dir(path)
                .envs([("GIT_COMMITTER_DATE", &date), ("GIT_AUTHOR_DATE", &date)])
                .args(["-c", &format!("user.name={name}"), "-c", &format!("user.email={email}")])
                .args(["commit", "-q", "--allow-empty", "-m", message])
                .output()
                .unwrap();
            assert!(output.status.success());
        };
        (1..=6).for_each(|number| commit(number, &format!("Main {number}\n\nThe body (of {number})")));
        git(path, &["checkout", "-q", "-b", "side", "HEAD~3"]);
        (7..=9).for_each(|number| commit(number, &format!("Side {number}")));
        git(path, &["checkout", "-q", "main"]);
        let mentioned = git(path, &["rev-parse", "side"]);
        commit(10, &format!("Main 10 is about {}", &mentioned[..8]));
        commit(11, "Main 11");
        let mut log = WholeLog::default().read_whole(&repository).unwrap();
        log.known = KnownCommits::new(repository.recent_commits(100).unwrap().commits.into_iter().take(known).collect());
        (folder, repository, log)
    }

    fn filterer(log: &WholeLog, repository: &Repository) -> LogFilterer {
        LogFilterer {
            log: log.clone(),
            repository: Some(repository.clone()),
            me: Some(User::new("Bob", "bob@example.com")),
            text: AppliedText::default(),
            filters: Filters::default(),
            options: GraphOptions::default(),
            count: CommitCount::default(),
        }
    }

    fn text(text: &str, is_regex: bool, match_case: bool) -> AppliedText {
        AppliedText { text: text.to_owned(), is_regex, match_case }
    }

    /// The first two words of the commits found, and whether there may be more.
    fn found(filterer: LogFilterer, all: &[Commit]) -> (Vec<String>, bool) {
        let filtered = filterer.filter(&Progress::default()).unwrap();
        assert_eq!(filtered.error, None);
        let rows = filtered.rows.unwrap_or_else(|| (0..filtered.graph.len() as u32).collect());
        let hash = |row: u32| filtered.graph.hash(row as usize).to_string();
        let commit = |hash: String| all.iter().find(|commit| commit.hash == hash).unwrap();
        let name = |commit: &Commit| commit.subject.split(' ').take(2).collect::<Vec<_>>().join(" ");
        (rows.into_iter().map(|row| name(commit(hash(row)))).collect(), filtered.can_request_more)
    }

    #[test]
    fn git_finds_what_is_found_in_memory() {
        let (_folder, repository, in_memory) = log(100);
        let mut with_git = in_memory.clone();
        with_git.known = KnownCommits::default();
        let all = repository.recent_commits(100).unwrap().commits;
        assert!(in_memory.has_all_messages() && !with_git.has_all_messages());
        let date = |after: Option<i64>, before: Option<i64>| {
            let time = |number: i64| (1_700_000_000 + number * 100) * 1000;
            Some(DateFilter { after: after.map(time), before: before.map(time) })
        };
        let one = |value: &str| Some(vec![value.to_owned()]);
        let side = git(repository.root(), &["rev-parse", "side"]).trim().to_owned();
        let none = Filters::default;
        let cases: Vec<(AppliedText, Filters, Vec<&str>)> = vec![
            (text("side", false, false), none(), vec!["Side 9", "Side 8", "Side 7"]),
            (text("side", false, true), none(), vec![]),
            (text("(of 2)", false, false), none(), vec!["Main 2"]),
            (text("^main (2|3)$", true, false), none(), vec!["Main 3", "Main 2"]),
            (text("BODY", false, false), Filters { user: one("ann b."), ..none() }, vec!["Main 6", "Main 3"]),
            (text("body", false, true), Filters { user: one("ann b."), ..none() }, vec!["Main 6", "Main 3"]),
            (text("a", false, false), Filters { user: one(filters::ME), date: date(Some(9), None), ..none() }, vec!["Main 11", "Main 10"]),
            (text("a", false, false), Filters { user: one("nobody"), ..none() }, vec![]),
            (
                text("i", false, false),
                Filters { branch: one("side"), date: date(Some(1), Some(8)), ..none() },
                vec!["Side 7", "Main 3", "Main 2"],
            ),
            (text("i", false, false), Filters { branch: one("main..side"), ..none() }, vec!["Side 9", "Side 8", "Side 7"]),
            (
                text("i", false, false),
                Filters { branch: Some(vec!["main..side".into(), side.clone()]), date: date(None, Some(3)), ..none() },
                vec!["Main 2", "Main 1"],
            ),
            (text("i", false, false), Filters { branch: one("gone"), ..none() }, vec![]),
            // By a hash, whatever the other filters say, and with those that mention it.
            (text(&side[..8].to_uppercase(), false, false), Filters { branch: one("main"), ..none() }, vec!["Main 10", "Side 9"]),
            (text("abcdef0123", false, false), none(), vec![]),
        ];
        for (text, filters, expected) in cases {
            let of =
                |log: &WholeLog, count| LogFilterer { text: text.clone(), filters: filters.clone(), count, ..filterer(log, &repository) };
            assert_eq!(
                found(of(&in_memory, CommitCount::default()), &all),
                (expected.iter().map(|it| it.to_string()).collect(), false),
                "{text:?}"
            );
            let from_git = found(of(&with_git, CommitCount::default().next()), &all);
            assert_eq!(from_git, (expected.iter().map(|it| it.to_string()).collect(), false), "{text:?} {filters:?}");
        }
        // Without a text and paths nothing has to be asked.
        let by_user = Filters { user: one("ann b."), ..none() };
        let filterer = LogFilterer { filters: by_user, repository: None, ..filterer(&with_git, &repository) };
        assert!(filterer.is_in_memory());
        assert_eq!(found(filterer, &all).0, ["Side 9", "Main 6", "Main 3"]);
    }

    #[test]
    fn paths_are_asked_for() {
        let (_folder, repository, log) = log(100);
        let all = repository.recent_commits(100).unwrap().commits;
        let paths = |paths: &[&str]| Some(paths.iter().map(|path| path.to_string()).collect());
        let filters = |filters: Filters| LogFilterer { filters, ..filterer(&log, &repository) };
        assert!(!filters(Filters { paths: paths(&["kept"]), ..Filters::default() }).is_in_memory());
        assert_eq!(found(filters(Filters { paths: paths(&["kept"]), ..Filters::default() }), &all).0, ["Main 10", "Main 5"]);
        let of_side = Filters { paths: paths(&["kept", "gone/"]), branch: Some(vec!["side".into()]), ..Filters::default() };
        assert_eq!(found(filters(of_side), &all).0, [""; 0]);
        let with_text =
            LogFilterer { text: text("body", false, false), ..filters(Filters { paths: paths(&["kept"]), ..Filters::default() }) };
        assert_eq!(found(with_text, &all).0, ["Main 5"]);
    }

    #[test]
    fn options_change_what_shows() {
        let (folder, repository, _) = log(0);
        let path = folder.path();
        git(path, &["merge", "-q", "--no-ff", "-m", "Merge side", "side"]);
        let read = |known: usize| {
            let mut log = WholeLog::default().read_whole(&repository).unwrap();
            log.known = KnownCommits::new(repository.recent_commits(100).unwrap().commits.into_iter().take(known).collect());
            log
        };
        let all = repository.recent_commits(100).unwrap().commits;
        let one = |value: &str| Some(vec![value.to_owned()]);
        let range = format!("{}..side", git(path, &["rev-parse", "main~1"]).trim());
        let (no_filter, no_merges) = (Filters::default(), Filters { no_merges: true, ..Filters::default() });
        let main = ["Main 11", "Main 10", "Main 6", "Main 5", "Main 4"];
        let (side, before) = (["Side 9", "Side 8", "Side 7"], ["Main 3", "Main 2", "Main 1", "first"]);
        let cases: Vec<(GraphOptions, &str, Filters, Vec<&str>)> = vec![
            (GraphOptions::ByDate, "", no_filter.clone(), [&["Merge side"], &main[..2], &side, &main[2..], &before].concat()),
            (GraphOptions::ByDate, "", no_merges.clone(), [&main[..2], &side, &main[2..], &before].concat()),
            (GraphOptions::Topological, "", no_filter.clone(), [&["Merge side"], &side[..], &main, &before].concat()),
            (GraphOptions::Topological, "main 1", no_merges.clone(), vec!["Main 11", "Main 10", "Main 1"]),
            // The merged branch shows as it still is there.
            (GraphOptions::FirstParent, "", no_filter.clone(), [&["Merge side"], &main[..2], &side, &main[2..], &before].concat()),
            (
                GraphOptions::FirstParent,
                "",
                Filters { branch: one("main"), ..no_filter.clone() },
                [&["Merge side"], &main[..], &before].concat(),
            ),
            (GraphOptions::FirstParent, "", Filters { branch: one("main"), ..no_merges.clone() }, [&main[..], &before].concat()),
            (GraphOptions::FirstParent, "", Filters { branch: one("side"), ..no_filter.clone() }, [&side[..], &before].concat()),
            // Beside a range all branches are followed.
            (GraphOptions::FirstParent, "", Filters { branch: one(&range), ..no_filter.clone() }, side.to_vec()),
            (GraphOptions::FirstParent, "side", no_merges, side.to_vec()),
            (GraphOptions::FirstParent, "", Filters { paths: one("kept"), ..no_filter }, vec!["Main 10", "Main 5"]),
        ];
        for (options, words, filters, expected) in cases {
            for log in [read(100), read(0)] {
                let count = CommitCount::default().next();
                let text = text(words, false, false);
                let of = LogFilterer { text, filters: filters.clone(), options, count, ..filterer(&log, &repository) };
                assert_eq!(found(of, &all), (expected.iter().map(|it| it.to_string()).collect(), false), "{options:?} {words} {filters:?}");
            }
        }
        // The order is worked out once.
        let log = read(100);
        let sorted = || LogFilterer { options: GraphOptions::Topological, ..filterer(&log, &repository) };
        assert!(!sorted().is_in_memory());
        sorted().filter(&Progress::default());
        assert!(sorted().is_in_memory());
    }

    #[test]
    fn more_is_looked_for_in_stages() {
        let (_folder, repository, log) = log(9);
        let all = repository.recent_commits(100).unwrap().commits;
        let of = |words: &str, count| LogFilterer { text: text(words, false, false), count, ..filterer(&log, &repository) };
        let initial = CommitCount::default();
        // The nine last commits are in memory, with enough that match.
        let (first, may_be_more) = found(of("main", initial), &all);
        assert_eq!(
            (first, may_be_more),
            (["Main 11", "Main 10", "Main 6", "Main 5", "Main 4", "Main 3"].map(str::to_owned).to_vec(), true)
        );
        let (more, may_be_more) = found(of("main", initial.next()), &all);
        assert_eq!((more.len(), may_be_more), (8, false));
        // Too few there: git is asked at once.
        let filtered = of("main 1", initial).filter(&Progress::default()).unwrap();
        assert_eq!((filtered.rows.unwrap().len(), filtered.can_request_more, filtered.count), (3, false, initial.next()));
        // A commit by its hash, then those that mention it.
        let side = git(repository.root(), &["rev-parse", "side"]);
        assert_eq!(found(of(&side[..8], initial), &all), (vec!["Side 9".to_owned()], true));
        assert_eq!(found(of(&side[..8], initial.next()), &all), (["Main 10", "Side 9"].map(str::to_owned).to_vec(), false));

        assert_eq!(
            [initial, initial.next(), initial.next().next(), initial.next().next().next().next()].map(CommitCount::count),
            CommitCount::STAGES
        );
        let cancelled = Progress::default();
        cancelled.cancel();
        assert!(of("main 1", initial).filter(&cancelled).is_none());
    }

    #[test]
    fn git_may_not_understand_an_expression() {
        let (_folder, repository, log) = log(0);
        // Fine for the check in memory, but not for git.
        let filterer = LogFilterer { text: text(r"(?:main)", true, false), ..filterer(&log, &repository) };
        let filtered = filterer.filter(&Progress::default()).unwrap();
        assert!(filtered.error.is_some(), "{:?}", filtered.rows);
        assert_eq!(filtered.rows.map(|rows| rows.len()), Some(0));
    }
}
