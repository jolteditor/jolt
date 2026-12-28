// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/rebase/GitAutoSquashCommitAction.kt
// - plugins/git4idea/backend/src/rebase/GitCommitFixupBySubjectAction.kt
// - plugins/git4idea/backend/src/rebase/GitCommitSquashBySubjectAction.kt
// - plugins/git4idea/backend/src/rebase/GitRewordAction.kt
// - plugins/git4idea/backend/src/rebase/GitRewordService.kt
// - plugins/git4idea/backend/src/rebase/GitSingleCommitEditingAction.kt
// - plugins/git4idea/backend/src/rebase/GitSquashedCommitsMessage.kt
// - plugins/git4idea/backend/src/rebase/log/GitCommitEditingActionBase.kt
// - plugins/git4idea/backend/src/rebase/log/GitCommitEditingNotifications.kt
// - plugins/git4idea/backend/src/rebase/log/GitCommitEditingOperationResult.kt
// - plugins/git4idea/backend/src/rebase/log/GitCommitSuccessNotificationRewordProvider.kt
// - plugins/git4idea/backend/src/rebase/log/GitNewCommitMessageActionDialog.kt (validateCommitsEditable)
// - plugins/git4idea/backend/src/rebase/log/drop/GitDropLogAction.kt
// - plugins/git4idea/backend/src/rebase/log/squash/GitSquashLogAction.kt

//! Changes commits of the current branch from the log: gives them another message, drops them or makes several one. The commits after
//! them are made anew, which can be taken back for as long as the branch stays where it is then.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{AsyncWindowContext, WeakEntity};
use jolt_git::{Commit, RebaseAction, RebaseEntry, Repository, RepositoryState, Rewritten};
use jolt_settings::vcs_configuration::{VcsOption, is_on, replace_commit_message, set_on};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::ErrorCheck;
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationHandle, NotificationType, escape_html};

use super::applying::ask;
use super::*;
use crate::change_diff::short_hash;
use crate::editor_area::SaveReason;
use crate::log_data::WholeLog;
use crate::main_menu::message;
use crate::new_commit_message_dialog::{NewCommitMessageDialog, NewMessage};
use crate::rebase_process::{self, RebaseStep};

const GIT: &str = "messages.GitBundle";
/// `GitDropLogAction.MAX_COMMITS_IN_NOTIFICATION`, and how much of their subjects it shows.
const MAX_DROPPED_SHOWN: usize = 10;
const SHOWN_SUBJECT: usize = 40;
/// `GitSquashedCommitsMessage.REBASE_SQUASH_SEPARATOR`.
const SEPARATOR: &str = "\n\n\n";

/// What the log's menu does with commits (`GitCommitEditingActionBase`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Editing {
    Reword,
    Fixup,
    SquashInto,
    Drop,
    Squash,
}

impl Editing {
    pub fn of_action(id: &str) -> Option<Self> {
        Some(match id {
            "Git.Reword.Commit" => Self::Reword,
            "Git.Fixup.To.Commit" => Self::Fixup,
            "Git.Squash.Into.Commit" => Self::SquashInto,
            "Git.Drop.Commits" => Self::Drop,
            "Git.Squash.Commits" => Self::Squash,
            _ => return None,
        })
    }

    /// Whether it is for one commit (`GitSingleCommitEditingAction`).
    fn is_single(self) -> bool {
        matches!(self, Self::Reword | Self::Fixup | Self::SquashInto)
    }

    /// `getFailureTitle`.
    fn failure_title(self) -> &'static str {
        match self {
            Self::Reword => "rebase.log.reword.action.failure.title",
            Self::Fixup => "rebase.log.create.fixup.commit.action.failure.title",
            Self::SquashInto => "rebase.log.create.squash.commit.action.failure.title",
            Self::Drop => "rebase.log.drop.action.failure.title",
            Self::Squash => "rebase.log.squash.action.failure.title",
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
            _ => [
                "rebase.log.reword.action.progress.indicator.undo.title",
                "rebase.log.reword.action.notification.undo.not.allowed.title",
                "rebase.log.reword.action.notification.undo.failed.title",
            ],
        }
    }

    /// `checkCommitsEditingAvailability`: what keeps the commits, the newest first, from being changed, if anything does.
    pub fn why_not(self, log: &WholeLog, commits: &[Commit], state: RepositoryState, cx: &App) -> Option<String> {
        let (first, last) = (commits.first()?, commits.last()?);
        let is_head = log.refs.head.as_ref() == Some(&first.hash);
        let count = commits.len().to_string();
        if log.refs.head.is_none() {
            return Some(message(GIT, "rebase.log.multiple.commit.editing.action.cant.find.head", &[&count], cx));
        }
        // The last commit can be amended, whatever it is.
        let merge = commits.iter().find(|commit| commit.parents.len() > 1).filter(|_| !(self == Self::Reword && is_head));
        if let Some(merge) = merge {
            let count = merge.parents.len().to_string();
            return Some(message(GIT, "rebase.log.commit.editing.action.disabled.parents.description", &[&count], cx));
        }
        if let Some(problem) = why_not_rewritable(log, &[&first.hash, &last.hash], cx) {
            return Some(problem);
        }
        // `getProhibitedStateMessage`.
        let operation = match self {
            Self::Reword if is_head && state == RepositoryState::Rebasing => return None,
            Self::Reword => "rebase.log.action.operation.reword.name",
            Self::Drop | Self::Squash => "rebase.log.action.operation.rebase.name",
            Self::Fixup | Self::SquashInto => return None,
        };
        let key = match state {
            RepositoryState::Normal | RepositoryState::Detached => return None,
            RepositoryState::Rebasing => "rebase.log.commit.editing.action.prohibit.state.rebasing",
            RepositoryState::Merging => "rebase.log.commit.editing.action.prohibit.state.merging",
            RepositoryState::Grafting => "rebase.log.commit.editing.action.prohibit.state.grafting",
            RepositoryState::Reverting => "rebase.log.commit.editing.action.prohibit.state.reverting",
        };
        Some(message(GIT, key, &[&message(GIT, operation, &[], cx)], cx))
    }

    /// `lastCheckCommitsEditingAvailability`: the same once it is chosen.
    fn why_not_now(self, log: &WholeLog, commits: &[Commit], cx: &App) -> Option<String> {
        let last = commits.last()?;
        let problem = if self.is_single() { None } else { why_not_linear(log, commits, cx) };
        problem.or_else(|| why_not_rewritable(log, &[&last.hash], cx))
    }
}

/// `checkCommitsCanBeEdited`: commits have to be in the current branch, and in no protected one of a remote repository.
pub(super) fn why_not_rewritable(log: &WholeLog, commits: &[&str], cx: &App) -> Option<String> {
    let containing = log.containing_branches(commits);
    if containing.iter().any(|branches| !branches.iter().any(|name| name == "HEAD")) {
        return Some(message(GIT, "rebase.log.commit.editing.action.commit.not.in.head.error.text", &[], cx));
    }
    let patterns = crate::update_process::git_options(cx).protected_branches;
    let protected = log.refs.protected_remote_branch(&containing.concat(), &patterns)?;
    Some(message(GIT, "rebase.log.commit.editing.action.commit.pushed.to.protected.branch.error.text", &[protected], cx))
}

/// `checkHeadLinearHistory`: down from the last commit there is neither a merge nor the first one before all of `commits` are found.
fn why_not_linear(log: &WholeLog, commits: &[Commit], cx: &App) -> Option<String> {
    let mut wanted: HashSet<&str> = commits.iter().map(|commit| commit.hash.as_str()).collect();
    let all: HashMap<&str, &Commit> = log.commits.iter().map(|commit| (commit.hash.as_str(), commit)).collect();
    let mut at = log.refs.head.as_deref()?;
    while let Some(commit) = all.get(at).filter(|_| !wanted.is_empty()) {
        let [parent] = commit.parents.as_slice() else {
            let count = commit.parents.len().to_string();
            return Some(message(
                GIT,
                "rebase.log.multiple.commit.editing.action.specific.commit.root.or.merge",
                &[&commit.hash, &count],
                cx,
            ));
        };
        wanted.remove(commit.hash.as_str());
        at = parent;
    }
    let missing = commits.iter().find(|commit| wanted.contains(commit.hash.as_str()))?;
    Some(message(GIT, "rebase.log.multiple.commit.editing.action.specific.commit.not.in.head", &[&missing.hash], cx))
}

/// `GitSquashedCommitsMessage`: what a commit's message says about the one that it is to go into.
fn autosquash_target(message: &str) -> Option<&str> {
    let subject = message.lines().next()?;
    ["fixup! ", "squash! ", "amend! "].iter().find_map(|prefix| subject.strip_prefix(prefix)).filter(|target| !target.is_empty())
}

/// `prettySquash`: the messages after one another, each once, without the subjects that only say into which of them they go.
fn squashed_message(messages: &[&str]) -> String {
    let subjects: HashSet<&str> = messages
        .iter()
        .filter(|message| autosquash_target(message).is_none())
        .map(|message| message.lines().next().unwrap_or_default())
        .collect();
    let mut shown: Vec<&str> = Vec::new();
    for message in messages {
        let is_part = autosquash_target(message).is_some_and(|target| subjects.contains(target));
        let message = if is_part { message.split_once('\n').map_or("", |(_, body)| body.trim()) } else { message };
        if (!is_part || !message.is_empty()) && !shown.contains(&message) {
            shown.push(message);
        }
    }
    shown.join(SEPARATOR)
}

/// What to do with all commits after `base`, the oldest first, to make one of `squashed`, the newest first: the others go to the
/// oldest of them (`GitRebaseTodoModel.unite`).
fn squash_plan(all: &[String], squashed: &[Commit], message: &str) -> Vec<RebaseEntry> {
    let is_squashed = |commit: &String| squashed.iter().any(|it| it.hash == *commit);
    let entry = |commit: &String, action| RebaseEntry { commit: commit.clone(), action };
    let mut plan = Vec::with_capacity(all.len());
    let mut parts = all.iter().filter(|commit| is_squashed(commit));
    let root = parts.next();
    for commit in all {
        if Some(commit) == root {
            plan.push(entry(commit, RebaseAction::Reword(message.to_owned())));
            plan.extend(parts.by_ref().map(|part| entry(part, RebaseAction::Fixup)));
        } else if !is_squashed(commit) {
            plan.push(entry(commit, RebaseAction::Pick));
        }
    }
    plan
}

/// A notification that goes once the branch is somewhere else.
pub(super) struct WhileHead {
    notification: NotificationHandle,
    head: String,
    /// The oldest commit that was made anew: it goes, too, once that is in a protected branch of a remote repository.
    first_new: Option<String>,
}

impl WhileHead {
    /// `checkUndoPossibility`: what keeps what it offers from being done.
    fn obstacle(&self, repository: &Repository, patterns: &str) -> Option<UndoObstacle> {
        if repository.head().as_ref() != Some(&self.head) {
            return Some(UndoObstacle::HeadMoved);
        }
        let branches = repository.remote_branches_with(self.first_new.as_ref()?);
        let is_protected = |name: &String| {
            let name = name.split_once('/').map_or(name.as_str(), |(_, name)| name);
            crate::push_dialog::is_branch_protected(name, patterns)
        };
        branches.into_iter().find(is_protected).map(UndoObstacle::Protected)
    }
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
    /// Which of the menu's actions can change the commits, the newest first.
    pub(super) fn can_edit<'a>(&'a self, commits: &'a [Commit], cx: &'a App) -> impl Fn(Editing) -> bool + 'a {
        let state = Repository::discover(&self.root).map_or(RepositoryState::Normal, |repository| repository.state());
        // `GitAutoSquashCommitAction.update`: with nothing to commit there is nothing to fix up with.
        let has_changes = self.commit_view.read(cx).has_changes();
        move |editing| {
            (has_changes || !matches!(editing, Editing::Fixup | Editing::SquashInto))
                && (commits.len() == 1 || !editing.is_single() && !commits.is_empty())
                && editing.why_not(self.log_view.read(cx).whole_log(), commits, state, cx).is_none()
        }
    }

    /// `GitCommitEditingActionBase.actionPerformed`, for commits of the log or of a file's history, the newest first.
    pub(super) fn edit_commits(&mut self, editing: Editing, commits: Vec<Commit>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = Repository::discover(&self.root) else { return };
        if let Some(problem) = editing.why_not_now(self.log_view.read(cx).whole_log(), &commits, cx) {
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
        let is_initial = commits.iter().any(|commit| commit.parents.is_empty());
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
            let edit = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| match (editing, commits) {
                (Editing::Drop, commits) => this.drop_commits(repository, commits, window, cx),
                (Editing::Squash, commits) => this.squash_commits(repository, commits, window, cx),
                (editing, commits) => {
                    let Some(commit) = commits.into_iter().next() else { return };
                    match editing {
                        Editing::Reword => this.reword(repository, commit, window, cx),
                        Editing::Fixup => this.commit_into("fixup", &commit, window, cx),
                        _ => this.commit_into("squash", &commit, window, cx),
                    }
                }
            };
            this.update_in(cx, edit).ok();
        })
        .detach();
    }

    /// `validateCommitsEditable`, while a dialog for `commits`, the newest first, is open.
    fn still_editable(&self, commits: Vec<String>, head: Option<String>, cx: &App) -> Rc<ErrorCheck> {
        // The log may not have read a commit yet that was just made.
        let (log, last_seen) = (self.log_view.downgrade(), self.log_view.read(cx).refs().head.clone());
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
            let protected = log.refs().protected_remote_branch(&log.containing_branches(last), &patterns)?;
            Some(message(GIT, "rebase.log.reword.dialog.failed.pushed.to.protected.message", &[&count, last, protected], cx).into())
        })
    }

    /// `GitRewordAction`: asks for the commit's new message.
    fn reword(&mut self, repository: Repository, commit: Commit, window: &mut Window, cx: &mut Context<Self>) {
        let head = repository.head();
        let author = if commit.author.is_empty() { &commit.author_email } else { &commit.author };
        let new = NewMessage {
            title: message(GIT, "rebase.log.reword.dialog.title", &[], cx),
            label: message(GIT, "rebase.log.reword.dialog.description.label", &["1", short_hash(&commit.hash), author], cx),
            message: commit.message.clone(),
            problem: self.still_editable(vec![commit.hash.clone()], head, cx),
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
            self.run_in_background(progress, String::new(), move || repository.reword(&hash, &text), cx)
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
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
                        this.tell_rewritten(repository, rewritten, report, window, cx);
                    }
                    Err(error) => tell_failure(Editing::Reword, &error, window, cx),
                }
                this.refresh_branch(cx);
            })
            .ok();
        })
        .detach();
    }

    /// `launchRewordForHeads`: asks for another message of the last commit.
    pub(super) fn reword_head(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = Repository::discover(&self.root) else { return };
        let task = {
            let repository = repository.clone();
            cx.background_spawn(async move { repository.head_commit().ok().flatten() })
        };
        cx.spawn_in(window, async move |this, cx| {
            let Some(commit) = task.await else { return };
            this.update_in(cx, |this, window, cx| this.reword(repository, commit, window, cx)).ok();
        })
        .detach();
    }

    /// `GitDropLogAction.actionPerformedAfterChecks`.
    fn drop_commits(&mut self, repository: Repository, commits: Vec<Commit>, window: &mut Window, cx: &mut Context<Self>) {
        let count = commits.len().to_string();
        let question = match repository.current_branch() {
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
            all.iter().map(|hash| RebaseEntry { commit: hash.clone(), action: action(hash) }).collect()
        };
        self.rewrite(repository, base, plan, progress, report, |_, _, _| {}, window, cx);
    }

    /// `GitSquashLogAction.actionPerformedAfterChecks`.
    fn squash_commits(&mut self, repository: Repository, commits: Vec<Commit>, window: &mut Window, cx: &mut Context<Self>) {
        let head = repository.head();
        let messages: Vec<&str> = commits.iter().map(|commit| commit.message.as_str()).collect();
        let new = NewMessage {
            title: message(GIT, "rebase.log.squash.new.message.dialog.title", &[], cx),
            label: message(GIT, "rebase.log.squash.new.message.dialog.label", &[], cx),
            message: squashed_message(&messages),
            problem: self.still_editable(commits.iter().map(|commit| commit.hash.clone()).collect(), head, cx),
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
        let plan = move |all: &[String]| squash_plan(all, &commits, &text);
        // `focusCommitWhenReady`.
        let go_to = move |this: &mut Self, rewritten: &Rewritten, cx: &mut Context<Self>| {
            if let Some(hash) = rewritten.commits.get(&root).cloned() {
                let target = crate::log_view::CommitTarget { hash, path: None, is_text: false };
                this.log_view.update(cx, |log, cx| log.show_commit(target, cx));
            }
        };
        self.rewrite(repository, base, plan, progress, report, go_to, window, cx);
    }

    /// Makes the commits after `base` anew as `plan` tells for them, the oldest first, with git's rebase where that is needed
    /// (`executeInMemoryWithFallback`), and reports it.
    #[allow(clippy::too_many_arguments)]
    fn rewrite(
        &mut self,
        repository: Repository,
        base: Option<String>,
        plan: impl FnOnce(&[String]) -> Vec<RebaseEntry> + Send + 'static,
        progress: String,
        report: Report,
        done: impl FnOnce(&mut Self, &Rewritten, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editors.update(cx, |editors, cx| editors.save_all(SaveReason::Asked, window, cx));
        let task = {
            let (repository, base) = (repository.clone(), base.clone());
            let work = move || {
                let entries = plan(&repository.commits_after(base.as_deref())?);
                Ok((repository.rewrite(base.as_deref(), &entries)?, entries))
            };
            self.run_in_background(progress, String::new(), work, cx)
        };
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx: &mut AsyncWindowContext| {
            let result: jolt_git::Result<_> = task.await;
            let result = match result {
                Ok((None, entries)) => {
                    let (workbench, step) = (this.clone(), RebaseStep::Edit { base, entries });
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
            this.update_in(cx, |this, window, cx| {
                this.refresh_branch(cx);
                match result {
                    Ok(rewritten) => {
                        done(this, &rewritten, cx);
                        this.tell_rewritten(repository, rewritten, report, window, cx);
                    }
                    Err(error) => tell_failure(report.editing, &error, window, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// `GitCommitEditingOperationResult.Complete.notifySuccess`.
    fn tell_rewritten(&mut self, repository: Repository, rewritten: Rewritten, report: Report, window: &Window, cx: &mut Context<Self>) {
        let mut notification =
            Notification::new(crate::git_operations::VCS_NOTIFICATIONS, report.title, report.content, NotificationType::Information);
        notification.display_id = Some("git.commit.edit.success".into());
        let handle = notification.handle.clone();
        self.expire_with_head(handle.clone(), rewritten.new_head.clone(), rewritten.first_new.clone());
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
        // It goes once it is undone.
        notification.actions.push(NotificationAction { expire: false, ..undo });
        if report.edits_again {
            let again = move |window: &mut Window, cx: &mut App| _ = workbench.update(cx, |this, cx| this.reword_head(window, cx));
            let text = text("action.NotificationAction.GitRewordOperation.text.edit.again");
            notification.actions.push(NotificationAction::expiring(text, again));
        }
        notify(window, notification, cx);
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
        let work = move || {
            let state = WhileHead {
                notification: NotificationHandle::default(),
                head: rewritten.new_head.clone(),
                first_new: rewritten.first_new.clone(),
            };
            match state.obstacle(&repository, &patterns) {
                Some(obstacle) => Err(obstacle),
                None => Ok(repository.undo_rewriting(&rewritten)),
            }
        };
        let task = self.run_in_background(progress, String::new(), work, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Err(UndoObstacle::HeadMoved) => {
                        let key = "rebase.log.reword.action.notification.undo.not.allowed.repository.changed.message";
                        let id = "git.rebase.commit.edit.undo.error.repo.changed";
                        notify_error(window, id, &impossible, &message(GIT, key, &[], cx), cx);
                    }
                    Err(UndoObstacle::Protected(branch)) => {
                        let key = "rebase.log.undo.impossible.pushed.to.protected.branch.notification.text";
                        let id = "git.rebase.commit.edit.undo.error.protected.branch";
                        notify_error(window, id, &impossible, &message(GIT, key, &[&branch], cx), cx);
                    }
                    Ok(Err(error)) => {
                        return notify_error(window, "git.rebase.commit.edit.undo.error", &failed, &error.presentable(), cx);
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
        let Some(repository) = Repository::discover(&self.root) else { return };
        let patterns = crate::update_process::git_options(cx).protected_branches;
        let known: Vec<_> = self.while_head.iter().map(|it| (it.head.clone(), it.first_new.clone())).collect();
        let task = cx.background_spawn(async move {
            let is_over = |(head, first_new): (String, Option<String>)| {
                let state = WhileHead { notification: NotificationHandle::default(), head: head.clone(), first_new };
                state.obstacle(&repository, &patterns).map(|_| head)
            };
            known.into_iter().filter_map(is_over).collect::<HashSet<String>>()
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
    fn commit_into(&mut self, kind: &str, commit: &Commit, window: &mut Window, cx: &mut Context<Self>) {
        let text = format!("{kind}! {}", commit.subject);
        self.show_tool_window("Commit", window, cx);
        self.commit_view.update(cx, |view, cx| view.start_message(&text, window, cx));
    }
}

fn tell_failure(editing: Editing, error: &jolt_git::Error, window: &Window, cx: &mut App) {
    // `GitRebaseProcess.showFatalError`'s.
    notify_error(window, "git.rebase.failed", &message(GIT, editing.failure_title(), &[], cx), &error.presentable(), cx);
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
    fn the_messages_of_squashed_commits_are_put_together() {
        assert_eq!(squashed_message(&["two\n\nmore", "one"]), "two\n\nmore\n\n\none");
        assert_eq!(squashed_message(&["one", "one"]), "one");
        // What goes into one of them says only what is new.
        assert_eq!(squashed_message(&["fixup! one", "squash! one\n\nalso this\n", "one"]), "also this\n\n\none");
        assert_eq!(squashed_message(&["fixup! zero", "one"]), "fixup! zero\n\n\none");
        assert_eq!(squashed_message(&["fixup! fixup! one", "one"]), "fixup! fixup! one\n\n\none");
    }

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
    fn says_what_keeps_commits_from_being_changed(cx: &mut TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
        });
        let (folder, repository) = repository(&[("a", "one\n")]);
        let path = folder.path();
        jolt_settings::ProjectProperties::keep_in_memory(repository.root());
        commit(path, &[("a", "two\n")], "second");
        git(path, &["checkout", "-q", "-b", "side"]);
        commit(path, &[("b", "b\n")], "aside");
        git(path, &["checkout", "-q", "main"]);
        commit(path, &[("c", "c\n")], "third");
        git(path, &["merge", "-q", "--no-edit", "side"]);
        commit(path, &[("a", "three\n")], "fourth");
        commit(path, &[("a", "four\n")], "fifth");
        git(path, &["checkout", "-q", "-b", "other", "HEAD~1"]);
        commit(path, &[("d", "d\n")], "elsewhere");
        git(path, &["checkout", "-q", "main"]);
        git(path, &["update-ref", "refs/remotes/origin/main", "HEAD~3"]);
        let view = cx.new(|cx| crate::log_view::GitLogView::new(repository.root().to_path_buf(), cx));
        view.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked();
        cx.read(|cx| {
            let log = view.read(cx).whole_log();
            let commits = |subjects: &[&str]| -> Vec<Commit> {
                subjects
                    .iter()
                    .map(|subject| log.commits.iter().find(|commit| commit.subject.starts_with(subject)).unwrap().clone())
                    .collect()
            };
            let why_not = |editing: Editing, subjects: &[&str], state| editing.why_not(log, &commits(subjects), state, cx);
            let normal = RepositoryState::Normal;
            assert_eq!(why_not(Editing::Drop, &["fifth", "fourth"], normal), None);
            assert_eq!(why_not(Editing::Reword, &["elsewhere"], normal).unwrap(), "The commit is not in the current branch");
            assert_eq!(why_not(Editing::Drop, &["fifth", "Merge"], normal).unwrap(), "Selected commit has 2 parents");
            let pushed = "The commit is already pushed to protected branch 'origin/main'";
            assert_eq!(why_not(Editing::Fixup, &["second"], normal).unwrap(), pushed);
            assert_eq!(why_not(Editing::Drop, &["fifth"], RepositoryState::Merging).unwrap(), "Cannot rebase during merge");
            assert_eq!(why_not(Editing::Reword, &["fourth"], RepositoryState::Rebasing).unwrap(), "Cannot reword during rebase");
            assert_eq!(why_not(Editing::Reword, &["fifth"], RepositoryState::Rebasing), None);
            assert_eq!(why_not(Editing::Fixup, &["fifth"], RepositoryState::Merging), None);

            // What the menu can't tell yet: the commits on the way.
            let linear = |subjects: &[&str]| why_not_linear(log, &commits(subjects), cx);
            assert_eq!(linear(&["fifth", "fourth"]), None);
            let merge = commits(&["Merge"])[0].hash.clone();
            assert_eq!(linear(&["fifth", "aside"]).unwrap(), format!("Commit {merge} has 2 parents"));
            let first = commits(&["fifth"])[0].hash.clone();
            assert_eq!(first, git(path, &["rev-parse", "main"]).trim());
        });
    }

    #[test]
    fn an_offer_ends_once_the_branch_moves() {
        let (folder, repository) = repository(&[("a", "one\n")]);
        let path = folder.path();
        commit(path, &[("a", "two\n")], "second");
        let head = repository.head().unwrap();
        let offer = WhileHead { notification: NotificationHandle::default(), head: head.clone(), first_new: Some(head) };
        let obstacle = || offer.obstacle(&repository, "main;release/*");
        assert!(obstacle().is_none());
        git(path, &["update-ref", "refs/remotes/origin/topic", "HEAD"]);
        assert!(obstacle().is_none());
        git(path, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert!(matches!(obstacle(), Some(UndoObstacle::Protected(branch)) if branch == "origin/main"));
        commit(path, &[("a", "three\n")], "third");
        assert!(matches!(obstacle(), Some(UndoObstacle::HeadMoved)));
    }
}
