// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/commit/AbstractCommitWorkflowHandler.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/NonModalCommitWorkflowHandler.kt
// - plugins/git4idea/backend/src/index/GitStageCommitWorkflow.kt
// - plugins/git4idea/backend/src/index/GitStageCommitWorkflowHandler.kt
// - plugins/git4idea/backend/src/index/GitStageShowNotificationCommitResultHandler.kt

//! Commits what the Commit window includes, or what is staged.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, SharedString, Window};
use jolt_editor::{Editor, EditorEvent};
use jolt_git::{Commit, CommitContent, FileStatus, PartialFile, StatusRecord};
use jolt_protocol::GitCommitted;
use jolt_settings::VcsAppOption;
use jolt_ui::notification_balloon::{Notification, NotificationType, escape_html};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::progress_panel::Missing;
use super::{AfterCommit, CommitStarted, CommitView};
use crate::amend_commit::AmendData;
use crate::background_processes::Status;
use crate::commit_message::{self, CommitMessage, message_text, set_message};
use crate::editor_area::PartialTexts;
use crate::editor_area::SaveReason;
use crate::git::{Repository, all_plain, plain};
use crate::git_operations::VCS_NOTIFICATIONS;
use crate::main_menu::{control_text, message};
use crate::message_history;
use crate::workbench::{notify, notify_commit_result, notify_error};
use crate::workers;

const GIT: &str = "messages.GitBundle";

/// What to hand to git.
enum What {
    /// What is included, and which of the files aren't in version control yet.
    Files { content: CommitContent, unversioned: Vec<MachinePathBuf> },
    /// What is staged, with these files added first.
    Staged { add: Vec<MachinePathBuf> },
}

fn is_any_staged(records: &[StatusRecord]) -> bool {
    records.iter().any(|record| record.staged_status().is_some())
}

/// With nothing staged, a commit takes all that changed in version control.
fn takes_all(records: &[StatusRecord]) -> bool {
    !is_any_staged(records) && records.iter().any(StatusRecord::is_tracked)
}

/// `GitStageCommitWorkflow.getPathsToStage`: all that changed, or what is staged as a whole, as it is on disk now.
fn paths_to_stage(records: &[StatusRecord], all: bool) -> Vec<MachinePathBuf> {
    let is_whole = |record: &StatusRecord| {
        record.staged_status().is_some_and(|status| status != FileStatus::Deleted) && record.unstaged_status().is_none()
    };
    let takes = |record: &&StatusRecord| if all { record.is_tracked() } else { is_whole(record) };
    records.iter().filter(takes).map(|record| record.path.clone().into()).collect()
}

impl CommitView {
    /// The message's editor (`CommitMessage`'s `EditorTextField`).
    pub(super) fn message_field(root: &MachinePath, window: &mut Window, cx: &mut Context<Self>) -> Entity<CommitMessage> {
        let field = commit_message::field(root, "", "Commit Message", window, cx);
        // `CommitProgressPanel`'s document listener.
        cx.subscribe(&field.read(cx).editor().clone(), |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::DocumentChanged(_)) {
                this.message_policy.changed(&message_text(&this.message, cx));
                this.nothing_missing(cx);
            }
        })
        .detach();
        field
    }

    pub(crate) fn message(&self) -> &Entity<Editor> {
        &self.message
    }

    /// `clearError`.
    pub(super) fn nothing_missing(&mut self, cx: &mut Context<Self>) {
        if self.progress.error.take().is_some() {
            cx.notify();
        }
    }

    /// `isReady`.
    pub(super) fn can_commit(&self) -> bool {
        self.repository.is_some() && !self.is_committing
    }

    /// Whether a commit takes what isn't staged (`isCommitAll`).
    pub(super) fn commits_all(&self, cx: &App) -> bool {
        self.staging && !self.amend && VcsAppOption::CommitAll.is_on(cx) && takes_all(&self.stage.records)
    }

    /// The buttons' texts (`getDefaultCommitActionName`, `getCommitAndPushActionName`).
    pub(super) fn button_texts(&self, cx: &App) -> (SharedString, SharedString) {
        const VCS: &str = "messages.VcsBundle";
        let commit = match (self.amend, self.commits_all(cx)) {
            (true, _) => {
                control_text(VCS, "amend.action.name", &[&control_text(VCS, "commit.dialog.default.commit.operation.name", &[], cx)], cx)
            }
            (_, true) => control_text(GIT, "stage.commit.all.text", &[], cx),
            _ => control_text(VCS, "commit.dialog.default.commit.operation.name", &[], cx),
        };
        let push = if self.amend { "action.amend.commit.and.push.text" } else { "action.commit.and.push.text" };
        (commit, control_text("messages.DvcsBundle", push, &[], cx))
    }

    /// `checkCommit`: what the commit lacks. One that amends needs no changes.
    fn missing(&self, message: &str, cx: &App) -> Missing {
        let records = &self.stage.records;
        let is_empty = if self.staging { !self.commits_all(cx) && !is_any_staged(records) } else { self.included.borrow().is_empty() };
        Missing {
            message: message.trim().is_empty(),
            changes: is_empty && !self.amend,
            resolution: self.staging && records.iter().any(StatusRecord::is_conflicted),
        }
    }

    /// What the commit takes, and the texts that open files have in it, by their full paths.
    fn what(&self, partial: &PartialTexts, cx: &mut Context<Self>) -> (What, Vec<(MachinePathBuf, Arc<String>)>) {
        if self.staging {
            return (What::Staged { add: paths_to_stage(&self.stage.records, self.commits_all(cx)) }, Vec::new());
        }
        let included = self.included.borrow().clone();
        let unversioned: Vec<_> =
            self.status.unversioned.iter().filter(|path| included.contains(MachinePath::new(path))).cloned().collect();
        let mut content = CommitContent { files: unversioned.clone(), ..Default::default() };
        let mut texts = Vec::new();
        for change in self.status.changes.iter().filter(|change| included.contains(MachinePath::new(&change.path))) {
            let path = self.absolute(MachinePath::new(&change.path));
            let part = self.editors.update(cx, |editors, cx| editors.partial_content(&path, partial, cx)).ok().flatten();
            if let Some((text, part)) = part {
                texts.push((path.clone(), text));
                let old_path = change.old_path.as_ref().map(|old| plain(&self.absolute(MachinePath::new(old))));
                content.parts.push(PartialFile { path: plain(&path), old_path, content: part });
                continue;
            }
            let whole = self.editors.read_with(cx, |editors, cx| editors.whole_content(&path, cx)).ok().flatten();
            texts.extend(whole.map(|text| (path, text)));
            content.add(change);
        }
        (What::Files { content, unversioned: unversioned.into_iter().map(Into::into).collect() }, texts)
    }

    /// The commit that the next one is to go into, for as long as its message says so.
    pub(super) fn fixed_commit(&self, cx: &App) -> Option<&Commit> {
        let (commit, line) = self.fixed.as_ref()?;
        (message_text(&self.message, cx).lines().next() == Some(line)).then_some(commit)
    }

    /// A button that commits was pressed. While that runs the buttons are disabled, so the focus goes on to the first component of the
    /// tool window, which is a focus cycle of its own (`InternalDecoratorImpl`): the tree.
    pub(super) fn commit_pressed(&mut self, after: Option<AfterCommit>, window: &mut Window, cx: &mut Context<Self>) {
        self.commit(after, window, cx);
        if self.is_committing {
            window.focus(&gpui::Focusable::focus_handle(self, cx), cx);
        }
    }

    /// `executorCalled`: commits, or says what is missing. `after` follows once that succeeded.
    pub(super) fn commit(&mut self, after: Option<AfterCommit>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.repository.clone().filter(|_| self.can_commit()) else { return };
        let text = message_text(&self.message, cx);
        self.progress.error = self.missing(&text, cx).text(self.staging, self.commits_all(cx), cx);
        cx.notify();
        if self.progress.error.is_some() {
            return;
        }
        cx.emit(CommitStarted);
        // `FileDocumentManager.saveAllDocuments`. A file that can't be saved doesn't stop the commit.
        self.editors.update(cx, |editors, cx| editors.save_all(SaveReason::Asked, window, cx)).ok();
        self.is_committing = true;
        let paths = if self.staging { Vec::new() } else { self.included.borrow().files().iter().map(|path| self.absolute(path)).collect() };
        let partial = self.editors.update(cx, |editors, cx| editors.read_partial(paths, cx));
        let partial = async move {
            match partial {
                Ok(partial) => partial.await,
                Err(_) => PartialTexts::default(),
            }
        };
        workers::detach(workers::then(partial, self, cx, move |this, partial, cx| this.commit_with(repository, text, partial, after, cx)));
    }

    fn commit_with(
        &mut self,
        repository: Repository,
        text: String,
        partial: PartialTexts,
        after: Option<AfterCommit>,
        cx: &mut Context<Self>,
    ) {
        let (amend, staging) = (self.amend, self.staging);
        let included = self.included.borrow().files().clone();
        let (what, texts) = self.what(&partial, cx);
        // `saveCommitMessageBeforeCommit`.
        self.message_policy.before_commit(&text);
        let title = if staging {
            message(GIT, "stage.commit.process", &[], cx)
        } else {
            message("messages.VcsBundle", "message.text.commit.progress", &[], cx)
        };
        let process = self.processes.update(cx, |processes, cx| processes.start(title, None, Status::default(), cx));
        let task = cx.background_spawn({
            let text = text.clone();
            async move {
                let content = match what {
                    What::Staged { add } => GitCommitted::Index { add: all_plain(&add) },
                    What::Files { content, unversioned } => GitCommitted::Files { unversioned: all_plain(&unversioned), content },
                };
                repository.commit(&text, content, amend).await
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|error| error.to_string());
            this.update(cx, |this, cx| {
                this.is_committing = false;
                this.processes.update(cx, |processes, cx| processes.finish(process, cx));
                if result.is_ok() {
                    this.committed(&included, texts, cx);
                    if let Some(after) = after {
                        cx.emit(after);
                    }
                }
                if staging {
                    this.notify_staged_result(&text, result.map(|_| ()), cx);
                } else {
                    notify_commit_result(&*this.root, included.len(), &text, result, cx);
                }
                this.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `CommitStateCleaner.onSuccess`, with the message policy's `onAfterCommit`. What was included in the meantime stays.
    fn committed(&mut self, included: &HashSet<MachinePathBuf>, texts: Vec<(MachinePathBuf, Arc<String>)>, cx: &mut Context<Self>) {
        self.included.borrow_mut().retain(|path| !included.contains(path));
        self.editors.update(cx, |editors, cx| editors.committed(texts, cx)).ok();
        self.amend = false;
        self.amend_data = AmendData::default();
        self.fixed = None;
        let text = self.message_policy.after_commit();
        set_message(&self.message, &text, cx);
    }

    /// `ShowMessageHistoryAction`.
    pub(super) fn show_message_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (root, message, field) = (self.root.clone(), self.message.clone(), self.message_field.clone());
        message_history::show(self, |this| &mut this.menu, &root, (&message, &field), window, cx);
    }

    /// Writes down what the message is to say when the project is opened again.
    pub(crate) fn store_message(&mut self, cx: &App) {
        self.message_policy.store(&message_text(&self.message, cx));
    }

    fn notify_staged_result(&self, text: &str, result: Result<(), String>, cx: &mut App) {
        let root = self.repository.as_ref().and_then(|repository| repository.root().file_name());
        let root = format!("'{}'", root.map(|name| name.to_string_lossy()).unwrap_or_default());
        match result {
            Ok(()) => {
                let content = message(GIT, "stage.commit.successful", &[&root, &escape_html(text)], cx);
                // `VcsNotifier.notifyMinorInfo`.
                let mut notification = Notification::new(VCS_NOTIFICATIONS, "", content, NotificationType::Information);
                notification.display_id = Some("git.stage.commit.successful".into());
                notify(&*self.root, notification, cx);
            }
            Err(error) => {
                notify_error(&*self.root, "git.stage.commit.error", &message(GIT, "stage.commit.failed", &[&root], cx), &error, cx);
            }
        }
    }

    pub(super) fn set_amend(&mut self, amend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.amend = amend;
        cx.notify();
        let repository = self.repository.clone().filter(|_| amend);
        let last = Box::pin(async move { repository?.last_commit_message().await.ok() });
        workers::detach(workers::then_in(last, self, window, cx, move |this, last, window, cx| {
            if this.amend == amend {
                this.amend_data.toggled(amend, &this.root, last, &this.message, window, cx);
                cx.notify();
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::TestAppContext;

    use super::super::{EditSelected, ShowDiff};
    use super::*;
    use crate::background_processes::BackgroundProcesses;
    use crate::changes_tree::Opening;
    use crate::test_support::{git, load_texts, repository};

    #[gpui::test]
    fn a_commit_that_goes_into_another_can_be_followed_by_a_rebase(cx: &mut TestAppContext) {
        crate::test_support::connect(cx);
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
        });
        let (folder, repository) = repository(&[("a", "one\n")]);
        let root = repository.root().to_owned();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        std::fs::write(folder.path().join("a"), "two\n").expect("the file");
        let processes = cx.new(|_| BackgroundProcesses::default());
        let (view, mut cx) =
            cx.add_window_view(|window, cx| CommitView::new(root.into(), gpui::WeakEntity::new_invalid(), processes, window, cx));
        let cx = &mut cx;
        cx.run_until_parked();
        let first = repository.head_commit().expect("git").expect("the commit");
        let followed: Rc<RefCell<Vec<AfterCommit>>> = Default::default();
        let seen = followed.clone();
        let _seen = cx.update(|_, cx| cx.subscribe(&view, move |_, after: &AfterCommit, _| seen.borrow_mut().push(after.clone())));
        let fixed = |cx: &mut gpui::VisualTestContext| view.read_with(cx, |view, cx| view.fixed_commit(cx).cloned());

        view.update_in(cx, |view, window, cx| view.start_message("fixup! first", Some(first.clone()), window, cx));
        assert_eq!(fixed(cx), Some(first.clone()));
        // Another first line doesn't name the commit any more; more lines don't matter.
        let write = |text: &str, cx: &mut gpui::VisualTestContext| {
            view.update(cx, |view, cx| set_message(&view.message, text, cx));
        };
        write("Something else", cx);
        assert_eq!(fixed(cx), None);
        write("fixup! first\n\nWhy", cx);
        assert_eq!(fixed(cx), Some(first.clone()));

        view.update_in(cx, |view, window, cx| view.commit(Some(AfterCommit::Rebase(first.clone())), window, cx));
        cx.run_until_parked();
        assert_eq!(git(MachinePath::new(folder.path()), &["log", "--format=%s"]).trim(), "fixup! first\nfirst");
        assert_eq!(*followed.borrow(), [AfterCommit::Rebase(first)]);
        write("fixup! first", cx);
        assert_eq!(fixed(cx), None);
    }

    #[gpui::test]
    fn a_double_click_compares_or_opens(cx: &mut TestAppContext) {
        crate::test_support::connect(cx);
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
        });
        let (folder, repository) = repository(&[("a", "one\n")]);
        let root = repository.root().to_owned();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        std::fs::write(folder.path().join("a"), "two\n").expect("the file");
        let processes = cx.new(|_| BackgroundProcesses::default());
        let (view, mut cx) =
            cx.add_window_view(|window, cx| CommitView::new(root.into(), gpui::WeakEntity::new_invalid(), processes, window, cx));
        let cx = &mut cx;
        cx.run_until_parked();
        let shown: Rc<RefCell<Vec<&str>>> = Default::default();
        let _seen = cx.update(|_, cx| {
            let (compared, opened) = (shown.clone(), shown.clone());
            let edited = move |_, event: &EditSelected, _: &mut App| {
                opened.borrow_mut().push(if event.focus { "opened" } else { "opened without the focus" });
            };
            [cx.subscribe(&view, move |_, _: &ShowDiff, _| compared.borrow_mut().push("compared")), cx.subscribe(&view, edited)]
        });
        let open = |staging: bool, opening: Opening, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| cx.set_global(crate::VcsSettings { staging_area: staging }));
            cx.run_until_parked();
            view.update(cx, |view, cx| {
                let tree = if staging { &view.stage_tree } else { &view.changes_tree };
                tree.update(cx, |tree, cx| tree.select_shown(|file| file.path == MachinePath::new("a"), cx));
                view.open_selected(opening, cx);
            });
            cx.run_until_parked();
            std::mem::take(&mut *shown.borrow_mut())
        };
        for (staging, opening) in [(false, Opening::DoubleClick), (false, Opening::Enter), (true, Opening::DoubleClick)] {
            assert_eq!(open(staging, opening, cx), ["compared"]);
        }
        cx.update(|_, cx| VcsAppOption::CompareOnDoubleClick.set(false, cx));
        assert_eq!(open(false, Opening::DoubleClick, cx), ["opened"]);
        assert_eq!(open(false, Opening::Enter, cx), ["opened without the focus"]);
        assert_eq!(open(true, Opening::Enter, cx), ["opened"]);

        // With the staging area a commit takes what isn't staged, or says that nothing is.
        let missing =
            |cx: &mut gpui::VisualTestContext| view.read_with(cx, |view, cx| (view.commits_all(cx), view.missing("m", cx).changes));
        assert_eq!(missing(cx), (true, false));
        cx.update(|_, cx| VcsAppOption::CommitAll.set(false, cx));
        assert_eq!(missing(cx), (false, true));
        git(MachinePath::new(folder.path()), &["add", "a"]);
        view.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked();
        assert_eq!(missing(cx), (false, false));
    }

    fn record(index: char, work_tree: char, path: &str) -> StatusRecord {
        StatusRecord { index, work_tree, path: path.into(), orig_path: None }
    }

    #[test]
    fn stages_what_is_committed() {
        let paths = |records: &[StatusRecord]| {
            let paths = paths_to_stage(records, takes_all(records));
            paths.iter().map(|path| path.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ")
        };
        // Nothing staged: all but what isn't in version control.
        assert_eq!(paths(&[record(' ', 'M', "a"), record(' ', 'D', "b"), record('?', '?', "c")]), "a b");
        // Something staged: what is staged only, but not a file that isn't there any more, nor one changed again.
        assert_eq!(paths(&[record('M', ' ', "a"), record('D', ' ', "b"), record('M', 'M', "c"), record(' ', 'M', "d")]), "a");
        assert!(!takes_all(&[record('?', '?', "c")]));
    }
}
