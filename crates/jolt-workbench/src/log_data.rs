// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/VcsLogData.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/VcsLogRefresherImpl.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/MiniDetailsGetter.kt

//! The log of the project's repository (`VcsLogData`), read once for every view that shows commits:
//! the log itself and the histories of files. Its last commits come first, with their messages; then the graph of all, whose
//! messages are read as they are needed.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{AppContext as _, Context, SharedString};
use jolt_git::{Commit, CommitHash, Progress, Repository};

use crate::known_commits::{KnownCommits, WaitingCommits};
use crate::log_filters::{User, UserResolver};
use crate::log_refs::LogRefs;
use crate::permanent_graph::{GraphBuilder, PermanentGraph};

/// How many commits are read at first (`VcsLogImpl`'s `recentCommitsCount`), and how many more where these don't lead to those
/// known (`VcsLogRefresherImpl.loadRecentData`).
const RECENT_COMMITS: usize = 1000;
const MORE_RECENT: usize = 5;

/// The commits, the newest first, and the repository's references (`DataPack`).
#[derive(Clone, Default)]
pub(crate) struct WholeLog {
    pub(crate) graph: Arc<PermanentGraph>,
    pub(crate) refs: Arc<LogRefs>,
    pub(crate) known: KnownCommits,
    /// Whether the graph has all commits, and not only the last ones.
    is_complete: bool,
}

impl WholeLog {
    /// Whether the messages of all commits that the graph has are in memory.
    pub(crate) fn has_all_messages(&self) -> bool {
        self.known.top_len() == self.graph.len()
    }

    /// For each of `hashes` the branches with that commit, in the labels' order.
    pub(crate) fn containing_branches(&self, hashes: &[&str]) -> Vec<Vec<String>> {
        self.graph.containing_branches(hashes, &self.refs)
    }

    /// The authors of all commits and those who committed the known ones (`VcsLogData.getAllUsers`).
    pub(crate) fn users(&self) -> HashSet<User> {
        self.graph.users().iter().cloned().chain(self.known.committers()).collect()
    }

    /// The same log with all commits, read again.
    pub(crate) fn read_whole(&self, repository: &Repository) -> jolt_git::Result<Self> {
        let refs = read_refs(repository)?;
        let mut builder = GraphBuilder::default();
        repository.read_all_commits(&Progress::default(), |commit| builder.push(commit))?;
        Ok(Self { graph: Arc::new(builder.finish(&refs)), refs: Arc::new(refs), known: self.known.clone(), is_complete: true })
    }
}

/// What a refresh found.
struct Read {
    log: WholeLog,
    /// The last commits.
    recent: Vec<Commit>,
    users: Users,
}

#[derive(Default)]
struct Users {
    /// The current user (`VcsLogUserResolver.resolveCurrentUser`): name and email.
    me: Option<(String, String)>,
    /// Only the current user authored and committed here (`VcsLogData.isSingleUser`), so the log
    /// doesn't bolden their commits.
    are_all_me: bool,
    /// The users the current user resolves to among the log's (`VcsLogUserResolver.resolveCurrentUser`).
    mine: HashSet<User>,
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
fn read_recent(repository: &Repository, known: Option<&WholeLog>) -> jolt_git::Result<Read> {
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
fn read_all(repository: &Repository, progress: &Progress) -> jolt_git::Result<Option<Read>> {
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

pub(crate) enum LogDataEvent {
    /// The log starts being read again.
    Reading,
    /// It has been read, maybe only its last commits yet, or reading it failed (`LogData::error`).
    Read,
    /// The messages of more commits are known.
    CommitsKnown,
}

pub(crate) struct LogData {
    project_root: PathBuf,
    repository: Option<Repository>,
    log: WholeLog,
    users: Users,
    /// Whether the last commits are being read, and whether that has to be done again then.
    is_refreshing: bool,
    refresh_again: bool,
    /// Reading all commits, with whether the log was to be read again meanwhile.
    whole: Option<(Progress, bool)>,
    waiting: WaitingCommits,
    error: Option<SharedString>,
}

impl gpui::EventEmitter<LogDataEvent> for LogData {}

impl Drop for LogData {
    fn drop(&mut self) {
        if let Some((progress, _)) = &self.whole {
            progress.cancel();
        }
    }
}

impl LogData {
    pub(crate) fn new(project_root: PathBuf) -> Self {
        Self {
            repository: Repository::discover(&project_root),
            project_root,
            log: WholeLog::default(),
            users: Users::default(),
            is_refreshing: false,
            refresh_again: false,
            whole: None,
            waiting: WaitingCommits::default(),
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
        self.users.me.as_ref()
    }

    /// Whether the log is being read (`VcsLogProgress`'s keys showing).
    pub(crate) fn loading(&self) -> bool {
        self.is_refreshing || self.whole.is_some()
    }

    pub(crate) fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// The users whose commits show in bold (`MyCommitsHighlighter`): the current one, unless all
    /// commits are theirs.
    pub(crate) fn bold_users(&self) -> HashSet<User> {
        if self.users.are_all_me { HashSet::new() } else { self.users.mine.clone() }
    }

    /// Reads the log again, off the main thread.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        // There is one once the project is trusted, or `git init` made it.
        self.repository = self.repository.take().or_else(|| Repository::discover(&self.project_root));
        let Some(repository) = self.repository.clone() else { return };
        if let Some((_, is_outdated)) = &mut self.whole {
            *is_outdated = true;
        }
        if std::mem::replace(&mut self.is_refreshing, true) {
            self.refresh_again = true;
            return;
        }
        cx.emit(LogDataEvent::Reading);
        self.waiting.retry();
        let known = self.log.is_complete.then(|| self.log.clone());
        let had_known = known.is_some();
        let task = cx.background_spawn(async move { read_recent(&repository, known.as_ref()) });
        cx.spawn(async move |this, cx| {
            let read = task.await;
            this.update(cx, |this, cx| this.recent_read(read, had_known, cx)).ok();
        })
        .detach();
    }

    fn recent_read(&mut self, read: jolt_git::Result<Read>, had_known: bool, cx: &mut Context<Self>) {
        self.is_refreshing = false;
        match read {
            // All commits were read meanwhile: these are to be joined to them.
            Ok(read) if !read.log.is_complete && !had_known && self.log.is_complete => self.refresh_again = true,
            Ok(read) => {
                let is_complete = read.log.is_complete;
                // What is known stays until all commits are read.
                if is_complete || !had_known {
                    self.take(read);
                }
                if !is_complete {
                    self.read_all(cx);
                }
            }
            Err(error) => self.error = Some(error.to_string().into()),
        }
        cx.emit(LogDataEvent::Read);
        if std::mem::take(&mut self.refresh_again) {
            self.refresh(cx);
        }
    }

    fn read_all(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository.clone().filter(|_| self.whole.is_none()) else { return };
        let progress = Progress::default();
        self.whole = Some((progress.clone(), false));
        let task = cx.background_spawn(async move { read_all(&repository, &progress) });
        cx.spawn(async move |this, cx| {
            let read = task.await;
            this.update(cx, |this, cx| {
                let is_outdated = this.whole.take().is_some_and(|(_, is_outdated)| is_outdated);
                match read {
                    Ok(Some(read)) => this.take(read),
                    Ok(None) => {}
                    Err(error) => this.error = Some(error.to_string().into()),
                }
                cx.emit(LogDataEvent::Read);
                if is_outdated {
                    this.refresh(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn take(&mut self, read: Read) {
        let Read { log, recent, users } = read;
        let known = self.log.known.clone();
        known.set_top(recent);
        self.log = WholeLog { known, ..log };
        self.users = users;
        self.error = None;
    }

    /// Reads the messages of commits, those asked for last first.
    pub(crate) fn read_commits(&mut self, hashes: Vec<CommitHash>, cx: &mut Context<Self>) {
        let known = &self.log.known;
        self.waiting.ask(hashes.into_iter().filter(|hash| known.get(hash).is_none()));
        self.read_next_commits(cx);
    }

    fn read_next_commits(&mut self, cx: &mut Context<Self>) {
        let Some(repository) = self.repository.clone() else { return };
        let Some(hashes) = self.waiting.next() else { return };
        let asked = hashes.clone();
        let task = cx.background_spawn(async move { repository.commits_with(&asked) });
        cx.spawn(async move |this, cx| {
            let commits = task.await.unwrap_or_default();
            this.update(cx, |this, cx| {
                let known = &this.log.known;
                known.add(commits);
                this.waiting.done(&hashes, |hash| known.get(hash).is_some());
                cx.emit(LogDataEvent::CommitsKnown);
                this.read_next_commits(cx);
            })
            .ok();
        })
        .detach();
    }
}
