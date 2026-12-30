// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/update/GitUpdateInfoAsLog.kt
// - plugins/git4idea/backend/src/update/GitUpdateSession.kt
// - plugins/git4idea/backend/src/actions/GitMergeAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/update/VcsUpdateTask.kt

//! The commits that an update, a pull, a merge or a push's update brought: the notification that tells of them, and the tab of the
//! log that has them.

use jolt_git::{LogQuery, Progress};
use jolt_ui::notification_balloon::{NotificationAction, NotificationType};

use super::*;
use crate::git::Repository;
use crate::git_operations::VCS_NOTIFICATIONS;
use crate::main_menu::{git_message, message};
use crate::update_process::UpdateResult;

/// The commits that came to the current branch (`GitUpdateInfoAsLog.NotificationData`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Received {
    /// The merge bases with the other branch before and after (`HashRange`), as the log's filter takes them.
    range: String,
    pub commits: usize,
    /// How many files have changed since.
    files: usize,
    /// How many of the commits change what the Git settings page filters them by, if it does (`filteredCommitsCount`).
    matching: Option<usize>,
}

impl Received {
    /// `calculateDataFromGit`: nothing without commits.
    pub(crate) fn between(repository: &Repository, start: &str, end: &str, paths: Option<&[String]>) -> Option<Self> {
        let range = format!("{start}..{end}");
        let commits = repository.here().count_commits(&range).filter(|commits| *commits > 0)?;
        let matching = paths.and_then(|paths| {
            let paths = paths.iter().map(|path| jolt_vcs_log::filters::plain_path(path).to_owned()).collect();
            let query = LogQuery { starts: vec![range.clone()], paths, ..Default::default() };
            Some(repository.here().find_commits(&query, &Progress::default()).ok()??.len())
        });
        Some(Self { files: repository.here().updated_files(start), commits, matching, range })
    }

    /// `getBodyForUpdateNotification`.
    fn body(&self, cx: &App) -> SharedString {
        match self.matching {
            None => SharedString::default(),
            Some(0) => git_message("git.update.no.commits.matching.filters", cx).into(),
            Some(count) => message(GIT, "git.update.commits.matching.filters", &[&count.to_string()], cx).into(),
        }
    }

    /// `GitPushResultNotification.create`: the text of the action that shows them after a push.
    pub(crate) fn after_push(&self, cx: &App) -> String {
        match self.matching.filter(|count| *count > 0) {
            Some(count) => message(GIT, "push.notification.view.filtered.commits.actions", &[&count.to_string()], cx),
            None => message(GIT, "push.notification.view.received.commits.action", &[&self.commits.to_string()], cx),
        }
    }

    /// `getTitleForUpdateNotification`.
    fn title(&self, cx: &App) -> SharedString {
        message(GIT, "git.update.files.updated.in.commits", &[&self.files.to_string(), &self.commits.to_string()], cx).into()
    }

    /// Opens their tab.
    pub(crate) fn view_action(&self, text: impl Into<SharedString>, workbench: &gpui::WeakEntity<Workbench>) -> NotificationAction {
        let (range, workbench) = (self.range.clone(), workbench.clone());
        let view = move |window: &mut Window, cx: &mut App| {
            _ = workbench.update(cx, |this, cx| this.show_received(&range, true, window, cx));
        };
        NotificationAction { expire: false, ..NotificationAction::expiring(text, view) }
    }
}

/// The paths that the project's settings filter the commits by.
pub(super) fn wanted_paths(workbench: &gpui::WeakEntity<Workbench>, cx: &App) -> Option<Vec<String>> {
    workbench.read_with(cx, |this, _| crate::update_info_filter::update_paths(&this.root)).ok()?
}

const GIT: &str = "messages.GitBundle";
const VCS: &str = "messages.VcsBundle";

/// `VcsUpdateTask.handleResult` and `GitUpdateSession.showNotification`: the files and commits that an update brought, that there
/// are none, or that it was cancelled.
fn update_notification(result: UpdateResult, received: Option<&Received>, cx: &App) -> Notification {
    let (title, content, kind, id) = match received.filter(|received| received.files > 0) {
        Some(received) if result.is_success() => {
            (received.title(cx), received.body(cx), NotificationType::Information, "git.project.updated")
        }
        Some(received) => {
            let title = git_message("git.update.project.partially.updated.title", cx);
            (title.into(), received.title(cx), NotificationType::Warning, "git.project.partially.updated")
        }
        None => {
            let (key, kind) = match result.is_success() {
                true => ("message.text.all.files.are.up.to.date", NotificationType::Information),
                false => ("progress.text.updating.canceled", NotificationType::Warning),
            };
            (SharedString::default(), message(VCS, key, &[], cx).into(), kind, "vcs.project.update.finished")
        }
    };
    let mut notification = Notification::new(VCS_NOTIFICATIONS, title, content, kind);
    notification.display_id = Some(id.into());
    notification
}

/// `GitMergeAction.handleResult`: the same after a pull or a merge.
fn merge_notification(received: Option<&Received>, cx: &App) -> Notification {
    let (title, content, id) = match received {
        Some(received) => (received.title(cx), received.body(cx), "git.files.updated.after.merge"),
        None => {
            let text = message(VCS, "message.text.all.files.are.up.to.date", &[], cx);
            (SharedString::default(), text.into(), "git.all.files.are.up.to.date")
        }
    };
    let mut notification = Notification::new(VCS_NOTIFICATIONS, title, content, NotificationType::Information);
    notification.display_id = Some(id.into());
    notification
}

/// Tells what an update brought.
pub(crate) fn tell_updated(result: UpdateResult, received: Option<Received>, workbench: &gpui::WeakEntity<Workbench>, cx: &mut App) {
    let mut notification = update_notification(result, received.as_ref(), cx);
    if let Some(received) = &received {
        if received.files > 0 {
            let text = git_message("action.NotificationAction.GitUpdateSession.text.view.commits", cx);
            notification.actions.push(received.view_action(text, workbench));
        }
        open_tab(received, workbench, cx);
    }
    notify(workbench, notification, cx);
}

/// Tells what a pull or a merge brought.
pub(super) fn tell_merged(received: Option<Received>, workbench: &gpui::WeakEntity<Workbench>, cx: &mut App) {
    let mut notification = merge_notification(received.as_ref(), cx);
    if let Some(received) = &received {
        let text = git_message("action.NotificationAction.GitMergeAction.text.view.commits", cx);
        notification.actions.push(received.view_action(text, workbench));
        open_tab(received, workbench, cx);
    }
    notify(workbench, notification, cx);
}

/// `calculateDataAndCreateLogTab`: opens the tab of the commits, behind the others.
pub(crate) fn open_tab(received: &Received, workbench: &gpui::WeakEntity<Workbench>, cx: &mut App) {
    let Ok(main) = workbench.read_with(cx, |this, _| this.main_window) else { return };
    let show =
        |this: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| this.show_received(&received.range, false, window, cx);
    _ = main.update(cx, |_, window, cx| workbench.update(cx, |this, cx| show(this, window, cx)));
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::test_support;

    #[gpui::test]
    fn tells_what_came(cx: &mut TestAppContext) {
        let (folder, repository) = test_support::repository(&[("a.txt", "a\n"), ("b.txt", "b\n")]);
        let head = || test_support::git(folder.path(), &["rev-parse", "HEAD"]);
        let start = head();
        test_support::commit(folder.path(), &[("a.txt", "1\n")], "second");
        let at = test_support::on_worker(&repository, cx);
        let between = |end: &str, paths: Option<&[String]>| Received::between(&at, &start, end, paths);
        let one = between(&head(), None);
        test_support::commit(folder.path(), &[("a.txt", "2\n"), ("b.txt", "2\n")], "third");
        let two = between(&head(), None);
        let [some, none] = ["b.txt", "c/"].map(|path| between(&head(), Some(&[path.to_owned()])));
        assert_eq!(between(&start, None), None);

        cx.update(|cx| {
            test_support::load_texts(cx);
            let shown = |notification: Notification| (notification.title.to_string(), notification.content.to_string());
            let updated = |result, received: &Option<Received>| shown(update_notification(result, received.as_ref(), cx));
            let texts = |title: &str, content: &str| (title.to_owned(), content.to_owned());
            assert_eq!(updated(UpdateResult::Success, &one), texts("1 file updated in 1 commit", ""));
            assert_eq!(updated(UpdateResult::Success, &two), texts("2 files updated in 2 commits", ""));
            let partial = texts("Project Partially Updated", "2 files updated in 2 commits");
            assert_eq!(updated(UpdateResult::Error, &two), partial);
            // With the paths of the settings.
            assert_eq!(updated(UpdateResult::Success, &some), texts("2 files updated in 2 commits", "1 commit matching filters"));
            assert_eq!(updated(UpdateResult::Success, &none), texts("2 files updated in 2 commits", "No commits matching filters"));
            assert_eq!(updated(UpdateResult::Error, &some), partial);
            let action = |received: &Option<Received>| received.as_ref().expect("commits").after_push(cx);
            assert_eq!(action(&some), "View 1 commit matching the filter");
            assert_eq!((action(&none), action(&two)), ("View received commits".to_owned(), "View received commits".to_owned()));
            assert_eq!(updated(UpdateResult::Success, &None), texts("", "All files are up to date"));
            assert_eq!(updated(UpdateResult::Cancel, &None), texts("", "Update canceled"));
            assert_eq!(shown(merge_notification(two.as_ref(), cx)), texts("2 files updated in 2 commits", ""));
            assert_eq!(shown(merge_notification(None, cx)), texts("", "All files are up to date"));
        });
    }
}
