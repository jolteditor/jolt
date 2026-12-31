// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/push/GitPushOperation.java
// - plugins/git4idea/backend/src/push/GitRejectedPushUpdateDialog.kt
// - plugins/git4idea/backend/src/push/GitPusher.kt
// - plugins/git4idea/backend/src/push/GitPushResultNotification.java
// - plugins/git4idea/backend/src/push/GitPushDivergenceTasks.kt

//! A push (`GitPushOperation.execute`): pushes, and when the remote rejects the current branch's
//! push to the branch it tracks because it has other commits, asks how to update
//! (`GitRejectedPushUpdateDialog`), or updates as it was told to remember, then pushes again,
//! at most ten times; then reports the result, with what can be done about a rejection.

use std::sync::Arc;

use gpui::{AnyWindowHandle, App, AppContext as _, AsyncApp, Entity, WeakEntity, Window};
use jolt_git::Progress;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationType, escape_html};
use jolt_ui::popup_menu::ActionTexts;

use crate::background_processes::{BackgroundProcesses, ProcessId, Status};
use crate::git::Repository;
use crate::git_operations::{PUSH_RESULT, PushRepoResult, PushResultType, push_notification, push_repo_result};
use crate::main_menu::message;
use crate::push_dialog::{PushRequest, PushTarget};
use crate::push_divergence::{self, PushDivergence, dvcs_message, force_push_question};
use crate::update_process::{self, UpdateMethod, UpdateResult};
use crate::workbench::received_commits::{self, Received};
use crate::workbench::{Workbench, expire_notification, hide_problem_notifications, notify, offer_details};

/// `GitPushOperation.MAX_PUSH_ATTEMPTS`.
const MAX_PUSH_ATTEMPTS: usize = 10;
const GIT: &str = "messages.GitBundle";

/// `GitPushOperation.ForceMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ForceMode {
    None,
    /// The remote's branch has to be at the request's expected commit.
    WithLease,
    Force,
}

/// A push to do.
#[derive(Clone)]
pub(crate) struct Push {
    pub repository: Repository,
    pub request: Arc<PushRequest>,
    pub force: ForceMode,
    /// Whether a force push is offered once the remote rejects it (`myAllowForceOnRejection`).
    pub offers_force: bool,
    pub window: AnyWindowHandle,
    pub workbench: WeakEntity<Workbench>,
}

/// What the updates between pushes did: the worst result, and the commits they brought.
#[derive(Clone, Default)]
struct Updates {
    result: Option<UpdateResult>,
    /// The merge base before the first update and after the last.
    range: Option<(String, String)>,
}

/// How a push ended (`GitPushResult`).
struct Done {
    result: PushRepoResult,
    updates: Updates,
    /// The remote's commits that a rejected push lacks, if they are all fetched (`RejectedPushDivergence`).
    divergence: Option<PushDivergence>,
}

/// The answer to `GitRejectedPushUpdateDialog`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Update(UpdateMethod),
    ForcePush,
    Cancel,
}

/// What that dialog tells of the remote's commits, and whether it may replace them.
struct RejectedBy {
    commits: usize,
    target: String,
    can_force: bool,
}

impl Push {
    /// `GitPusher.push`: hides what earlier pushes complained about.
    pub(crate) fn start(self, cx: &mut App) {
        hide_problem_notifications(&self.workbench, PUSH_RESULT, cx);
        self.run(cx);
    }

    /// `GitPushDivergenceTasks.pushInBackground`.
    fn run(self, cx: &mut App) {
        // DvcsBundle `push.process.pushing`.
        let title = dvcs_message("push.process.pushing", &[], cx);
        let Ok(processes) = self.workbench.read_with(cx, |this, _| this.processes.clone()) else { return };
        let progress = Progress::default();
        let running = RunningProcess::start(title, String::new(), progress.clone(), processes, cx);
        cx.spawn(async move |cx| {
            let done = self.execute(&progress, cx).await;
            let received = match &done {
                Some(done) => self.received(&done.updates).await,
                None => None,
            };
            cx.update(|cx| {
                running.finish(cx);
                if let Some(received) = &received {
                    received_commits::open_tab(received, &self.workbench, cx);
                }
                // One that was cancelled says nothing (`ProcessCanceledException`).
                if let Some(done) = done {
                    notify(&self.workbench, self.notification(done, received.as_ref(), cx), cx);
                }
                self.workbench.update(cx, |this, cx| this.refresh_vcs(cx)).ok();
            });
        })
        .detach();
    }

    /// `GitPushOperation.execute`; none once cancelled.
    async fn execute(&self, progress: &Progress, cx: &mut AsyncApp) -> Option<Done> {
        let mut updates = Updates::default();
        let mut update_method = None;
        let mut last = None;
        for _ in 0..MAX_PUSH_ATTEMPTS {
            let result = self.push(self.force, None, progress, cx).await?;
            let is_rejected = result.kind == PushResultType::RejectedNoFf;
            // Without an update what the remote has is worth telling (`collectRejectedDivergences`).
            let divergence = if is_rejected && updates.result.is_none() { self.divergence(&result, cx).await } else { None };
            let updatable = self.force == ForceMode::None && self.request.tracked_target && self.request.current_source;
            if !is_rejected || !updatable {
                return Some(Done { result, updates, divergence });
            }
            let method = match update_method {
                Some(method) => method,
                None => match self.choose_update(divergence.as_ref(), cx).await {
                    Choice::Update(method) => method,
                    Choice::ForcePush => {
                        let expected = divergence.as_ref().map(|divergence| divergence.remote_tip().to_owned());
                        let result = self.push(ForceMode::WithLease, expected, progress, cx).await?;
                        return Some(Done { result, updates, divergence: None });
                    }
                    Choice::Cancel => return Some(Done { result, updates, divergence }),
                },
            };
            update_method = Some(method);
            let updated = self.update(method, &mut updates, cx).await;
            last = Some(result);
            let is_updated =
                updated.is_success() && !matches!(updated, UpdateResult::SuccessWithResolvedConflicts | UpdateResult::Incomplete);
            if !is_updated {
                break;
            }
        }
        // The rejection stands, reported with the update's result.
        last.map(|result| Done { result, updates, divergence: None })
    }

    /// The commits that the updates brought.
    async fn received(&self, updates: &Updates) -> Option<Received> {
        let (repository, (start, end)) = (self.repository.clone(), updates.range.clone()?);
        let paths = crate::update_info_filter::update_paths(&self.request.project);
        Received::between(&repository, &start, &end, paths.as_deref()).await
    }

    /// `GitPushOperation.push`; `expected` is where the target has to be instead of where the request says.
    async fn push(&self, force: ForceMode, expected: Option<String>, progress: &Progress, cx: &mut AsyncApp) -> Option<PushRepoResult> {
        let (repository, request, progress) = (self.repository.clone(), self.request.clone(), progress.clone());
        cx.background_spawn(async move {
            let result = push_once(&repository, &request, force, expected, &progress).await?;
            use PushResultType::{Forced, NewBranch, Success, UpToDate};
            if matches!(result.kind, Success | NewBranch | Forced | UpToDate) {
                crate::push_targets::remember(&request.project, &repository, &request).await;
            }
            Some(result)
        })
        .await
    }

    /// `GitPushOperation.detectRejectedDivergence`: with "fetch first" the remote's commits aren't known here.
    async fn divergence(&self, result: &PushRepoResult, cx: &mut AsyncApp) -> Option<PushDivergence> {
        if !self.offers_force || result.fetch_first {
            return None;
        }
        let (repository, request) = (self.repository.clone(), self.request.clone());
        let found =
            cx.background_spawn(async move { push_divergence::detect(&repository, &request.source, &request.target, None).await }).await;
        found.filter(|divergence| matches!(divergence, PushDivergence::Diverged { .. }))
    }

    /// `GitPushSupport.isForcePushAllowed`.
    fn is_force_allowed(&self, cx: &App) -> bool {
        !self.request.target.is_protected(&update_process::git_options(cx).protected_branches)
    }

    /// `GitVcsSettings.autoUpdateIfPushRejected`, "Auto-update if push of the current branch was rejected", or what the
    /// user wants (`showDialogAndGetExitCode`).
    async fn choose_update(&self, divergence: Option<&PushDivergence>, cx: &mut AsyncApp) -> Choice {
        let (is_silent, saved) = cx.update(|cx| (update_process::git_options(cx).auto_update_on_push, UpdateMethod::saved(cx)));
        if is_silent {
            return Choice::Update(saved);
        }
        // `findRootsWithMergeCommits`: rebasing the branch's merge commits would bring their conflicts back.
        let (repository, request) = (self.repository.clone(), self.request.clone());
        let has_problem = cx
            .background_spawn(async move {
                let target = format!("refs/remotes/{}", request.target.remote_branch());
                repository.has_merges_with_conflicts(&target, &request.source.revision()).await
            })
            .await;
        let (answer, answered) = futures::channel::oneshot::channel();
        let shown = cx.update(|cx| {
            let rejected_by = divergence.map(|divergence| RejectedBy {
                commits: divergence.remote_commits(),
                target: self.request.target.branch.clone(),
                can_force: self.is_force_allowed(cx),
            });
            let dialog = rejected_dialog(&self.request.source.presentation(), saved, has_problem, rejected_by.as_ref(), cx);
            let offers_force = dialog.options.len() == 4;
            let choose = move |choice: Option<usize>, remember: bool, cx: &mut App| {
                let choice = match choice {
                    Some(0) => Choice::Update(UpdateMethod::Merge),
                    Some(1) => Choice::Update(UpdateMethod::Rebase),
                    Some(2) if offers_force => Choice::ForcePush,
                    _ => Choice::Cancel,
                };
                if let Choice::Update(method) = choice {
                    // `savePushUpdateSettings`.
                    update_process::update_git_options(cx, |options| options.auto_update_on_push = remember);
                    if !has_problem && method != saved {
                        method.save(cx);
                    }
                }
                answer.send(choice).ok();
            };
            self.window.update(cx, |_, window, cx| show_rejected(dialog, has_problem, window, choose, cx))
        });
        if shown.is_err() {
            log::warn!("the push's window is gone");
            return Choice::Cancel;
        }
        answered.await.unwrap_or(Choice::Cancel)
    }

    /// `GitPushOperation.update`.
    async fn update(&self, method: UpdateMethod, updates: &mut Updates, cx: &mut AsyncApp) -> UpdateResult {
        let repository = self.repository.clone();
        let tags = cx.update(|cx| jolt_git::FetchTagsMode::from_index(update_process::git_options(cx).fetch_tags));
        let outcome = {
            let message = update_process::saved_as("Update");
            cx.background_spawn(async move { update_process::update_from(&repository, method, tags, false, None, message).await }).await
        };
        cx.update(|cx| {
            for notice in outcome.notifications {
                notice.show(&self.workbench, cx);
            }
        });
        updates.result = Some(updates.result.map_or(outcome.result, |result| result.max(outcome.result)));
        if let Some((start, end)) = outcome.range {
            updates.range = Some(updates.range.take().map_or((start.clone(), end.clone()), |(first, _)| (first, end)));
        }
        outcome.result
    }

    /// `GitPushResultNotification.create`: the result, with the commits the updates brought, and what can be done about a
    /// rejection.
    fn notification(&self, done: Done, received: Option<&Received>, cx: &App) -> Notification {
        let replaced = done.divergence.as_ref().map(PushDivergence::remote_commits);
        let mut notification =
            push_notification(&done.result, done.updates.result, received.map(|received| received.commits), replaced, cx);
        if let Some(received) = received {
            notification.actions.push(received.view_action(received.after_push(cx), &self.workbench));
        }
        let is_stale = done.result.kind == PushResultType::RejectedStaleInfo;
        let is_rejected = done.result.kind == PushResultType::RejectedNoFf && done.updates.result.is_none();
        let is_fetch_first = is_rejected && done.result.fetch_first;
        if is_stale {
            let text = |key: &str, cx: &App| message(GIT, &format!("push.notification.force.with.lease.help{key}"), &[], cx);
            let help = format!("{}<br/>{}", text(".description.first", cx), text(".description.second", cx));
            notification.help = Some((text("", cx).into(), help.into()));
            // What the remote has isn't known, so that nothing can be checked.
            let blind = Self { force: ForceMode::Force, offers_force: false, ..self.clone() };
            let target = escape_html(&self.request.target.branch);
            let question = message(GIT, "push.notification.force.push.anyway.confirmation", &[&target], cx);
            blind.offer("push.notification.force.push.anyway.action", question, &mut notification, cx);
        }
        if is_stale || is_fetch_first {
            let this = self.clone();
            let text = message(GIT, "push.notification.fetch.and.review.action", &[], cx);
            notification.actions.push(NotificationAction::expiring(text, move |window, cx| this.fetch_and_review(window, cx)));
        }
        if let Some(divergence) = done.divergence.filter(|_| is_rejected && !is_fetch_first && self.is_force_allowed(cx)) {
            let question = force_push_question(&self.request.target.branch, divergence.remote_commits(), cx);
            let request = PushRequest { expected_hash: divergence.remote_tip().to_owned(), ..(*self.request).clone() };
            let leased = Self { force: ForceMode::WithLease, offers_force: false, request: Arc::new(request), ..self.clone() };
            leased.offer("push.notification.force.push.action", question, &mut notification, cx);
        }
        if matches!(done.result.kind, PushResultType::Error | PushResultType::RejectedOther)
            || is_stale
            || done.result.kind == PushResultType::RejectedNoFf
        {
            offer_details(&self.workbench, &mut notification, cx);
        }
        notification
    }

    /// `ForcePushNotificationAction`: an action of the notification that does this push once `question` is confirmed.
    fn offer(self, text: &str, question: String, notification: &mut Notification, cx: &App) {
        let handle = notification.handle.clone();
        let ask = move |window: &mut Window, cx: &mut App| {
            let (push, handle) = (self.clone(), handle.clone());
            let confirmed = move |chosen: Option<usize>, cx: &mut App| {
                if chosen == Some(0) {
                    expire_notification(&push.workbench, &handle, cx);
                    push.run(cx);
                }
            };
            AlertDialog::show(push_divergence::force_push_alert(&question, None, cx), window, confirmed, cx);
        };
        notification.actions.push(NotificationAction { expire: false, ..NotificationAction::expiring(message(GIT, text, &[], cx), ask) });
    }

    /// `FetchAndReviewNotificationAction`: fetches the target, then opens the Push dialog, which tells of its commits.
    fn fetch_and_review(&self, window: &mut Window, cx: &mut App) {
        let this = self.clone();
        let Ok(processes) = self.workbench.read_with(cx, |this, _| this.processes.clone()) else { return };
        let progress = Progress::default();
        let text = message(GIT, "push.notification.fetch.progress", &[], cx);
        // `GitFetchSupportImpl.withIndicator`: GitBundle `git.fetch.progress`.
        let running = RunningProcess::start(text.clone(), text, progress.clone(), processes, cx);
        let (repository, PushTarget { remote, branch, .. }) = (self.repository.clone(), self.request.target.clone());
        let task = cx.background_spawn(async move { repository.fetch_branch(&remote, &branch, &progress).await });
        let handle = window.window_handle();
        cx.spawn(async move |cx| {
            let fetched = task.await;
            handle
                .update(cx, |_, window, cx| {
                    running.finish(cx);
                    // Cancelled.
                    let Some(fetched) = fetched else { return };
                    if let Err(error) = fetched {
                        // `VcsNotifier.notifyError` without a title.
                        let text = escape_html(&error.presentable()).replace('\n', "<br/>");
                        let mut failed = Notification::new(update_process::IMPORTANT, "", text, NotificationType::Error);
                        (failed.display_id, failed.sticky) = (Some("git.fetch.error".into()), true);
                        notify(&this.workbench, failed, cx);
                    }
                    let (source, target) = (this.request.source.clone(), this.request.target.clone());
                    this.workbench.update(cx, |workbench, cx| workbench.review_push(source, target, window, cx)).ok();
                })
                .ok();
        })
        .detach();
    }
}

/// Work that git does, as the status bar shows it (`Task.Backgroundable`, `withBackgroundProgress`).
pub(crate) struct RunningProcess {
    process: ProcessId,
    processes: Entity<BackgroundProcesses>,
    _telling: gpui::Task<()>,
}

impl RunningProcess {
    /// `GitStandardProgressAnalyzer.createListener`: `text` over git's last line, with how far it is once git tells it.
    pub(crate) fn start(title: String, text: String, progress: Progress, processes: Entity<BackgroundProcesses>, cx: &mut App) -> Self {
        let cancel = progress.clone();
        let status = Status { text: text.clone().into(), ..Default::default() };
        let cancel: std::rc::Rc<dyn Fn(&mut App)> = std::rc::Rc::new(move |_| cancel.cancel());
        let process = processes.update(cx, |processes, cx| processes.start(title, Some(cancel), status, cx));
        let told = processes.downgrade();
        let telling = cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                let line = progress.line();
                let status = Status { text: text.clone().into(), fraction: jolt_git::transferred(&line), details: line.into() };
                if told.update(cx, |processes, cx| processes.set_status(process, status, cx)).is_err() {
                    return;
                }
            }
        });
        Self { process, processes, _telling: telling }
    }

    pub(crate) fn finish(self, cx: &mut App) {
        self.processes.update(cx, |processes, cx| processes.finish(self.process, cx));
    }
}

/// `GitPushOperation.doPush` for the request, read into the source's result; none once cancelled.
async fn push_once(
    repository: &Repository,
    request: &PushRequest,
    force: ForceMode,
    expected: Option<String>,
    progress: &Progress,
) -> Option<PushRepoResult> {
    let source = request.source.revision();
    let target = format!("refs/remotes/{}", request.target.remote_branch());
    // `createPushSpec`: the target's full name to set an upstream, and for a commit, which doesn't tell git what to make.
    let target_ref = if request.set_upstream || !request.source.is_branch() {
        format!("refs/heads/{}", request.target.branch)
    } else {
        request.target.branch.clone()
    };
    // `getForceMode`: `git.use.push.force.with.lease` is on by default.
    let force = match force {
        ForceMode::None => jolt_git::Force::None,
        ForceMode::WithLease => jolt_git::Force::WithLease {
            branch: request.target.branch.clone(),
            hash: expected.unwrap_or_else(|| request.expected_hash.clone()),
        },
        ForceMode::Force => jolt_git::Force::Force,
    };
    let options = jolt_git::PushOptions {
        remote: request.target.remote.clone(),
        spec: format!("{source}:{target_ref}"),
        set_upstream: request.set_upstream,
        force,
        tag_mode: request.tag_mode.clone(),
        skip_hooks: false,
    };
    let pushed = repository.push(options, progress).await?;
    Some(push_repo_result(&pushed, &source, &target))
}

/// `GitRejectedPushUpdateDialog` for the project's one repository: Merge, Rebase (or Rebase
/// Anyway over merge commits), Force Push where the remote's commits are known and may be replaced, and Cancel. Merge is
/// the default unless rebasing is the saved method.
fn rejected_dialog(branch: &str, saved: UpdateMethod, has_problem: bool, rejected_by: Option<&RejectedBy>, cx: &App) -> AlertOptions {
    let text = |key: &str, args: &[&str]| message(GIT, &format!("push.rejected.{key}"), args, cx);
    let raw = |key: &str| ActionTexts::message(GIT, &format!("push.rejected.{key}"), &[], cx).unwrap_or_default();
    // `makeDescription`, its HTML's no-break space after the first sentence kept.
    let mut description = format!("{}&nbsp;", text("only.one.git.repo", &[&escape_html(branch)]));
    match rejected_by {
        None if has_problem => description.push_str(&text("merge.needed.with.problem", &[])),
        None => description.push_str(&text("merge.needed", &[])),
        Some(by) => {
            let target = escape_html(&by.target);
            let commits = text("remote.commits", &[&target, &by.commits.to_string(), &escape_html(branch)]);
            description.push_str(&format!("<br/><br/>{commits}<br/><br/>"));
            if by.can_force {
                description.push_str(&text("force.or.update", &[]));
            } else {
                description.push_str(&format!("{}&nbsp;{}", text("update.to.keep", &[]), text("force.prohibited", &[&target])));
            }
            if has_problem {
                description.push_str(&format!("<br/><br/>{}", text("merge.recommended", &[])));
            }
        }
    }
    let mut options: Vec<gpui::SharedString> = vec![raw("merge"), raw(if has_problem { "rebase.anyway" } else { "rebase" })];
    if rejected_by.is_some_and(|by| by.can_force) {
        options.push(raw("force.push"));
    }
    // CommonBundle's Cancel.
    options.push("Cancel".into());
    AlertOptions {
        title: text("dialog.title", &[]).into(),
        message: format!("<html>{description}</html>").into(),
        options,
        // `setDefaultAndFocusedActions`.
        default: if !has_problem && saved == UpdateMethod::Rebase { 1 } else { 0 },
        icon: AlertIcon::Warning,
        // `CommonBundle.settingsTitle`: "Settings" on current macOS.
        do_not_ask: Some(format!("<html>{}", text("remember.checkbox", &["Settings"])).into()),
        help: Some("reference.VersionControl.Git.UpdateOnRejectedPushDialog"),
    }
}

/// Shows that dialog, with the focus on Cancel where a rebase would bring conflicts back, and else on the method that isn't the
/// default one (`setDefaultAndFocusedActions`).
fn show_rejected(
    dialog: AlertOptions,
    has_problem: bool,
    window: &Window,
    choose: impl FnOnce(Option<usize>, bool, &mut App) + 'static,
    cx: &mut App,
) {
    let focused = if has_problem { dialog.options.len() - 1 } else { 1 - dialog.default };
    AlertDialog::show_focused(dialog, focused, window, choose, cx);
}

/// For the debug port: that dialog, made up from `METHOD|PROBLEM|SOURCE|TARGET|COUNT|FORCE`, which does nothing.
pub(crate) fn debug_rejected(spec: &str, window: &mut Window, cx: &mut App) -> Result<(), String> {
    let [method, problem, source, target, count, force] = spec.split('|').collect::<Vec<_>>()[..] else {
        return Err("expected METHOD|PROBLEM|SOURCE|TARGET|COUNT|FORCE".into());
    };
    let saved = if method == "REBASE" { UpdateMethod::Rebase } else { UpdateMethod::Merge };
    let commits = count.parse().map_err(|_| "COUNT is no number".to_owned())?;
    let rejected_by = RejectedBy { commits, target: target.to_owned(), can_force: force == "true" };
    let dialog = rejected_dialog(source, saved, problem == "true", Some(&rejected_by).filter(|by| by.commits > 0), cx);
    show_rejected(dialog, problem == "true", window, |_, _, _| {}, cx);
    Ok(())
}

#[cfg(test)]
mod tests {
    use jolt_util::machine_path::MachinePath;

    use super::*;
    use crate::push_dialog::PushSource;
    use crate::test_support::{diverged_project, git, load_texts};
    use gpui::TestAppContext;

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
        });
    }

    /// Of `main` to `origin/work`, which it expects at `expected`. The update isn't offered: another branch is checked out.
    fn push(repository: &Repository, force: ForceMode, expected: &str, cx: &mut TestAppContext) -> Push {
        let request = PushRequest {
            project: repository.root().to_owned(),
            source: PushSource::Branch("main".into()),
            target: PushTarget { remote: "origin".into(), branch: "work".into(), new_branch: false, sets_upstream: false },
            set_upstream: false,
            tag_mode: None,
            expected_hash: expected.to_owned(),
            tracked_target: true,
            current_source: false,
        };
        Push {
            repository: repository.clone(),
            request: Arc::new(request),
            force,
            offers_force: true,
            window: cx.add_empty_window().update(|window, _| window.window_handle()),
            workbench: WeakEntity::new_invalid(),
        }
    }

    /// Does it, and gives the notification's text, its actions' texts and whether it has help.
    async fn told(push: &Push, cx: &mut TestAppContext) -> (String, Vec<String>, bool) {
        let doing = push.clone();
        let execute = async move |mut cx: AsyncApp| {
            let done = doing.execute(&Progress::default(), &mut cx).await.expect("not cancelled");
            let received = doing.received(&done.updates).await;
            (done, received)
        };
        let (done, received) = cx.spawn(execute).await;
        let notification = cx.update(|cx| push.notification(done, received.as_ref(), cx));
        let actions = notification.actions.iter().map(|action| action.text.to_string()).collect();
        (notification.content.to_string(), actions, notification.help.is_some())
    }

    #[gpui::test]
    async fn a_rejection_offers_what_helps(cx: &mut TestAppContext) {
        init(cx);
        let (_folder, _others, repository) = diverged_project();
        let at = crate::test_support::on_worker(&repository, cx);
        let root = repository.root().to_owned();
        let known = git(MachinePath::new(&root), &["rev-parse", "origin/work"]);

        // The last commit there isn't known here.
        let plain = push(&at, ForceMode::None, &known, cx);
        let (text, actions, _) = told(&plain, cx).await;
        assert_eq!(
            text,
            "<b>Push rejected</b><br/>Push to origin/work was rejected. The remote has commits that are not fetched. Fetch them to see \
             what the push replaces."
        );
        assert_eq!(actions, ["Fetch and review\u{2026}"]);
        // A force push says where it expects the branch, and the remote doesn't take it.
        let forced = push(&at, ForceMode::WithLease, &known, cx);
        let (text, actions, has_help) = told(&forced, cx).await;
        assert_eq!(text, "<b>Push rejected</b><br/>Force-with-lease push main to origin/work was rejected");
        assert_eq!((actions, has_help), (vec!["Force push anyway".to_owned(), "Fetch and review\u{2026}".to_owned()], true));

        // Once they are fetched it can tell what a force push replaces.
        git(MachinePath::new(&root), &["fetch", "-q", "origin"]);
        let (text, actions, has_help) = told(&plain, cx).await;
        assert_eq!(text, "<b>Push rejected</b><br/>Push to origin/work was rejected. origin/work has 2 commits that are not in main.");
        assert_eq!((actions, has_help), (vec!["Force push\u{2026}".to_owned()], false));
        // Not for a protected branch, nor again after a force push.
        cx.update(|cx| cx.set_global(jolt_settings::GitOptions { protected_branches: "work".into(), ..Default::default() }));
        assert!(told(&plain, cx).await.1.is_empty());
        cx.update(|cx| cx.set_global(jolt_settings::GitOptions::default()));
        let derived = Push { offers_force: false, ..plain };
        let (text, actions, _) = told(&derived, cx).await;
        assert_eq!((text.as_str(), actions.len()), ("<b>Push rejected</b><br/>Push to origin/work was rejected", 0));

        let now = git(MachinePath::new(&root), &["rev-parse", "origin/work"]);
        let forced = push(&at, ForceMode::WithLease, &now, cx);
        let (text, ..) = told(&forced, cx).await;
        assert_eq!(text, "<b>Force pushed main to origin/work</b><br/>");
        assert_eq!(
            git(MachinePath::new(&root), &["ls-remote", "origin", "work"]).split('\t').next(),
            Some(&*git(MachinePath::new(&root), &["rev-parse", "main"]))
        );
    }

    #[gpui::test]
    async fn after_an_update_it_offers_what_came(cx: &mut TestAppContext) {
        init(cx);
        let (_folder, _others, repository) = diverged_project();
        let at = crate::test_support::on_worker(&repository, cx);
        cx.update(|cx| cx.set_global(jolt_settings::GitOptions { auto_update_on_push: true, ..Default::default() }));
        let push = push(&at, ForceMode::None, "", cx);
        let request = PushRequest { current_source: true, ..(*push.request).clone() };
        let (text, actions, _) = told(&Push { request: Arc::new(request), ..push }, cx).await;
        assert_eq!(text, "<b>Pushed 2 commits to origin/work</b><br/>2 commits received during the push operation");
        assert_eq!(actions, ["View received commits"]);
    }

    #[gpui::test]
    async fn one_that_is_cancelled_says_nothing(cx: &mut TestAppContext) {
        init(cx);
        let (_folder, _others, repository) = diverged_project();
        let at = crate::test_support::on_worker(&repository, cx);
        let push = push(&at, ForceMode::Force, "", cx);
        let before = git(MachinePath::new(repository.root()), &["ls-remote", "origin", "work"]);
        let progress = Progress::default();
        progress.cancel();
        assert!(cx.spawn(async move |mut cx| push.execute(&progress, &mut cx).await).await.is_none());
        assert_eq!(git(MachinePath::new(repository.root()), &["ls-remote", "origin", "work"]), before);
    }

    #[gpui::test]
    fn the_question_after_a_rejection(cx: &mut TestAppContext) {
        init(cx);
        let asked = |saved, has_problem, rejected_by: Option<RejectedBy>, cx: &mut TestAppContext| {
            let options = cx.update(|cx| rejected_dialog("main", saved, has_problem, rejected_by.as_ref(), cx));
            let buttons: Vec<String> = options.options.iter().map(|text| text.to_string()).collect();
            (options.message.to_string(), buttons.join("|"), options.default)
        };
        let by = |commits, can_force| Some(RejectedBy { commits, target: "work".into(), can_force });
        const FIRST: &str = "<html>Push of the current branch \"main\" was rejected.&nbsp;";

        let (text, buttons, default) = asked(UpdateMethod::Rebase, false, None, cx);
        assert_eq!(text, format!("{FIRST}Remote changes need to be merged before pushing.</html>"));
        assert_eq!((buttons.as_str(), default), ("&Merge|&Rebase|Cancel", 1));
        let (text, buttons, default) = asked(UpdateMethod::Merge, false, by(1, true), cx);
        assert_eq!(
            text,
            format!(
                "{FIRST}<br/><br/>\"work\" has 1 commit that is not in \"main\".<br/><br/>Force push to replace them, or merge or rebase to \
                 keep them.</html>"
            )
        );
        assert_eq!((buttons.as_str(), default), ("&Merge|&Rebase|&Force Push|Cancel", 0));
        let (text, buttons, default) = asked(UpdateMethod::Rebase, true, by(3, false), cx);
        assert_eq!(
            text,
            format!(
                "{FIRST}<br/><br/>\"work\" has 3 commits that are not in \"main\".<br/><br/>Merge or rebase to keep them, then push \
                 again.&nbsp;Force push to \"work\" is prohibited.<br/><br/><b>Merge is highly recommended</b>, because there are non-pushed \
                 merge commits. Rebasing them can lead to problems.</html>"
            )
        );
        assert_eq!((buttons.as_str(), default), ("&Merge|Rebase Anyway|Cancel", 0));
    }
}
