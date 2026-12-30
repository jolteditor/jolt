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

use gpui::{AppContext as _, Context, SharedString};
use jolt_git::{CommitHash, Progress, Repository};
use jolt_vcs_log::{Read, User, Users, WholeLog, read_all, read_recent};

use crate::known_commits::WaitingCommits;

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
