// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/rebase/GitAutoSquashCommitAction.kt
// - plugins/git4idea/backend/src/rebase/GitCommitFixupBySubjectAction.kt
// - plugins/git4idea/backend/src/rebase/GitCommitSquashBySubjectAction.kt
// - plugins/git4idea/backend/src/rebase/GitInteractiveRebaseAction.kt
// - plugins/git4idea/backend/src/rebase/GitRebaseCheckinHandlerFactory.kt
// - plugins/git4idea/backend/src/rebase/GitRewordAction.kt
// - plugins/git4idea/backend/src/rebase/GitRewordService.kt
// - plugins/git4idea/backend/src/rebase/GitSingleCommitEditingAction.kt
// - plugins/git4idea/backend/src/rebase/interactive/GitInteractiveRebaseUsingLog.kt
// - plugins/git4idea/backend/src/rebase/log/GitCommitEditingActionBase.kt
// - plugins/git4idea/backend/src/rebase/log/GitCommitEditingNotifications.kt
// - plugins/git4idea/backend/src/rebase/log/GitCommitEditingOperationResult.kt
// - plugins/git4idea/backend/src/rebase/log/GitCommitSuccessNotificationRewordProvider.kt
// - plugins/git4idea/backend/src/rebase/log/GitNewCommitMessageActionDialog.kt (validateCommitsEditable)
// - plugins/git4idea/backend/src/rebase/log/drop/GitDropLogAction.kt
// - plugins/git4idea/backend/src/rebase/log/squash/GitSquashLogAction.kt

//! Changes commits of the current branch from the log: gives them another message, drops them or makes several one. The commits after
//! them are made anew, which can be taken back for as long as the branch stays where it is then.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use futures::future::BoxFuture;
use gpui::{AsyncWindowContext, WeakEntity};
use jolt_git::{Commit, CommitHash, RebaseAction, RebaseEntry, RepositoryState, Rewritten};
use jolt_protocol::{CheckGitLinearHistory, GitCommitsToRebase, GitHead, GitRebaseStep, ReadGitContainingBranches, ReadGitHead};
use jolt_settings::vcs_configuration::{VcsOption, is_on, replace_commit_message, set_on};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::ErrorCheck;
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationHandle, NotificationType, escape_html};
use jolt_util::machine_path::MachinePath;
use jolt_vcs_log::{LogRefs, NotLinear};

use super::applying::ask;
use super::*;
use crate::change_diff::short_hash;
use crate::commit_table::CommitTable;
use crate::editor_area::SaveReason;
use crate::git::Repository;
use crate::interactive_rebase::InteractiveRebaseDialog;
use crate::log_data::LogDataEvent;
use crate::log_refs;
use crate::main_menu::message;
use crate::new_commit_message_dialog::{NewCommitMessageDialog, NewMessage};
use crate::rebase_process;
use crate::rebase_todo::{TodoModel, squashed_message};
use crate::workers;

const GIT: &str = "messages.GitBundle";
/// `GitDropLogAction.MAX_COMMITS_IN_NOTIFICATION`, and how much of their subjects it shows.
const MAX_DROPPED_SHOWN: usize = 10;
const SHOWN_SUBJECT: usize = 40;

/// Commits with what the log knows of them, by which it is decided what can be done with them.
pub(super) struct InLog {
    /// The newest first.
    pub commits: Vec<Commit>,
    pub refs: Arc<LogRefs>,
    /// The branches that have the first of them, and those that have the last. `HEAD` is one of them if the current branch has it.
    pub with_first: Vec<String>,
    pub with_last: Vec<String>,
    pub state: RepositoryState,
}

/// Has the worker tell what the log of the project at `root` knows of `commits`.
fn in_log(
    root: &MachinePath,
    refs: &Arc<LogRefs>,
    commits: impl Future<Output = Vec<Commit>> + Send + 'static,
    cx: &mut App,
) -> BoxFuture<'static, InLog> {
    let (refs, worker) = (refs.clone(), workers::of_project(root, cx));
    Box::pin(async move {
        let commits = commits.await;
        let hashes: Vec<_> = commits.first().iter().chain(&commits.last()).filter_map(|commit| CommitHash::parse(&commit.hash)).collect();
        let containing = async { worker.ask(ReadGitContainingBranches { folder: worker.folder(), hashes }).await.unwrap_or_default() };
        let mut containing = if commits.is_empty() { Vec::new() } else { containing.await }.into_iter();
        let mut next = || containing.next().unwrap_or_default();
        let state = worker.ask(ReadGitHead { folder: worker.folder() }).await.unwrap_or_default().state;
        InLog { commits, refs, with_first: next(), with_last: next(), state }
    })
}

impl InLog {
    /// `checkCommitsCanBeEdited`, for the first and the last commit.
    pub fn why_not_rewritable(&self, cx: &App) -> Option<String> {
        why_not_rewritable(&self.refs, &[&self.with_first, &self.with_last], cx)
    }
}

/// What the log's menu does with commits (`GitCommitEditingActionBase`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Editing {
    Reword,
    Fixup,
    SquashInto,
    Drop,
    Squash,
    /// The commit and all after it, by a list to edit.
    Rebase,
}

impl Editing {
    pub fn of_action(id: &str) -> Option<Self> {
        Some(match id {
            "Git.Reword.Commit" => Self::Reword,
            "Git.Fixup.To.Commit" => Self::Fixup,
            "Git.Squash.Into.Commit" => Self::SquashInto,
            "Git.Drop.Commits" => Self::Drop,
            "Git.Squash.Commits" => Self::Squash,
            "Git.Interactive.Rebase" => Self::Rebase,
            _ => return None,
        })
    }

    /// Whether it is for one commit (`GitSingleCommitEditingAction`).
    fn is_single(self) -> bool {
        matches!(self, Self::Reword | Self::Fixup | Self::SquashInto | Self::Rebase)
    }

    /// `getFailureTitle`.
    fn failure_title(self) -> &'static str {
        match self {
            Self::Reword => "rebase.log.reword.action.failure.title",
            Self::Fixup => "rebase.log.create.fixup.commit.action.failure.title",
            Self::SquashInto => "rebase.log.create.squash.commit.action.failure.title",
            Self::Drop => "rebase.log.drop.action.failure.title",
            Self::Squash => "rebase.log.squash.action.failure.title",
            Self::Rebase => "rebase.log.interactive.action.failure.title",
        }
    }

    /// The title where making the commits anew doesn't work.
    fn rewriting_failure_title(self) -> &'static str {
        match self {
            Self::Rebase => "in.memory.rebase.log.interactive.failed.title",
            _ => self.failure_title(),
        }
    }

    /// The titles while it is taken back, and where that doesn't work.
    fn undo_titles(self) -> [&'static str; 3] {
        match self {
            Self::Drop => {
                ["rebase.log.drop.undo.progress.title", "rebase.log.drop.undo.impossible.title", "rebase.log.drop.undo.failed.title"]
            }
            Self::Squash => {
                ["rebase.log.squash.undo.progress.title", "rebase.log.squash.undo.impossible.title", "rebase.log.squash.undo.failed.title"]
            }
            Self::Rebase => [
                "in.memory.rebase.log.interactive.action.progress.indicator.undo.title",
                "in.memory.rebase.log.interactive.action.notification.undo.not.allowed.title",
                "in.memory.rebase.log.interactive.action.notification.undo.failed.title",
            ],
            _ => [
                "rebase.log.reword.action.progress.indicator.undo.title",
                "rebase.log.reword.action.notification.undo.not.allowed.title",
                "rebase.log.reword.action.notification.undo.failed.title",
            ],
        }
    }

    /// `checkCommitsEditingAvailability`: what keeps the commits from being changed, if anything does.
    pub fn why_not(self, of: &InLog, cx: &App) -> Option<String> {
        let InLog { commits, refs, .. } = of;
        let is_head = refs.head.as_ref() == Some(&commits.first()?.hash);
        let count = commits.len().to_string();
        if refs.head.is_none() {
            return Some(message(GIT, "rebase.log.multiple.commit.editing.action.cant.find.head", &[&count], cx));
        }
        // The last commit can be amended, whatever it is.
        let merge = commits.iter().find(|commit| commit.parents.len() > 1).filter(|_| !(self == Self::Reword && is_head));
        if let Some(merge) = merge {
            let count = merge.parents.len().to_string();
            return Some(message(GIT, "rebase.log.commit.editing.action.disabled.parents.description", &[&count], cx));
        }
        if let Some(problem) = of.why_not_rewritable(cx) {
            return Some(problem);
        }
        // `getProhibitedStateMessage`.
        let operation = match self {
            Self::Reword if is_head && of.state == RepositoryState::Rebasing => return None,
            Self::Reword => "rebase.log.action.operation.reword.name",
            Self::Drop | Self::Squash | Self::Rebase => "rebase.log.action.operation.rebase.name",
            Self::Fixup | Self::SquashInto => return None,
        };
        let key = match of.state {
            RepositoryState::Normal | RepositoryState::Detached => return None,
            RepositoryState::Rebasing => "rebase.log.commit.editing.action.prohibit.state.rebasing",
            RepositoryState::Merging => "rebase.log.commit.editing.action.prohibit.state.merging",
            RepositoryState::Grafting => "rebase.log.commit.editing.action.prohibit.state.grafting",
            RepositoryState::Reverting => "rebase.log.commit.editing.action.prohibit.state.reverting",
        };
        Some(message(GIT, key, &[&message(GIT, operation, &[], cx)], cx))
    }
}

/// `checkCommitsCanBeEdited`: commits have to be in the current branch, and in no protected one of a remote repository. The branches
/// `containing` each of them are given.
fn why_not_rewritable(refs: &LogRefs, containing: &[&[String]], cx: &App) -> Option<String> {
    if containing.iter().any(|branches| !branches.iter().any(|name| name == "HEAD")) {
        return Some(message(GIT, "rebase.log.commit.editing.action.commit.not.in.head.error.text", &[], cx));
    }
    let patterns = crate::update_process::git_options(cx).protected_branches;
    let protected = log_refs::protected_remote_branch(refs, &containing.concat(), &patterns)?;
    Some(message(GIT, "rebase.log.commit.editing.action.commit.pushed.to.protected.branch.error.text", &[protected], cx))
}

/// `checkHeadLinearHistory`'s errors.
fn not_linear_text(problem: &NotLinear, cx: &App) -> String {
    match problem {
        NotLinear::RootOrMerge { hash, parents } => {
            let key = "rebase.log.multiple.commit.editing.action.specific.commit.root.or.merge";
            message(GIT, key, &[&hash.to_string(), &parents.to_string()], cx)
        }
        NotLinear::NotInHead(hash) => {
            message(GIT, "rebase.log.multiple.commit.editing.action.specific.commit.not.in.head", &[&hash.to_string()], cx)
        }
    }
}

/// The branches that have a commit, as the log is read again.
struct BranchesWith {
    commit: CommitHash,
    names: Vec<String>,
    log: Entity<GitLogView>,
    reading: Option<gpui::Task<()>>,
    _log_read: gpui::Subscription,
}

impl BranchesWith {
    fn new(root: MachinePathBuf, commit: CommitHash, log: Entity<GitLogView>, cx: &mut Context<Self>) -> Self {
        let data = log.read(cx).data().clone();
        let read_again = cx.subscribe(&data, {
            let root = root.clone();
            move |this, _, event: &LogDataEvent, cx| {
                if matches!(event, LogDataEvent::Read) {
                    this.read(&root, cx);
                }
            }
        });
        let mut this = Self { commit, names: Vec::new(), log, reading: None, _log_read: read_again };
        this.read(&root, cx);
        this
    }

    fn read(&mut self, root: &MachinePath, cx: &mut Context<Self>) {
        let hashes = vec![self.commit];
        let branches = workers::ask(root, |folder| ReadGitContainingBranches { folder, hashes }, cx);
        self.reading = workers::then(branches, self, cx, |this, branches, cx| {
            this.names = branches.unwrap_or_default().pop().unwrap_or_default();
            // The dialog follows the log.
            this.log.update(cx, |_, cx| cx.notify());
        });
    }
}

/// What to do with all commits after `base`, the oldest first, to make one of `squashed`, the newest first: the others go to the
/// oldest of them (`GitRebaseTodoModel.unite`).
fn squash_plan(all: &[String], squashed: &[Commit], message: &str) -> Vec<RebaseEntry> {
    let mut model = TodoModel::of_commits(all);
    let is_squashed = |index: &usize| squashed.iter().any(|it| it.hash == all[*index]);
    let root = model.unite(&(0..all.len()).filter(is_squashed).collect::<Vec<_>>());
    model.reword(root, message.to_owned());
    model.entries()
}

/// A notification that goes once the branch is somewhere else.
pub(super) struct WhileHead {
    notification: NotificationHandle,
    head: String,
    /// The oldest commit that was made anew: it goes, too, once that is in a protected branch of a remote repository.
    first_new: Option<String>,
}

/// `checkUndoPossibility`: what keeps what it offers from being done.
async fn undo_obstacle(repository: &Repository, head: &str, first_new: Option<&str>, patterns: &str) -> Option<UndoObstacle> {
    if repository.head().await.as_deref() != Some(head) {
        return Some(UndoObstacle::HeadMoved);
    }
    let branches = repository.remote_branches_with(first_new?).await;
    let is_protected = |name: &String| {
        let name = name.split_once('/').map_or(name.as_str(), |(_, name)| name);
        crate::push_dialog::is_branch_protected(name, patterns)
    };
    branches.into_iter().find(is_protected).map(UndoObstacle::Protected)
}

/// `UndoPossibility.Impossible`.
enum UndoObstacle {
    HeadMoved,
    Protected(String),
}

/// What a notification tells about commits that were changed.
struct Report {
    editing: Editing,
    title: String,
    /// HTML.
    content: String,
    edits_again: bool,
}

impl Workbench {
    /// The commits with what the project's log knows of them.
    pub(super) fn in_log(
        &self,
        commits: impl Future<Output = Vec<Commit>> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> BoxFuture<'static, InLog> {
        let refs = self.log_view.read(cx).refs().clone();
        in_log(&self.root, &refs, commits, cx)
    }

    /// Goes on with the commits that are selected in a table, the newest first.
    pub(super) fn with_selected_commits(
        &mut self,
        table: &Entity<CommitTable>,
        window: &mut Window,
        cx: &mut Context<Self>,
        go_on: impl FnOnce(&mut Self, Vec<Commit>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let commits = table.update(cx, |table, cx| table.action_commits(cx));
        workers::then_in(commits, self, window, cx, go_on).into_iter().for_each(gpui::Task::detach);
    }

    /// Which of the menu's actions can change the commits.
    pub(super) fn can_edit<'a>(&'a self, of: &'a InLog, cx: &'a App) -> impl Fn(Editing) -> bool + 'a {
        // `GitAutoSquashCommitAction.update`: with nothing to commit there is nothing to fix up with.
        let has_changes = self.commit_view.read(cx).has_changes();
        move |editing| {
            (has_changes || !matches!(editing, Editing::Fixup | Editing::SquashInto))
                && (of.commits.len() == 1 || !editing.is_single() && !of.commits.is_empty())
                && editing.why_not(of, cx).is_none()
        }
    }

    /// `GitCommitEditingActionBase.actionPerformed`, for commits of the log or of a file's history.
    pub(super) fn edit_commits(&mut self, editing: Editing, of: InLog, window: &mut Window, cx: &mut Context<Self>) {
        // `lastCheckCommitsEditingAvailability`: what the menu can't tell is looked for once an action is chosen.
        let hashes = of.commits.iter().filter_map(|commit| CommitHash::parse(&commit.hash)).collect();
        let linear = (!editing.is_single()).then(|| workers::ask(&self.root, |folder| CheckGitLinearHistory { folder, hashes }, cx));
        let checked: BoxFuture<_> = Box::pin(async move {
            match linear {
                Some(checked) => checked.await,
                None => Some(None),
            }
        });
        let edit = move |this: &mut Self, not_linear, window: &mut Window, cx: &mut Context<Self>| {
            let Some(not_linear) = not_linear else { return };
            this.edit_checked_commits(editing, of, not_linear, window, cx);
        };
        workers::then_in(checked, self, window, cx, edit).into_iter().for_each(gpui::Task::detach);
    }

    fn edit_checked_commits(
        &mut self,
        editing: Editing,
        of: InLog,
        not_linear: Option<NotLinear>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repository) = Repository::discover(&self.root, cx) else { return };
        let not_linear = not_linear.map(|problem| not_linear_text(&problem, cx));
        if let Some(problem) = not_linear.or_else(|| why_not_rewritable(&of.refs, &[&of.with_last], cx)) {
            let options = AlertOptions {
                title: message(GIT, editing.failure_title(), &[], cx).into(),
                message: problem.into(),
                options: vec!["OK".into()],
                default: 0,
                icon: AlertIcon::Error,
                do_not_ask: None,
                help: None,
            };
            return AlertDialog::show(options, window, |_, _| {}, cx);
        }
        let is_initial = of.commits.iter().any(|commit| commit.parents.is_empty());
        let question = AlertOptions {
            title: message(GIT, "rebase.log.commit.editing.action.initial.commit.dialog.title", &[], cx).into(),
            message: message(GIT, "rebase.log.commit.editing.action.initial.commit.dialog.text", &[], cx).into(),
            // CommonBundle `button.continue` ("Con&tinue"), `button.cancel`.
            options: vec!["Con\u{1B}tinue".into(), "Cancel".into()],
            default: 0,
            icon: AlertIcon::Warning,
            do_not_ask: None,
            help: None,
        };
        cx.spawn_in(window, async move |this, cx| {
            if is_initial && !ask(&this, question, cx).await {
                return;
            }
            let head = repository.head_state().await;
            let edit = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| match editing {
                Editing::Drop => this.drop_commits(repository, head, of.commits, window, cx),
                Editing::Squash => this.squash_commits(repository, head, of.commits, window, cx),
                Editing::Fixup => this.commit_into("fixup", &of, window, cx),
                Editing::SquashInto => this.commit_into("squash", &of, window, cx),
                Editing::Reword | Editing::Rebase => {
                    let Some(commit) = of.commits.into_iter().next() else { return };
                    if editing == Editing::Reword {
                        this.reword(repository, head, commit, window, cx);
                    } else {
                        this.rebase_from(repository, commit, window, cx);
                    }
                }
            };
            this.update_in(cx, edit).ok();
        })
        .detach();
    }

    /// `validateCommitsEditable`, while a dialog for `commits`, the newest first, is open.
    fn still_editable(&self, commits: Vec<String>, head: Option<String>, cx: &mut Context<Self>) -> Rc<ErrorCheck> {
        // The log may not have read a commit yet that was just made.
        let (log, last_seen) = (self.log_view.downgrade(), self.log_view.read(cx).refs().head.clone());
        let last = commits.last().and_then(|hash| CommitHash::parse(hash));
        let branches = last.map(|last| cx.new(|cx| BranchesWith::new(self.root.clone(), last, self.log_view.clone(), cx)));
        Rc::new(move |cx| {
            let log = log.upgrade()?;
            let log = log.read(cx);
            let now = &log.refs().head;
            let count = commits.len().to_string();
            if *now != head && *now != last_seen {
                return Some(message(GIT, "rebase.log.reword.dialog.failed.repository.changed.message", &[&count], cx).into());
            }
            let last = commits.last()?;
            let patterns = crate::update_process::git_options(cx).protected_branches;
            let protected = log_refs::protected_remote_branch(log.refs(), &branches.as_ref()?.read(cx).names, &patterns)?;
            Some(message(GIT, "rebase.log.reword.dialog.failed.pushed.to.protected.message", &[&count, last, protected], cx).into())
        })
    }

    /// `GitRewordAction`: asks for the commit's new message.
    fn reword(&mut self, repository: Repository, head: GitHead, commit: Commit, window: &mut Window, cx: &mut Context<Self>) {
        let author = if commit.author.is_empty() { &commit.author_email } else { &commit.author };
        let new = NewMessage {
            title: message(GIT, "rebase.log.reword.dialog.title", &[], cx),
            label: message(GIT, "rebase.log.reword.dialog.description.label", &["1", short_hash(&commit.hash), author], cx),
            message: commit.message.clone(),
            problem: self.still_editable(vec![commit.hash.clone()], head.commit, cx),
            log: self.log_view.clone(),
        };
        let root = self.root.clone();
        let (workbench, handle) = (cx.weak_entity(), window.window_handle());
        let done = move |text: String, cx: &mut App| {
            let run = |_: gpui::AnyView, window: &mut Window, cx: &mut App| {
                workbench.update(cx, |this, cx| this.reword_to(repository, commit, text, window, cx)).ok();
            };
            handle.update(cx, run).ok();
        };
        NewCommitMessageDialog::show(&root, new, window, done, cx);
    }

    /// `GitRewordService.launchReword`.
    fn reword_to(&mut self, repository: Repository, commit: Commit, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let progress = message(GIT, "rebase.log.reword.action.progress.indicator.title", &[], cx);
        let task = {
            let (repository, hash, text) = (repository.clone(), commit.hash.clone(), text.clone());
            self.run_in_background(progress, String::new(), async move { repository.reword(&hash, &text).await }, cx)
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    // The same message.
                    Ok(Rewritten { first_new: None, .. }) => return,
                    Ok(rewritten) => {
                        replace_commit_message(&this.root, &commit.message, &text);
                        let report = Report {
                            editing: Editing::Reword,
                            title: message(GIT, "rebase.log.reword.action.notification.successful.title", &[], cx),
                            content: String::new(),
                            edits_again: rewritten.old_head == commit.hash,
                        };
                        this.tell_rewritten(repository, rewritten, report, cx);
                    }
                    Err(error) => tell_failure(Editing::Reword, &error, &cx.weak_entity(), cx),
                }
                this.refresh_branch(cx);
            })
            .ok();
        })
        .detach();
    }

    /// `launchRewordForHeads`: asks for another message of the last commit.
    pub(super) fn reword_head(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = Repository::discover(&self.root, cx) else { return };
        let task = {
            let repository = repository.clone();
            cx.background_spawn(async move {
                let head = repository.head_state().await;
                let commit = repository.commit_with(head.commit.as_deref()?).await.ok()??;
                Some((head, commit))
            })
        };
        cx.spawn_in(window, async move |this, cx| {
            let Some((head, commit)) = task.await else { return };
            this.update_in(cx, |this, window, cx| this.reword(repository, head, commit, window, cx)).ok();
        })
        .detach();
    }

    /// `GitDropLogAction.actionPerformedAfterChecks`.
    fn drop_commits(&mut self, repository: Repository, head: GitHead, commits: Vec<Commit>, window: &mut Window, cx: &mut Context<Self>) {
        let count = commits.len().to_string();
        let question = match head.branch {
            Some(branch) => {
                let branch = crate::branches_popup::quoted(&escape_html(&branch));
                message(GIT, "rebase.log.drop.action.confirmation.message", &[&count, &branch], cx)
            }
            None => message(GIT, "rebase.log.drop.action.confirmation.message.detached.head", &[&count], cx),
        };
        let options = AlertOptions {
            title: message(GIT, "rebase.log.drop.action.confirmation.title", &[&count], cx).into(),
            message: format!("<html>{question}</html>").into(),
            options: vec!["OK".into(), "Cancel".into()],
            default: 0,
            icon: AlertIcon::Warning,
            // IdeCoreBundle `dialog.options.do.not.ask`.
            do_not_ask: Some("Don't ask again".into()),
            help: Some("reference.VersionControl.Git.DropCommit"),
        };
        let (root, workbench, handle) = (self.root.clone(), cx.weak_entity(), window.window_handle());
        let drop = move |cx: &mut App| {
            let run = |_: gpui::AnyView, window: &mut Window, cx: &mut App| {
                workbench.update(cx, |this, cx| this.drop_now(repository, commits, window, cx)).ok();
            };
            handle.update(cx, run).ok();
        };
        if !is_on(&root, VcsOption::AsksToDropCommits) {
            // The window is being updated.
            return cx.defer(drop);
        }
        let answered = move |chosen: Option<usize>, never_again: bool, cx: &mut App| {
            if chosen == Some(0) {
                set_on(&root, VcsOption::AsksToDropCommits, !never_again);
                drop(cx);
            }
        };
        AlertDialog::show_checked(options, window, answered, cx);
    }

    fn drop_now(&mut self, repository: Repository, commits: Vec<Commit>, window: &mut Window, cx: &mut Context<Self>) {
        let count = commits.len().to_string();
        let subject = |commit: &Commit| {
            let subject = jolt_ui::strings::shorten_text_with_symbol(&commit.subject, SHOWN_SUBJECT, 0, "...");
            escape_html(&format!("\"{subject}\""))
        };
        let mut content = commits.iter().take(MAX_DROPPED_SHOWN).map(subject).collect::<Vec<_>>().join("<br/>");
        if commits.len() > MAX_DROPPED_SHOWN {
            content.push_str("<br/>...");
        }
        let report = Report {
            editing: Editing::Drop,
            title: message(GIT, "rebase.log.drop.success.notification.title", &[&count], cx),
            content,
            edits_again: false,
        };
        let progress = message(GIT, "rebase.log.drop.progress.indicator.title", &[&count], cx);
        let base = commits.last().and_then(|commit| commit.parents.first().cloned());
        let plan = move |all: &[String]| {
            let is_dropped = |hash: &String| commits.iter().any(|commit| commit.hash == *hash);
            let action = |hash: &String| if is_dropped(hash) { RebaseAction::Drop } else { RebaseAction::Pick };
            Ok(all.iter().map(|hash| RebaseEntry { commit: hash.clone(), action: action(hash) }).collect())
        };
        self.rewrite(repository, base, plan, progress, report, |_, _, _| {}, window, cx);
    }

    /// `GitSquashLogAction.actionPerformedAfterChecks`.
    fn squash_commits(&mut self, repository: Repository, head: GitHead, commits: Vec<Commit>, window: &mut Window, cx: &mut Context<Self>) {
        let messages: Vec<&str> = commits.iter().map(|commit| commit.message.as_str()).collect();
        let new = NewMessage {
            title: message(GIT, "rebase.log.squash.new.message.dialog.title", &[], cx),
            label: message(GIT, "rebase.log.squash.new.message.dialog.label", &[], cx),
            message: squashed_message(&messages),
            problem: self.still_editable(commits.iter().map(|commit| commit.hash.clone()).collect(), head.commit, cx),
            log: self.log_view.clone(),
        };
        let root = self.root.clone();
        let (workbench, handle) = (cx.weak_entity(), window.window_handle());
        let done = move |text: String, cx: &mut App| {
            let run = |_: gpui::AnyView, window: &mut Window, cx: &mut App| {
                workbench.update(cx, |this, cx| this.squash_to(repository, commits, text, window, cx)).ok();
            };
            handle.update(cx, run).ok();
        };
        NewCommitMessageDialog::show(&root, new, window, done, cx);
    }

    fn squash_to(&mut self, repository: Repository, commits: Vec<Commit>, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = commits.last().map(|commit| commit.hash.clone()) else { return };
        let base = commits.last().and_then(|commit| commit.parents.first().cloned());
        let report = Report {
            editing: Editing::Squash,
            title: message(GIT, "rebase.log.squash.success.notification.title", &[], cx),
            content: String::new(),
            edits_again: false,
        };
        let progress = message(GIT, "rebase.log.squash.progress.indicator.title", &[], cx);
        let plan = move |all: &[String]| Ok(squash_plan(all, &commits, &text));
        // `focusCommitWhenReady`.
        let go_to = move |this: &mut Self, rewritten: &Rewritten, cx: &mut Context<Self>| {
            if let Some(hash) = rewritten.commits.get(&root).cloned() {
                let target = crate::log_view::CommitTarget { hash, path: None, is_text: false };
                this.shown_log().clone().update(cx, |log, cx| log.show_commit(target, cx));
            }
        };
        self.rewrite(repository, base, plan, progress, report, go_to, window, cx);
    }

    /// `interactivelyRebaseUsingLog`: shows the commits from `commit` on, the oldest first, and does what the user makes of the list.
    fn rebase_from(&mut self, repository: Repository, commit: Commit, window: &mut Window, cx: &mut Context<Self>) {
        let base = commit.parents.first().cloned();
        let progress = message(GIT, "rebase.progress.indicator.preparing.title", &[], cx);
        let work = {
            let (repository, base) = (repository.clone(), base.clone());
            async move {
                let GitCommitsToRebase { commits, arranges_fixups, branches } = repository.commits_to_rebase(base.as_deref()).await?;
                let model = TodoModel::new(&commits, arranges_fixups, &branches);
                Ok((commits, model))
            }
        };
        let task = self.run_in_background(progress, String::new(), work, cx);
        cx.spawn_in(window, async move |this, cx| {
            let read: jolt_git::Result<_> = task.await;
            this.update_in(cx, |this, window, cx| {
                let (commits, model) = match read {
                    Ok(read) => read,
                    Err(error) => {
                        let title = message(GIT, Editing::Rebase.failure_title(), &[], cx);
                        return notify_error(&cx.weak_entity(), "git.rebase.failed", &title, &error.presentable(), cx);
                    }
                };
                let (workbench, handle, root) = (cx.weak_entity(), window.window_handle(), this.root.clone());
                let shown = commits.iter().map(|commit| commit.hash.clone()).collect::<Vec<_>>();
                let git = repository.clone();
                let done = move |entries: Vec<RebaseEntry>, cx: &mut App| {
                    let run = |_: gpui::AnyView, window: &mut Window, cx: &mut App| {
                        workbench.update(cx, |this, cx| this.rebase_by_list(git, base, shown, entries, window, cx)).ok();
                    };
                    handle.update(cx, run).ok();
                };
                InteractiveRebaseDialog::show(repository, &root, commits, model, window, done, cx);
            })
            .ok();
        })
        .detach();
    }

    /// `GitRebaseCheckinHandlerFactory.checkinSuccessful`.
    pub(super) fn rebase_after_commit(&mut self, commit: Commit, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = Repository::discover(&self.root, cx) else { return };
        self.rebase_from(repository, commit, window, cx);
    }

    /// Does what the list says, unless there are other commits now than those that it was made from.
    fn rebase_by_list(
        &mut self,
        repository: Repository,
        base: Option<String>,
        shown: Vec<String>,
        entries: Vec<RebaseEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let report = Report {
            editing: Editing::Rebase,
            title: message(GIT, "in.memory.rebase.log.interactive.action.notification.successful", &[], cx),
            content: String::new(),
            edits_again: false,
        };
        let progress = message(GIT, "rebase.progress.indicator.title", &[], cx);
        let changed = message(GIT, "rebase.log.reword.action.notification.undo.not.allowed.repository.changed.message", &[], cx);
        let plan = move |all: &[String]| if *all == shown { Ok(entries) } else { Err(jolt_git::Error(changed)) };
        self.rewrite(repository, base, plan, progress, report, |_, _, _| {}, window, cx);
    }

    /// Makes the commits after `base` anew as `plan` tells for them, the oldest first, with git's rebase where that is needed
    /// (`executeInMemoryWithFallback`), and reports it.
    #[allow(clippy::too_many_arguments)]
    fn rewrite(
        &mut self,
        repository: Repository,
        base: Option<String>,
        plan: impl FnOnce(&[String]) -> jolt_git::Result<Vec<RebaseEntry>> + Send + 'static,
        progress: String,
        report: Report,
        done: impl FnOnce(&mut Self, &Rewritten, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editors.update(cx, |editors, cx| editors.save_all(SaveReason::Asked, window, cx));
        let task = {
            let (repository, base) = (repository.clone(), base.clone());
            let work = async move {
                let entries = plan(&repository.commits_after(base.as_deref()).await?)?;
                Ok((repository.rewrite(base.as_deref(), &entries).await?, entries))
            };
            self.run_in_background(progress, String::new(), work, cx)
        };
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx: &mut AsyncWindowContext| {
            let result: jolt_git::Result<_> = task.await;
            let result = match result {
                Ok((None, entries)) => {
                    let (workbench, step) = (this.clone(), GitRebaseStep::Edit { base, entries });
                    let git = repository.clone();
                    let run = |window: &mut Window, cx: &mut App| rebase_process::run(git, step, window.window_handle(), workbench, cx);
                    let Ok(run) = cx.update(run) else { return };
                    // What came of it otherwise is told already.
                    let Some(rewritten) = run.await else { return };
                    Ok(rewritten)
                }
                Ok((Some(rewritten), _)) => Ok(rewritten),
                Err(error) => Err(error),
            };
            this.update(cx, |this, cx| {
                this.refresh_branch(cx);
                match result {
                    Ok(rewritten) => {
                        done(this, &rewritten, cx);
                        this.tell_rewritten(repository, rewritten, report, cx);
                    }
                    Err(error) => tell_failure(report.editing, &error, &cx.weak_entity(), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// `GitCommitEditingOperationResult.Complete.notifySuccess`.
    fn tell_rewritten(&mut self, repository: Repository, rewritten: Rewritten, report: Report, cx: &mut Context<Self>) {
        let mut notification =
            Notification::new(crate::git_operations::VCS_NOTIFICATIONS, report.title, report.content, NotificationType::Information);
        notification.display_id = Some("git.commit.edit.success".into());
        let handle = notification.handle.clone();
        self.expire_with_head(handle.clone(), rewritten.new_head.clone(), rewritten.first_new.clone());
        let rewritten_anything = rewritten.new_head != rewritten.old_head;
        let workbench = cx.weak_entity();
        let undo = {
            let workbench = workbench.clone();
            move |window: &mut Window, cx: &mut App| {
                let (repository, rewritten, handle) = (repository.clone(), rewritten.clone(), handle.clone());
                workbench.update(cx, |this, cx| this.undo_rewriting(repository, rewritten, report.editing, handle, window, cx)).ok();
            }
        };
        let text = |key: &str| message(GIT, key, &[], cx);
        let undo = NotificationAction::expiring(text("action.NotificationAction.GitRewordOperation.text.undo"), undo);
        if rewritten_anything {
            // It goes once it is undone.
            notification.actions.push(NotificationAction { expire: false, ..undo });
        }
        if report.edits_again {
            let again = move |window: &mut Window, cx: &mut App| _ = workbench.update(cx, |this, cx| this.reword_head(window, cx));
            let text = text("action.NotificationAction.GitRewordOperation.text.edit.again");
            notification.actions.push(NotificationAction::expiring(text, again));
        }
        notify(&cx.weak_entity(), notification, cx);
    }

    /// `undoInBackground`.
    fn undo_rewriting(
        &mut self,
        repository: Repository,
        rewritten: Rewritten,
        editing: Editing,
        notification: NotificationHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let [progress, impossible, failed] = editing.undo_titles().map(|key| message(GIT, key, &[], cx));
        let patterns = crate::update_process::git_options(cx).protected_branches;
        self.editors.update(cx, |editors, cx| editors.save_all(SaveReason::Asked, window, cx));
        let work = async move {
            match undo_obstacle(&repository, &rewritten.new_head, rewritten.first_new.as_deref(), &patterns).await {
                Some(obstacle) => Err(obstacle),
                None => Ok(repository.undo_rewriting(&rewritten).await),
            }
        };
        let task = self.run_in_background(progress, String::new(), work, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    Err(UndoObstacle::HeadMoved) => {
                        let key = "rebase.log.reword.action.notification.undo.not.allowed.repository.changed.message";
                        let id = "git.rebase.commit.edit.undo.error.repo.changed";
                        notify_error(&cx.weak_entity(), id, &impossible, &message(GIT, key, &[], cx), cx);
                    }
                    Err(UndoObstacle::Protected(branch)) => {
                        let key = "rebase.log.undo.impossible.pushed.to.protected.branch.notification.text";
                        let id = "git.rebase.commit.edit.undo.error.protected.branch";
                        notify_error(&cx.weak_entity(), id, &impossible, &message(GIT, key, &[&branch], cx), cx);
                    }
                    Ok(Err(error)) => {
                        return notify_error(&cx.weak_entity(), "git.rebase.commit.edit.undo.error", &failed, &error.presentable(), cx);
                    }
                    Ok(Ok(())) => {}
                }
                this.notifications.update(cx, |balloons, cx| balloons.expire(&notification, cx));
                this.refresh_branch(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Has a notification go once the branch isn't at `head` any more, or `first_new` is in a protected branch.
    pub(super) fn expire_with_head(&mut self, notification: NotificationHandle, head: String, first_new: Option<String>) {
        self.while_head.retain(|it| !it.notification.is_gone());
        self.while_head.push(WhileHead { notification, head, first_new });
    }

    /// `GitRepositoryChangeListener`: the notifications go whose offer can't be taken any more.
    pub(super) fn expire_notifications(&mut self, cx: &mut Context<Self>) {
        self.while_head.retain(|it| !it.notification.is_gone());
        if self.while_head.is_empty() {
            return;
        }
        let Some(repository) = Repository::discover(&self.root, cx) else { return };
        let patterns = crate::update_process::git_options(cx).protected_branches;
        let known: Vec<_> = self.while_head.iter().map(|it| (it.head.clone(), it.first_new.clone())).collect();
        let task = cx.background_spawn(async move {
            let mut over = HashSet::new();
            for (head, first_new) in known {
                if undo_obstacle(&repository, &head, first_new.as_deref(), &patterns).await.is_some() {
                    over.insert(head);
                }
            }
            over
        });
        cx.spawn(async move |this, cx| {
            let over = task.await;
            this.update(cx, |this, cx| {
                let (gone, kept): (Vec<_>, Vec<_>) =
                    std::mem::take(&mut this.while_head).into_iter().partition(|it| over.contains(&it.head));
                this.while_head = kept;
                this.notifications.update(cx, |balloons, cx| gone.iter().for_each(|it| balloons.expire(&it.notification, cx)));
            })
            .ok();
        })
        .detach();
    }

    /// `GitAutoSquashCommitAction`, in the Commit window, as there is no commit dialog: the local changes' commit gets a message that
    /// says into which one it goes.
    fn commit_into(&mut self, kind: &str, of: &InLog, window: &mut Window, cx: &mut Context<Self>) {
        let Some(commit) = of.commits.first() else { return };
        let text = format!("{kind}! {}", commit.subject);
        // `GitRebaseAfterCommitExecutor` is only there where a rebase isn't refused (`getProhibitedStateMessage`).
        let fixed = Editing::Rebase.why_not(of, cx).is_none().then(|| commit.clone());
        self.show_tool_window("Commit", window, cx);
        self.commit_view.update(cx, |view, cx| view.start_message(&text, fixed, window, cx));
    }
}

fn tell_failure(editing: Editing, error: &jolt_git::Error, project: &WeakEntity<Workbench>, cx: &mut App) {
    // `GitRebaseProcess.showFatalError`'s.
    notify_error(project, "git.rebase.failed", &message(GIT, editing.rewriting_failure_title(), &[], cx), &error.presentable(), cx);
}

/// `GitCommitSuccessNotificationRewordProvider`: a commit's notification offers to change its message for as long as it is the last one.
pub(super) fn offer_reword(notification: &mut Notification, commit: String, workbench: WeakEntity<Workbench>, cx: &mut App) {
    let text = message(GIT, "action.Git.Reword.Commit.text", &[], cx);
    let reword = {
        let workbench = workbench.clone();
        move |window: &mut Window, cx: &mut App| _ = workbench.update(cx, |this, cx| this.reword_head(window, cx))
    };
    notification.actions.push(NotificationAction::expiring(text, reword));
    let handle = notification.handle.clone();
    // The window may be being updated.
    cx.defer(move |cx| _ = workbench.update(cx, |this, _| this.expire_with_head(handle, commit, None)));
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::test_support::{commit, git, load_texts, repository};

    #[test]
    fn squashed_commits_go_to_the_oldest() {
        let all = ["a", "b", "c", "d", "e"].map(str::to_owned);
        let commit = |hash: &str| Commit {
            hash: hash.into(),
            parents: Vec::new(),
            author: String::new(),
            author_email: String::new(),
            author_time: 0,
            committer: String::new(),
            committer_email: String::new(),
            commit_time: 0,
            subject: String::new(),
            message: String::new(),
        };
        let plan = squash_plan(&all, &[commit("e"), commit("d"), commit("b")], "new");
        let shown: Vec<_> = plan.iter().map(|entry| format!("{} {}", entry.action.command(), entry.commit)).collect();
        assert_eq!(shown, ["pick a", "reword b", "fixup d", "fixup e", "pick c"]);
        assert_eq!(plan[1].action, RebaseAction::Reword("new".to_owned()));
    }

    #[gpui::test]
    async fn says_what_keeps_commits_from_being_changed(cx: &mut TestAppContext) {
        crate::test_support::connect(cx);
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
        });
        let (folder, repository) = repository(&[("a", "one\n")]);
        let path = folder.path();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(repository.root()));
        commit(MachinePath::new(path), &[("a", "two\n")], "second");
        git(MachinePath::new(path), &["checkout", "-q", "-b", "side"]);
        commit(MachinePath::new(path), &[("b", "b\n")], "aside");
        git(MachinePath::new(path), &["checkout", "-q", "main"]);
        commit(MachinePath::new(path), &[("c", "c\n")], "third");
        git(MachinePath::new(path), &["merge", "-q", "--no-edit", "side"]);
        commit(MachinePath::new(path), &[("a", "three\n")], "fourth");
        commit(MachinePath::new(path), &[("a", "four\n")], "fifth");
        git(MachinePath::new(path), &["checkout", "-q", "-b", "other", "HEAD~1"]);
        commit(MachinePath::new(path), &[("d", "d\n")], "elsewhere");
        git(MachinePath::new(path), &["checkout", "-q", "main"]);
        git(MachinePath::new(path), &["update-ref", "refs/remotes/origin/main", "HEAD~3"]);
        let view = cx.new(|cx| crate::log_view::GitLogView::new(repository.root().to_path_buf().into(), cx));
        view.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked();
        let refs = cx.read(|cx| view.read(cx).refs().clone());
        let all = repository.recent_commits(100).unwrap().commits;
        let commits = |subjects: &[&str]| -> Vec<Commit> {
            subjects.iter().map(|subject| all.iter().find(|commit| commit.subject.starts_with(subject)).unwrap().clone()).collect()
        };
        let normal = RepositoryState::Normal;
        let pushed = "The commit is already pushed to protected branch 'origin/main'";
        for (editing, subjects, state, problem) in [
            (Editing::Drop, &["fifth", "fourth"][..], normal, None),
            (Editing::Reword, &["elsewhere"], normal, Some("The commit is not in the current branch")),
            (Editing::Drop, &["fifth", "elsewhere"], normal, Some("The commit is not in the current branch")),
            (Editing::Drop, &["fifth", "Merge"], normal, Some("Selected commit has 2 parents")),
            (Editing::Fixup, &["second"], normal, Some(pushed)),
            (Editing::Drop, &["fifth"], RepositoryState::Merging, Some("Cannot rebase during merge")),
            (Editing::Reword, &["fourth"], RepositoryState::Rebasing, Some("Cannot reword during rebase")),
            (Editing::Reword, &["fifth"], RepositoryState::Rebasing, None),
            (Editing::Fixup, &["fifth"], RepositoryState::Merging, None),
        ] {
            let mut of =
                cx.update(|cx| in_log(MachinePath::new(repository.root()), &refs, std::future::ready(commits(subjects)), cx)).await;
            assert_eq!(of.state, normal);
            of.state = state;
            assert_eq!(cx.read(|cx| editing.why_not(&of, cx)).as_deref(), problem, "{subjects:?}");
        }

        // What the menu can't tell yet: the commits on the way.
        for (subjects, problem) in [
            (["fifth", "fourth"], None),
            (["fifth", "aside"], Some(format!("Commit {} has 2 parents", commits(&["Merge"])[0].hash))),
            (["fifth", "elsewhere"], Some(format!("Commit {} has 2 parents", commits(&["Merge"])[0].hash))),
        ] {
            let hashes = commits(&subjects).iter().filter_map(|commit| CommitHash::parse(&commit.hash)).collect();
            let checked = cx
                .update(|cx| workers::ask(MachinePath::new(repository.root()), |folder| CheckGitLinearHistory { folder, hashes }, cx))
                .await;
            assert_eq!(cx.read(|cx| checked.unwrap().map(|checked| not_linear_text(&checked, cx))), problem);
        }
    }

    #[gpui::test]
    fn an_offer_ends_once_the_branch_moves(cx: &mut gpui::TestAppContext) {
        let (folder, repository) = repository(&[("a", "one\n")]);
        let path = folder.path();
        commit(MachinePath::new(path), &[("a", "two\n")], "second");
        let head = repository.head().unwrap();
        let at = crate::test_support::on_worker(&repository, cx);
        let obstacle = || crate::test_support::wait(undo_obstacle(&at, &head, Some(&head), "main;release/*"), cx);
        assert!(obstacle().is_none());
        git(MachinePath::new(path), &["update-ref", "refs/remotes/origin/topic", "HEAD"]);
        assert!(obstacle().is_none());
        git(MachinePath::new(path), &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert!(matches!(obstacle(), Some(UndoObstacle::Protected(branch)) if branch == "origin/main"));
        commit(MachinePath::new(path), &[("a", "three\n")], "third");
        assert!(matches!(obstacle(), Some(UndoObstacle::HeadMoved)));
    }
}
