// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/VcsLogData.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/VcsLogRefresherImpl.kt

//! What every view that shows commits knows of the log of the project's repository (`VcsLogData`): its references, and whether it
//! is being read. The project's worker has the commits. It reads them while someone watches the log.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{Context, SharedString};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use jolt_protocol::{GitLogState, RefreshGitLog, WatchGitLog};
use jolt_vcs_log::LogRefs;

use crate::git::Repository;
use crate::workers;

pub(crate) enum LogDataEvent {
    /// The log starts being read again.
    Reading,
    /// It has been read, maybe only its last commits yet, or reading it failed (`LogData::error`).
    Read,
}

pub(crate) struct LogData {
    project_root: MachinePathBuf,
    repository: Option<Repository>,
    state: GitLogState,
    refs: Arc<LogRefs>,
    error: Option<SharedString>,
    watching: Option<gpui::Task<()>>,
    /// Requests to read the log again have a clone until they are answered.
    refreshing: Rc<()>,
    /// The state that the last answer was about.
    awaited_state: u64,
}

impl gpui::EventEmitter<LogDataEvent> for LogData {}

impl LogData {
    pub(crate) fn new(project_root: MachinePathBuf, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<workers::NewSession>(|this, cx| {
            if !workers::NewSession::concerns(&this.project_root, cx) {
                return;
            }
            let was_read = this.watching.is_some() || this.reading() > 0;
            // The next worker counts its states anew.
            (this.watching, this.awaited_state, this.state.number) = (None, 0, 0);
            if was_read {
                this.refresh(cx);
            }
        })
        .detach();
        Self {
            repository: Repository::discover(&project_root, cx),
            project_root,
            state: GitLogState::default(),
            refs: Arc::default(),
            error: None,
            watching: None,
            refreshing: Rc::default(),
            awaited_state: 0,
        }
    }

    /// The folder that the repository was looked for in.
    pub(crate) fn project_root(&self) -> &MachinePath {
        &self.project_root
    }

    pub(crate) fn repository(&self) -> Option<&Repository> {
        self.repository.as_ref()
    }

    pub(crate) fn refs(&self) -> &Arc<LogRefs> {
        &self.refs
    }

    /// Which reading of the log it is at, 0 before the first.
    pub(crate) fn reading(&self) -> u64 {
        self.state.reading
    }

    /// Whether git has a name for the current user.
    pub(crate) fn knows_me(&self) -> bool {
        self.state.me.is_some()
    }

    /// Whether the log is being read (`VcsLogProgress`'s keys showing).
    pub(crate) fn loading(&self) -> bool {
        self.state.is_loading || Rc::strong_count(&self.refreshing) > 1 || self.state.number < self.awaited_state
    }

    pub(crate) fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    /// Whether the current user's commits show in bold (`MyCommitsHighlighter`): not if all commits are theirs.
    pub(crate) fn highlights_mine(&self) -> bool {
        !self.state.are_all_mine
    }

    /// Has the log read again, or for the first time.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        // There is one once the project is trusted, or `git init` made it.
        self.repository = self.repository.take().or_else(|| Repository::discover(&self.project_root, cx));
        if self.repository.is_none() {
            return;
        }
        self.change(cx, |this, cx| {
            let refreshing = this.refreshing.clone();
            if this.watching.is_some() {
                let read_again = workers::ask(&this.project_root, |folder| RefreshGitLog { folder }, cx);
                cx.spawn(async move |this, cx| {
                    let state = read_again.await.unwrap_or_default();
                    this.update(cx, |this, cx| {
                        this.change(cx, |this, _| {
                            drop(refreshing);
                            this.awaited_state = state;
                        })
                    })
                    .ok();
                })
                .detach();
            } else {
                this.watch(refreshing, cx);
            }
        });
    }

    fn watch(&mut self, refreshing: Rc<()>, cx: &mut Context<Self>) {
        let mut watching = workers::watch(&self.project_root, |folder| WatchGitLog { folder }, cx);
        self.watching = Some(cx.spawn(async move |this, cx| {
            let mut refreshing = Some(refreshing);
            loop {
                let state = watching.next().await.flatten();
                let is_over = state.is_none();
                let told = |this: &mut Self, cx: &mut Context<Self>| {
                    this.change(cx, |this, _| {
                        drop(refreshing.take());
                        match state {
                            Some(state) => this.take(state),
                            // There is no repository, or no worker any more.
                            None => (this.state.is_loading, this.awaited_state) = (false, 0),
                        }
                    });
                };
                if this.update(cx, told).is_err() || is_over {
                    break;
                }
            }
            this.update(cx, |this, _| this.watching = None).ok();
        }));
    }

    fn take(&mut self, mut state: GitLogState) {
        if let Some(refs) = state.refs.take() {
            self.refs = Arc::new(refs);
        }
        self.error = state.error.clone().map(SharedString::from);
        self.state = state;
    }

    /// Changes what is known, and tells the views what that means for them.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Self, &mut Context<Self>)) {
        let before = (self.loading(), self.state.reading);
        change(self, cx);
        let now = (self.loading(), self.state.reading);
        if now.0 && !before.0 {
            cx.emit(LogDataEvent::Reading);
        }
        if now.1 != before.1 || before.0 && !now.0 {
            cx.emit(LogDataEvent::Read);
        }
    }
}
