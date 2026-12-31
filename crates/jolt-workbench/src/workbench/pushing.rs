// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/dvcs-impl/src/com/intellij/dvcs/push/VcsPushAction.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/VcsPushDialog.java
// - platform/dvcs-impl/src/com/intellij/dvcs/push/PushController.java
// - plugins/git4idea/backend/src/checkin/GitPushAfterCommitDialog.java
// - plugins/git4idea/backend/src/push/GitPushDivergenceTasks.kt
// - plugins/git4idea/backend/src/push/GitPushDivergenceDetector.kt (hasDivergedDefaultPush)

//! Opens the Push dialog, and does what it was closed for.

use std::rc::Rc;
use std::sync::Arc;

use jolt_git::Progress;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, SouthAdditional};

use super::*;
use crate::git::Repository;
use crate::main_menu::message;
use crate::push_dialog::{PushDialog, PushOutcome, PushSource, PushTarget};
use crate::push_divergence::{self, PushDivergence};
use crate::push_operation::{ForceMode, Push, RunningProcess};

impl Workbench {
    /// `VcsPushAction`: the Push dialog for the project's repository, and what is checked out there.
    pub(crate) fn push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push_branch(None, window, cx);
    }

    /// The Push dialog for `source`, or else what is checked out (`GitPushBranchAction`, `VcsPushAction`). It pushes in the
    /// background (`GitPushOperation`) and reports the result (`GitPushResultNotification`).
    pub(crate) fn push_branch(&mut self, source: Option<PushSource>, window: &mut Window, cx: &mut Context<Self>) {
        self.with_push_content(source, None, window, cx, |this, content, window, cx| this.open_push_dialog(content, window, cx));
    }

    /// The Push dialog for a push that the remote rejected, whose commits are fetched now.
    pub(crate) fn review_push(&mut self, source: PushSource, target: PushTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.with_push_content(Some(source), Some(target), window, cx, |this, content, window, cx| {
            this.open_push_dialog(content, window, cx)
        });
    }

    /// "Commit and Push" (`GitPushAfterCommitDialog.showOrPush`): the settings tell whether the dialog shows. If it doesn't the
    /// remote is asked first, and it shows after all when that has commits which the branch lacks.
    pub(super) fn push_after_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = crate::update_process::git_options(cx);
        // `isRemoteCheckNeeded`.
        if options.push_dialog && !options.push_dialog_protected_only {
            return self.show_or_push(false, window, cx);
        }
        let Some(repository) = Repository::discover(&self.root, cx) else { return };
        let progress = Progress::default();
        let text = message("messages.GitBundle", "push.after.commit.checking.remote", &[], cx);
        let running = RunningProcess::start(text, String::new(), progress.clone(), self.processes.clone(), cx);
        let task = cx.background_spawn(async move { has_diverged(&repository, &progress).await });
        cx.spawn_in(window, async move |this, cx| {
            let has_diverged = task.await;
            this.update_in(cx, |this, window, cx| {
                running.finish(cx);
                this.show_or_push(has_diverged, window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn show_or_push(&mut self, has_diverged: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.with_push_content(None, None, window, cx, move |this, content, window, cx| {
            this.show_content_or_push(content, has_diverged, window, cx);
        });
    }

    fn show_content_or_push(&mut self, content: Entity<PushDialog>, has_diverged: bool, window: &mut Window, cx: &mut Context<Self>) {
        let options = crate::update_process::git_options(cx);
        content.update(cx, |dialog, _| dialog.after_commit(options.push_dialog));
        // `shouldShow`.
        let dialog = content.read(cx);
        let is_previewed = options.push_dialog && (!options.push_dialog_protected_only || dialog.is_protected());
        if is_previewed || has_diverged || !dialog.can_push(cx) {
            self.open_push_dialog(content, window, cx);
        } else {
            self.push_as_shown(&content, false, window.window_handle(), cx);
        }
    }

    fn with_push_content(
        &mut self,
        source: Option<PushSource>,
        target: Option<PushTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
        go_on: impl FnOnce(&mut Self, Entity<PushDialog>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.with_repository(window, cx, move |this, repository, info, window, cx| {
            let root = this.root.clone();
            let content = cx.new(|cx| PushDialog::new(repository, info, root, source, target, window, cx));
            go_on(this, content, window, cx);
        });
    }

    /// Pushes what the dialog has, shown or not.
    fn push_as_shown(&self, content: &Entity<PushDialog>, force: bool, window: gpui::AnyWindowHandle, cx: &mut Context<Self>) {
        let dialog = content.read(cx);
        let (Some(request), repository) = (dialog.request(cx), dialog.repository().clone()) else { return };
        let force = if force { ForceMode::WithLease } else { ForceMode::None };
        let workbench = cx.weak_entity();
        let push = Push { repository, request: Arc::new(request), force, offers_force: true, window, workbench };
        // It looks at the workbench, which is being updated.
        cx.defer(move |cx| push.start(cx));
    }

    fn open_push_dialog(&mut self, content: Entity<PushDialog>, window: &mut Window, cx: &mut Context<Self>) {
        let repository = content.read(cx).repository().clone();
        // `DvcsUtil.getShortRepositoryName`: the root's path in the project, or its folder's name.
        let name = repository
            .root()
            .strip_prefix(&self.root)
            .ok()
            .filter(|path| !path.as_os_str().is_empty())
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| repository.root().file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default());
        let content_size = content.read(cx).preferred_size(cx);
        let (options, acting) = (content.clone(), content.clone());
        let options = DialogOptions {
            content_border: false,
            content_min_size: Some(content.read(cx).minimum_size(window, cx)),
            south_additional: Some(SouthAdditional {
                width: content.read(cx).options_width(window, cx),
                height: 0.,
                render: Rc::new(move |_, cx| options.update(cx, |dialog, cx| dialog.render_options(cx))),
            }),
            buttons: vec![DialogButton::new("Cancel"), PushDialog::button(&content, cx)],
            help: Some("Vcs.Push.Dialog"),
            focus: Some(content.read(cx).focus(cx)),
            before_close: Some(Rc::new(move |result, window, cx| {
                let action = match result {
                    DialogResult::Button(1) => 0,
                    DialogResult::Option(1, option) => option + 1,
                    _ => return true,
                };
                acting.update(cx, |dialog, cx| dialog.perform(action, window, cx))
            })),
            place: Some(jolt_settings::window_state::dialog_place(&self.root, "Vcs.Push.Dialog.v2", window, cx)),
            ..DialogOptions::new(format!("Push Commits to {name}"), content.clone(), content_size)
        };
        let (workbench, handle) = (cx.weak_entity(), window.window_handle());
        let closed = move |_, cx: &mut App| {
            let outcome = content.update(cx, |dialog, _| dialog.take_outcome());
            let leaves = |then: fn(&mut Self, Vec<String>, &mut Window, &mut Context<Self>), branches, cx: &mut App| {
                let then = |_, window: &mut Window, cx: &mut App| {
                    workbench.update(cx, |this, cx| then(this, branches, window, cx)).ok();
                };
                handle.update(cx, then).ok();
            };
            match outcome {
                Some(PushOutcome::Push { force }) => {
                    content.update(cx, |dialog, cx| dialog.keep_previews(cx));
                    workbench.update(cx, |this, cx| this.push_as_shown(&content, force, handle, cx)).ok();
                }
                // `openLog` and `updateProject`.
                Some(PushOutcome::ShowInLog(branches)) => leaves(Self::show_branches_in_log, branches, cx),
                Some(PushOutcome::UpdateProject) => leaves(|this, _, window, cx| this.update_project(window, cx), Vec::new(), cx),
                None => {}
            }
        };
        DialogWrapper::open(options, window, closed, cx);
    }

    /// Shows the commits of these branches in a tab of the log.
    fn show_branches_in_log(&mut self, branches: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let filters = jolt_vcs_log::Filters { branch: Some(branches), ..Default::default() };
        self.open_log_tab(crate::log_view::LogFilters { filters, ..Default::default() }, window, cx);
    }
}

/// `hasDivergedDefaultPush`: whether a push of what is checked out would be rejected for commits that the remote has. It asks
/// the remote, and fetches them to compare. One that was stopped counts as rejected, so that nothing is pushed unseen.
async fn has_diverged(repository: &Repository, progress: &Progress) -> bool {
    let Some((source, target)) = PushTarget::of_push(&repository.info().await) else { return false };
    let found = push_divergence::detect(repository, &source, &target, Some(progress)).await;
    let is_fetched = matches!(found, Some(PushDivergence::FetchRequired { .. }))
        && matches!(repository.fetch_branch(&target.remote, &target.branch, progress).await, Some(Ok(())));
    let found = if is_fetched { push_divergence::detect(repository, &source, &target, None).await } else { found };
    found.is_some() || progress.is_cancelled()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{diverged_project, git};

    #[gpui::test]
    fn a_push_without_the_dialog_looks_at_the_remote_first(cx: &mut gpui::TestAppContext) {
        let (_folder, _others, repository) = diverged_project();
        let at = crate::test_support::on_worker(&repository, cx);
        let has_diverged = |progress: &Progress| crate::test_support::wait(has_diverged(&at, progress), cx);
        let known = || git(MachinePath::new(repository.root()), &["rev-parse", "origin/work"]);
        let before = known();
        // One that is stopped hasn't seen that it could go on.
        let stopped = Progress::default();
        stopped.cancel();
        assert!(has_diverged(&stopped));
        assert_eq!(known(), before);
        // Someone else's last commit gets fetched for it.
        assert!(has_diverged(&Progress::default()));
        assert_ne!(known(), before);
        git(MachinePath::new(repository.root()), &["rebase", "-q", "origin/work"]);
        assert!(!has_diverged(&Progress::default()));
    }
}
