//! The logs of repositories. Each is read for the first Jolt that watches it, and forgotten with the last. What tables show of it
//! are views, which tables ask for rows.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use jolt_git::{Commit, CommitHash, Progress, Repository};
use jolt_protocol::{
    ChangeGitLogView, ChangedGitLogView, CheckGitLinearHistory, FindGitLogCommit, FindGitLogFragment, FollowGitLogRows, GitFileHistory,
    GitLogRows, GitLogRowsWanted, GitLogState, GitLogView, GitLogViewChange, ReadGitCommits, ReadGitContainingBranches, ReadGitFileHistory,
    ReadGitLogHashes, ReadGitLogRows, ReadGitLogUsers, RefreshGitLog, ShowGitLog, Updates, WatchGitLog, WorkerPath,
};
use jolt_vcs_log::users::user_names;
use jolt_vcs_log::{
    CommitPlace, HistoryError, KeptRows, LogRefs, NotLinear, Person, Read, ShownCommits, ShownHistory, ShownLog, User, Users, WholeLog,
    ranges, read_all, read_recent,
};

use crate::git::repository;

/// How many views of a repository's log are kept, those used last. Jolt makes a new one of what shows if its view is gone.
const MOST_VIEWS: usize = 12;

/// How many rows one answer has at most.
const MOST_ROWS: usize = 5000;

pub struct GitLogs {
    /// By their repositories' root folders.
    logs: Arc<Mutex<HashMap<PathBuf, Arc<GitLog>>>>,
    /// The number of the view made last. A worker that takes the place of another starts with numbers that the other didn't have.
    last_view: AtomicU64,
}

/// The log of a repository.
struct GitLog {
    repository: Repository,
    state: Mutex<State>,
    views: Mutex<VecDeque<(u64, Arc<View>)>>,
}

struct View {
    shown: Shown,
    /// The reading of the log that it is of.
    reading: u64,
    /// The view that it was made in place of.
    replaces: Option<u64>,
}

enum Shown {
    Log(ShownLog),
    History(ShownHistory),
}

impl Shown {
    fn commits(&self) -> &ShownCommits {
        match self {
            Self::Log(log) => &log.commits,
            Self::History(history) => &history.commits,
        }
    }
}

#[derive(Default)]
struct State {
    log: WholeLog,
    users: Users,
    mine: Arc<HashSet<User>>,
    /// How often it was read.
    reading: u64,
    /// Whether the last commits are being read, and whether that has to be done again then.
    is_refreshing: bool,
    refresh_again: bool,
    /// Reading all commits, with whether the log was to be read again meanwhile.
    whole: Option<(Progress, bool)>,
    error: Option<String>,
    watches: Vec<Watch>,
    /// What was told last, without the references.
    told: GitLogState,
}

struct Watch {
    updates: Updates<Option<GitLogState>>,
    /// The number of the state that was told last, and the reading that its references were of.
    told: Option<(u64, u64)>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Default for GitLogs {
    fn default() -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Self { logs: Arc::default(), last_view: AtomicU64::new(now.as_micros() as u64) }
    }
}

impl GitLogs {
    /// The log of the repository that a folder is in, if that is watched.
    fn log(&self, folder: &WorkerPath) -> Option<Arc<GitLog>> {
        lock(&self.logs).get(repository(folder)?.root()).cloned()
    }

    /// Reads the log if this is the first one to watch it, which takes as long as this does.
    pub fn watch(&self, request: WatchGitLog, updates: Updates<Option<GitLogState>>) {
        let Some(repository) = repository(&request.folder) else { return updates.tell(None) };
        let root = repository.root().to_owned();
        let forget = forget_unwatched(Arc::downgrade(&self.logs), root.clone());
        updates.on_end(forget.clone());
        let new = || Arc::new(GitLog { repository, state: Mutex::default(), views: Mutex::default() });
        let (log, is_first) = {
            let mut logs = lock(&self.logs);
            let log = logs.entry(root).or_insert_with(new).clone();
            let mut state = lock(&log.state);
            let is_first = state.reading == 0 && state.watches.is_empty();
            state.watches.push(Watch { updates, told: None });
            state.is_refreshing |= is_first;
            state.tell();
            drop(state);
            (log, is_first)
        };
        // Nobody may want it any more since before it was there to be forgotten.
        forget();
        if is_first {
            log.read();
        }
    }

    pub fn refresh(&self, request: &RefreshGitLog) -> u64 {
        let Some(log) = self.log(&request.folder) else { return 0 };
        log.refresh();
        lock(&log.state).told.number
    }

    pub fn show(&self, request: ShowGitLog, progress: &Progress) -> Option<GitLogView> {
        let log = self.log(&request.folder)?;
        let ((whole, mine, reading), me) = {
            let state = lock(&log.state);
            (state.whole(), state.users.me.as_ref().map(|(name, email)| User::new(name, email)))
        };
        let filtered = request.query.filterer(whole, &log.repository, me).filter(progress)?;
        let shown = ShownLog::new(Arc::new(filtered), mine, request.query.show_long_edges);
        Some(self.add(&log, shown, reading, &request.wanted))
    }

    /// The view with this number, and the log that it is of.
    fn view(&self, number: u64) -> Option<(Arc<GitLog>, Arc<View>)> {
        let logs: Vec<Arc<GitLog>> = lock(&self.logs).values().cloned().collect();
        logs.into_iter().find_map(|log| {
            let view = log.view(number)?;
            Some((log, view))
        })
    }

    pub fn rows(&self, request: &ReadGitLogRows) -> Option<GitLogRows> {
        let (log, view) = self.view(request.view)?;
        Some(log.rows(view.shown.commits(), request.start..request.end))
    }

    pub fn change(&self, request: &ChangeGitLogView) -> ChangedGitLogView {
        let Some((log, view)) = self.view(request.view) else { return ChangedGitLogView::Gone };
        let Shown::Log(before) = &view.shown else { return ChangedGitLogView::Unchanged };
        let shown = match request.change {
            GitLogViewChange::Clicked(element) => before.clicked(element),
            GitLogViewChange::CollapseAll(true) => Some(before.all_collapsed()),
            GitLogViewChange::CollapseAll(false) => Some(before.expanded()),
            GitLogViewChange::LongEdges(are_shown) => before.with_long_edges(are_shown),
        };
        let view = shown.map(|shown| self.add(&log, shown, view.reading, &request.wanted));
        view.map_or(ChangedGitLogView::Unchanged, ChangedGitLogView::View)
    }

    pub fn fragment(&self, request: &FindGitLogFragment) -> Vec<Range<usize>> {
        match self.view(request.view).as_ref().map(|(_, view)| &view.shown) {
            Some(Shown::Log(log)) => ranges(log.fragment(request.element)),
            _ => Vec::new(),
        }
    }

    pub fn find(&self, request: &FindGitLogCommit) -> Option<CommitPlace> {
        let FindGitLogCommit { hash, is_start, or_before, .. } = request;
        let (_, view) = self.view(request.view)?;
        Some(match &view.shown {
            Shown::Log(log) => log.place_of(hash, *is_start, *or_before),
            Shown::History(history) => history.place_of(hash, *is_start, *or_before),
        })
    }

    pub fn hashes(&self, request: &ReadGitLogHashes) -> Option<Vec<CommitHash>> {
        let (_, view) = self.view(request.view)?;
        Some(view.shown.commits().hashes(&request.rows))
    }

    pub fn follow(&self, request: &FollowGitLogRows) -> Option<KeptRows> {
        let ((_, before), (_, view)) = (self.view(request.before)?, self.view(request.view)?);
        Some(view.shown.commits().rows_from(before.shown.commits(), &request.rows))
    }

    /// The commits and references of the log, none if nobody watches it.
    fn whole(&self, folder: &WorkerPath) -> WholeLog {
        self.log(folder).map(|log| lock(&log.state).log.clone()).unwrap_or_default()
    }

    pub fn users(&self, request: &ReadGitLogUsers) -> Vec<String> {
        user_names(&self.whole(&request.folder).users())
    }

    pub fn containing_branches(&self, request: &ReadGitContainingBranches) -> Vec<Vec<String>> {
        let hashes: Vec<String> = request.hashes.iter().map(CommitHash::to_string).collect();
        self.whole(&request.folder).containing_branches(&hashes.iter().map(String::as_str).collect::<Vec<_>>())
    }

    pub fn why_not_linear(&self, request: &CheckGitLinearHistory) -> Option<NotLinear> {
        self.whole(&request.folder).why_not_linear(&request.hashes)
    }

    /// Commits with their messages, those in memory at once.
    pub fn commits(&self, request: &ReadGitCommits) -> Vec<Commit> {
        let Some(repository) = repository(&request.folder) else { return Vec::new() };
        let known = lock(&self.logs).get(repository.root()).map(|log| lock(&log.state).log.known.clone()).unwrap_or_default();
        let read = known.read_all(&request.hashes, &repository);
        let commits = read.inspect_err(|error| log::error!("commits can't be read: {error}")).unwrap_or_default();
        // One that git doesn't have is empty, and no commit has no committer.
        commits
            .iter()
            .filter(|commit| !commit.committer.is_empty() || !commit.committer_email.is_empty())
            .map(|commit| Commit::clone(commit))
            .collect()
    }

    pub fn history(&self, request: ReadGitFileHistory) -> Result<GitFileHistory, HistoryError> {
        let no_repository = || HistoryError::Git(String::new());
        let log = self.log(&request.folder);
        let (whole, mine, reading) = log.as_ref().map(|log| lock(&log.state).whole()).unwrap_or_default();
        let repository = repository(&request.folder).ok_or_else(no_repository)?;
        let shown = request.query.read(&repository, whole, mine)?;
        let rows = shown.commits.rows(0..shown.commits.len(), &repository).map_err(|error| HistoryError::Git(error.0))?;
        let number = self.next_number();
        let answer = GitFileHistory {
            view: number,
            rows: GitLogRows { start: 0, rows },
            graph_width: shown.commits.recommended_width(),
            files: shown.files.clone(),
            paths: shown.paths.clone(),
            has_graph: shown.has_graph,
            highlight: shown.highlight,
        };
        if let Some(log) = log {
            log.keep(number, View { shown: Shown::History(shown), reading, replaces: request.replaces });
        }
        Ok(answer)
    }

    fn next_number(&self) -> u64 {
        self.last_view.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Keeps a view and tells what it is like, with the rows that are `wanted` at once.
    fn add(&self, log: &GitLog, shown: ShownLog, reading: u64, wanted: &GitLogRowsWanted) -> GitLogView {
        let before = wanted.kept.as_ref().and_then(|kept| Some((log.view(kept.view)?, &kept.rows)));
        let kept = before.map(|(before, rows)| shown.commits.rows_from(before.shown.commits(), rows));
        let first = shown.first_rows(wanted.least, wanted.most);
        let mut blocks = vec![first.clone()];
        if let Some(row) = kept.as_ref().and_then(|kept| *kept.others.last()?) {
            let start = row.saturating_sub(wanted.around).max(first.end);
            blocks.push(start..(row + wanted.around + 1).max(start));
        }
        let blocks = blocks.into_iter().filter(|rows| !rows.is_empty()).map(|rows| log.rows(&shown.commits, rows));
        let answer = GitLogView {
            number: self.next_number(),
            reading,
            rows: shown.commits.len(),
            graph_width: shown.commits.recommended_width(),
            is_collapsible: shown.is_collapsible(),
            can_request_more: shown.filtered.can_request_more,
            stage: shown.filtered.count,
            error: shown.filtered.error.clone(),
            first: blocks.filter(|block| !block.rows.is_empty()).collect(),
            kept,
        };
        let replaces = wanted.kept.as_ref().map(|kept| kept.view);
        log.keep(answer.number, View { shown: Shown::Log(shown), reading, replaces });
        answer
    }
}

/// Forgets the log of a repository if nobody watches it any more.
fn forget_unwatched(logs: Weak<Mutex<HashMap<PathBuf, Arc<GitLog>>>>, root: PathBuf) -> impl Fn() + Clone + Send + 'static {
    move || {
        let Some(logs) = logs.upgrade() else { return };
        let mut logs = lock(&logs);
        let Some(log) = logs.get(&root).cloned() else { return };
        let mut state = lock(&log.state);
        state.watches.retain(|watch| watch.updates.are_wanted());
        if state.watches.is_empty() {
            if let Some((progress, _)) = &state.whole {
                progress.cancel();
            }
            logs.remove(&root);
        }
    }
}

impl State {
    /// Tells all who watch the log what it is like now, unless they know.
    fn tell(&mut self) {
        let mut state = GitLogState {
            number: self.told.number,
            reading: self.reading,
            is_loading: self.is_refreshing || self.whole.is_some(),
            error: self.error.clone(),
            refs: None,
            me: self.users.me.clone().map(|(name, email)| Person { name, email }),
            are_all_mine: self.users.are_all_me,
        };
        if state != self.told {
            state.number += 1;
            self.told = state.clone();
        }
        for watch in self.watches.iter_mut().filter(|watch| watch.told.is_none_or(|(number, _)| number != state.number)) {
            let knows_refs = watch.told.is_some_and(|(_, reading)| reading == state.reading);
            let refs = (!knows_refs).then(|| LogRefs::clone(&self.log.refs));
            watch.told = Some((state.number, state.reading));
            watch.updates.tell(Some(GitLogState { refs, ..state.clone() }));
        }
    }

    /// The log, with the users that are the current one, and which reading it is.
    fn whole(&self) -> (WholeLog, Arc<HashSet<User>>, u64) {
        (self.log.clone(), self.mine.clone(), self.reading)
    }

    fn take(&mut self, read: Read) {
        let Read { log, recent, users } = read;
        self.error = None;
        if self.reading > 0 && Arc::ptr_eq(&log.graph, &self.log.graph) && users == self.users {
            return;
        }
        let known = self.log.known.clone();
        known.set_top(recent);
        self.log = WholeLog { known, ..log };
        self.mine = Arc::new(users.mine.clone());
        self.users = users;
        self.reading += 1;
    }
}

impl GitLog {
    /// Reads the log again, unless that is under way: then once more after it.
    fn refresh(&self) {
        {
            let mut state = lock(&self.state);
            if let Some((_, is_outdated)) = &mut state.whole {
                *is_outdated = true;
            }
            if std::mem::replace(&mut state.is_refreshing, true) {
                state.refresh_again = true;
                return;
            }
            state.tell();
        }
        self.read();
    }

    /// Reads the last commits, and then all if these don't lead to the known ones. Others may refresh the log during the latter.
    fn read(&self) {
        loop {
            let known = {
                let state = lock(&self.state);
                state.log.is_complete.then(|| state.log.clone())
            };
            let had_known = known.is_some();
            let read = read_recent(&self.repository, known.as_ref());
            let mut state = lock(&self.state);
            let mut whole = None;
            match read {
                // All commits were read meanwhile: these are to be joined to them.
                Ok(read) if !read.log.is_complete && !had_known && state.log.is_complete => state.refresh_again = true,
                Ok(read) => {
                    let is_complete = read.log.is_complete;
                    // What is known stays until all commits are read.
                    if is_complete || !had_known {
                        state.take(read);
                    }
                    whole = Some(Progress::default()).filter(|_| !is_complete && state.whole.is_none());
                }
                Err(error) => state.error = Some(error.to_string()),
            }
            let is_outdated = std::mem::take(&mut state.refresh_again);
            if let Some(progress) = &whole {
                state.whole = Some((progress.clone(), is_outdated));
            }
            state.is_refreshing = whole.is_none() && is_outdated;
            state.tell();
            let goes_on = state.is_refreshing;
            drop(state);
            if !whole.map_or(goes_on, |progress| self.read_all(&progress)) {
                return;
            }
        }
    }

    /// Whether the last commits are to be read again.
    fn read_all(&self, progress: &Progress) -> bool {
        let read = read_all(&self.repository, progress);
        let mut state = lock(&self.state);
        let is_outdated = state.whole.take().is_some_and(|(_, is_outdated)| is_outdated);
        match read {
            Ok(Some(read)) => state.take(read),
            Ok(None) => {}
            Err(error) => state.error = Some(error.to_string()),
        }
        let is_refreshing = is_outdated && std::mem::replace(&mut state.is_refreshing, true);
        state.refresh_again |= is_refreshing;
        state.tell();
        is_outdated && !is_refreshing
    }

    /// The view with this number, which counts as used now.
    fn view(&self, number: u64) -> Option<Arc<View>> {
        let mut views = lock(&self.views);
        let index = views.iter().position(|(other, _)| *other == number)?;
        let view = views.remove(index)?;
        views.push_back(view.clone());
        Some(view.1)
    }

    /// Keeps a view. That of a table takes the place of another, which the table may still ask for until it has the answer. Then
    /// neither the one before that is needed, nor another that was to take the place, too.
    fn keep(&self, number: u64, view: View) {
        let mut views = lock(&self.views);
        if let Some(replaced) = view.replaces {
            let before = views.iter().find(|(number, _)| *number == replaced).and_then(|(_, view)| view.replaces);
            views.retain(|(number, view)| view.replaces != Some(replaced) && Some(*number) != before);
        }
        views.push_back((number, Arc::new(view)));
        if views.len() > MOST_VIEWS {
            views.pop_front();
        }
    }

    fn rows(&self, commits: &ShownCommits, rows: Range<usize>) -> GitLogRows {
        let start = rows.start;
        let rows = start..rows.end.min(start.saturating_add(MOST_ROWS));
        let read = commits.rows(rows, &self.repository);
        GitLogRows { start, rows: read.inspect_err(|error| log::error!("commits can't be read: {error}")).unwrap_or_default() }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use futures::executor::block_on;
    use jolt_protocol::{Client, GitLogKept, Watching};
    use jolt_vcs_log::graph::{EdgeKind, GraphElement};
    use jolt_vcs_log::{AppliedText, HistoryQuery, LogQuery};

    use super::*;
    use crate::tests::{on_worker, with_worker};

    fn commit(folder: &Path, message: &str) {
        let settings = ["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
        let mut command = Command::new("git");
        command.current_dir(folder).args(settings).args(["commit", "-q", "--allow-empty", "-m", message]);
        assert!(command.status().unwrap().success());
    }

    /// The state once the log is read.
    fn read(watching: &mut Watching<WatchGitLog>) -> GitLogState {
        let mut refs = None;
        loop {
            let state = block_on(watching.next()).unwrap().unwrap();
            refs = state.refs.clone().or(refs);
            if !state.is_loading {
                return GitLogState { refs, ..state };
            }
        }
    }

    fn show(client: &Client, folder: &Path, query: LogQuery, kept: Option<GitLogKept>) -> GitLogView {
        let wanted = GitLogRowsWanted { least: 2, most: 100, kept, around: 1 };
        block_on(client.ask(ShowGitLog { folder: on_worker(folder), query, wanted })).unwrap().unwrap()
    }

    fn subjects(rows: &GitLogRows) -> Vec<&str> {
        rows.rows.iter().map(|row| row.commit.subject.as_str()).collect()
    }

    #[test]
    fn tables_get_rows_of_a_log_that_is_watched() {
        with_worker(|client, folder| {
            let query = LogQuery::default;
            let watch = || client.watch(WatchGitLog { folder: on_worker(folder) });
            let mut watching = watch();
            let state = read(&mut watching);
            assert_eq!((state.reading, state.refs.as_ref().and_then(|refs| refs.current_branch.as_deref())), (1, Some("main")));
            let view = show(client, folder, query(), None);
            assert_eq!((view.rows, view.reading, view.first.len(), subjects(&view.first[0])), (1, 1, 1, vec!["first"]));

            // A second one that watches has nothing to wait for.
            let mut second = watch();
            assert_eq!(block_on(second.next()).unwrap().unwrap(), state);

            // Commits that are new come with the next reading, for all.
            ["second", "third", "fourth"].iter().for_each(|message| commit(folder, message));
            let number = block_on(client.ask(RefreshGitLog { folder: on_worker(folder) })).unwrap();
            let state = read(&mut watching);
            assert_eq!((state.reading, state.number, state.refs.unwrap().head.is_some()), (2, number, true));
            assert_eq!(read(&mut second).reading, 2);
            // Without any the log stays as it is.
            block_on(client.ask(RefreshGitLog { folder: on_worker(folder) })).unwrap();
            let state = read(&mut watching);
            assert_eq!((state.reading, state.refs), (2, None));

            // What was selected is told where it is now, with the rows about it.
            let kept = GitLogKept { view: view.number, rows: KeptRows { ranges: vec![0..1], others: vec![None, Some(0)] } };
            let all = show(client, folder, query(), Some(kept));
            assert_eq!(all.kept, Some(KeptRows { ranges: vec![3..4], others: vec![None, Some(3)] }));
            assert_eq!(all.first.iter().map(subjects).collect::<Vec<_>>(), [["fourth", "third", "second", "first"]]);
            let ask_rows = |view: &GitLogView, rows: Range<usize>| {
                block_on(client.ask(ReadGitLogRows { view: view.number, start: rows.start, end: rows.end })).unwrap()
            };
            let rows = ask_rows(&all, 1..3).unwrap();
            assert_eq!((rows.start, subjects(&rows)), (1, vec!["third", "second"]));
            assert_eq!(rows.rows[0], all.first[0].rows[1]);
            assert_eq!(subjects(&ask_rows(&view, 0..5).unwrap()), ["first"], "the view before is still there");

            // A click collapses what the pointer highlighted.
            let element = GraphElement::Node(1);
            let fragment = block_on(client.ask(FindGitLogFragment { view: all.number, element })).unwrap();
            assert_eq!(fragment, [0..4]);
            let collapse = |view: &GitLogView, change| {
                let kept = Some(GitLogKept { view: view.number, rows: KeptRows::default() });
                block_on(client.ask(ChangeGitLogView {
                    view: view.number,
                    change,
                    wanted: GitLogRowsWanted { kept, ..Default::default() },
                }))
            };
            let Ok(ChangedGitLogView::View(collapsed)) = collapse(&all, GitLogViewChange::Clicked(element)) else {
                panic!("not collapsed")
            };
            assert_eq!((collapsed.rows, collapsed.first.len()), (2, 0));
            let find = |view: &GitLogView, hash: String| {
                block_on(client.ask(FindGitLogCommit { view: view.number, hash, is_start: true, or_before: false })).unwrap()
            };
            let second_hash = rows.rows[1].commit.hash;
            assert_eq!(find(&collapsed, second_hash.to_string()[..9].to_owned()), Some(CommitPlace::Collapsed(second_hash)));
            assert_eq!(find(&all, second_hash.to_string()), Some(CommitPlace::Row(2)));
            assert_eq!((find(&view, "abcdefabcdef".into()), ask_rows(&view, 0..5)), (None, None), "that one is gone");
            assert_eq!(collapse(&view, GitLogViewChange::CollapseAll(true)).unwrap(), ChangedGitLogView::Gone);
            let edge = ask_rows(&collapsed, 0..1).unwrap().rows[0].graph.edges[0].edge;
            assert_eq!(edge.kind, EdgeKind::Dotted);
            let Ok(ChangedGitLogView::View(expanded)) = collapse(&collapsed, GitLogViewChange::Clicked(GraphElement::Edge(edge))) else {
                panic!("not expanded")
            };
            assert_eq!(expanded.rows, 4);
            let text = AppliedText { text: "third".into(), ..AppliedText::default() };
            let filtered = show(client, folder, LogQuery { text, ..query() }, None);
            assert_eq!((filtered.rows, filtered.first[0].rows[0].matches.clone()), (1, vec![0..5]));
            assert_eq!(collapse(&filtered, GitLogViewChange::Clicked(element)).unwrap(), ChangedGitLogView::Unchanged);
            assert_eq!(find(&filtered, second_hash.to_string()), Some(CommitPlace::FilteredOut(second_hash)));

            // Long edges are another way to show the same.
            let ChangedGitLogView::View(long) = collapse(&expanded, GitLogViewChange::LongEdges(true)).unwrap() else { panic!("no view") };
            assert_eq!((long.rows, long.is_collapsible), (4, true));
            assert_eq!(collapse(&long, GitLogViewChange::LongEdges(true)).unwrap(), ChangedGitLogView::Unchanged);

            // It is forgotten once nobody watches it.
            drop(watching);
            assert!(ask_rows(&filtered, 0..1).is_some());
            drop(second);
            // The worker has to hear of that first, which requests are answered after.
            let gone = (0..1000).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(5));
                ask_rows(&filtered, 0..1).is_none()
            });
            assert!(gone);
        });
    }

    #[test]
    fn commits_are_told_apart_from_what_shows_them() {
        with_worker(|client, folder| {
            ["second", "third"].iter().for_each(|message| commit(folder, message));
            let mut watching = client.watch(WatchGitLog { folder: on_worker(folder) });
            read(&mut watching);
            let view = show(client, folder, LogQuery::default(), None);
            let ask_hashes = |view: u64, rows| block_on(client.ask(ReadGitLogHashes { view, rows })).unwrap();
            let hashes = ask_hashes(view.number, vec![2..9, 0..1]).unwrap();
            assert_eq!(ask_hashes(0, vec![0..1]), None);
            let missing = CommitHash::parse("abcdef").unwrap();
            let ask_commits = |hashes| block_on(client.ask(ReadGitCommits { folder: on_worker(folder), hashes })).unwrap();
            let commits = ask_commits([hashes[0], missing, hashes[1]].to_vec());
            let messages: Vec<&str> = commits.iter().map(|commit| commit.message.trim_end()).collect();
            assert_eq!(messages, ["first", "third"]);

            let branches = ReadGitContainingBranches { folder: on_worker(folder), hashes: hashes.clone() };
            assert_eq!(block_on(client.ask(branches)).unwrap(), [["HEAD", "main"], ["HEAD", "main"]]);
            let check = |hashes: &[CommitHash]| {
                block_on(client.ask(CheckGitLinearHistory { folder: on_worker(folder), hashes: hashes.to_vec() })).unwrap()
            };
            assert_eq!(check(&hashes[1..]), None);
            assert_eq!(check(&hashes), Some(NotLinear::RootOrMerge { hash: hashes[0], parents: 0 }));
            assert_eq!(check(&[missing]), Some(NotLinear::RootOrMerge { hash: hashes[0], parents: 0 }));
            let users = block_on(client.ask(ReadGitLogUsers { folder: on_worker(folder) })).unwrap();
            assert_eq!(users, ["T"]);

            let text = AppliedText { text: "i".into(), ..AppliedText::default() };
            let filtered = show(client, folder, LogQuery { text, ..LogQuery::default() }, None);
            let rows = KeptRows { ranges: vec![0..3], others: vec![Some(1), Some(2)] };
            let follow = FollowGitLogRows { before: view.number, view: filtered.number, rows };
            assert_eq!(block_on(client.ask(follow)).unwrap(), Some(KeptRows { ranges: vec![0..2], others: vec![None, Some(1)] }));
        });
    }

    #[test]
    fn the_history_of_a_file_is_a_view_too() {
        with_worker(|client, folder| {
            std::fs::write(folder.join("edited"), "other").unwrap();
            assert!(Command::new("git").current_dir(folder).args(["add", "edited"]).status().unwrap().success());
            commit(folder, "second");
            commit(folder, "aside");
            let query = HistoryQuery { path: "edited".into(), ..HistoryQuery::default() };
            let ask = |query: &HistoryQuery, replaces| {
                block_on(client.ask(ReadGitFileHistory { folder: on_worker(folder), query: query.clone(), replaces })).unwrap()
            };
            // Without the log it is read, but no commit can be looked for.
            let early = ask(&query, None).unwrap();
            assert_eq!((subjects(&early.rows), early.has_graph), (vec!["second", "first"], true));
            let find = |view: u64, or_before| {
                block_on(client.ask(FindGitLogCommit { view, hash: "HEAD".into(), is_start: false, or_before })).unwrap()
            };
            assert_eq!(find(early.view, true), None);
            // Nor are commits told to be safe to change.
            let first = early.rows.rows[1].commit.hash;
            let check = CheckGitLinearHistory { folder: on_worker(folder), hashes: vec![first] };
            assert_eq!(block_on(client.ask(check)).unwrap(), Some(NotLinear::NotInHead(first)));

            let mut watching = client.watch(WatchGitLog { folder: on_worker(folder) });
            read(&mut watching);
            let start = ask(&HistoryQuery { is_start: true, ..query.clone() }, None).unwrap();
            assert_eq!((start.rows.rows.len(), start.has_graph), (2, false));
            let history = ask(&query, Some(start.view)).unwrap();
            assert_eq!((history.paths.clone(), history.files.len()), (vec!["edited".into()], 2));
            let log = show(client, folder, LogQuery::default(), None);
            let aside = log.first[0].rows[0].commit.hash.to_string();
            let find = |or_before| {
                let find = FindGitLogCommit { view: history.view, hash: aside.clone(), is_start: false, or_before };
                block_on(client.ask(find)).unwrap()
            };
            assert_eq!(find(true), Some(CommitPlace::Row(0)));
            assert!(matches!(find(false), Some(CommitPlace::FilteredOut(_))));
            let range = HistoryQuery { branches: Some(vec!["a..b".into()]), ..query.clone() };
            assert_eq!(ask(&range, None), Err(HistoryError::UnsupportedFilter("a..b".into())));
        });
    }

    #[test]
    fn a_folder_without_a_repository_has_no_log() {
        with_worker(|client, folder| {
            let other = folder.parent().unwrap().join("there is none");
            let mut watching = client.watch(WatchGitLog { folder: on_worker(&other) });
            assert_eq!(block_on(watching.next()), Some(None));
        });
    }
}
