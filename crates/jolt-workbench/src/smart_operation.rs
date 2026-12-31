// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/branch/GitSmartOperationDialog.java
// - plugins/git4idea/backend/src/branch/GitBranchUiHandlerImpl.java
// - plugins/git4idea/backend/src/branch/GitBranchOperation.java
// - plugins/git4idea/backend/src/ui/ChangesBrowserWithRollback.java
// - plugins/git4idea/backend/src/util/GitSimplePathsBrowser.java
// - plugins/git4idea/backend/src/util/GitPreservingProcess.kt
// - plugins/git4idea/backend/src/util/GitUntrackedFilesHelper.java

//! Operations that take the work tree to another commit, and what stands in their way. Local changes can be stashed for as long as
//! the operation runs, or overwritten; the user is asked which. What Git refuses for other reasons is told in a notification.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use futures::channel::oneshot;
use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Context, Entity, IntoElement, ParentElement as _, Render, Size, Styled as _,
    Subscription, WeakEntity, Window, div, px, size,
};
use jolt_git::{Change, Overwritten, UpdateFailure};
use jolt_protocol::{GitLocalChanges, GitOperation, GitOperationDone, GitStashedChanges};
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, Follow, PackCheck};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationType, escape_html};
use jolt_ui::popup_menu::{ActionShortcuts, ContextMenu, MenuEntry, MenuItem};
use jolt_ui::rich_label::RichLabel;
use jolt_ui::scrollbar::scroll_pane_minimum_size;
use jolt_ui::size_aware::size_aware;
use jolt_ui::{ActionButton, ActiveTheme as _};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::change_diff::ChangeRequest;
use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, TreeKind, browser_panel, browser_size, show_dialog_menu};
use crate::context_menus::{action_icon, diff_items};
use crate::editor_area::SaveReason;
use crate::file_statuses::FileStatuses;
use crate::git::Repository;
use crate::main_menu::{control_text, message};
use crate::project_view::file_icon_for;
use crate::select_files_dialog::{SelectFilesDialog, files_tree};
use crate::stage_tree::{self, Kind, Place};
use crate::update_process;
use crate::workbench::{Workbench, notify};

const GIT: &str = "messages.GitBundle";
const VCS: &str = "messages.VcsBundle";
const IMPORTANT: &str = "Vcs Important Notifications";
/// `IdeActions.CHANGES_VIEW_ROLLBACK`, whose shortcut and icon `RollbackDialogAction` has.
const ROLLBACK: &str = "ChangesView.Revert";
/// The border under the dialog's text (`createNorthPanel`).
const TEXT_GAP: f32 = 10.;

/// An operation, the repository it is for, and where the user is asked and told about it.
#[derive(Clone)]
pub(crate) struct Operation {
    pub repository: Repository,
    /// As texts name it: "checkout".
    pub name: String,
    /// The key of the button's text that has it overwrite local changes; without one that isn't offered.
    pub force: Option<&'static str>,
    /// What the status bar shows while it runs.
    pub progress: String,
    pub window: AnyWindowHandle,
    pub workbench: WeakEntity<Workbench>,
}

/// An operation that didn't take place.
#[derive(Debug)]
pub(crate) struct Refused {
    pub failure: UpdateFailure,
    /// The user gave it up, or has been told already why it didn't work.
    pub is_known: bool,
}

/// `GitSmartOperationDialog.Choice`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Smart,
    Force,
    Cancel,
}

impl Operation {
    /// Does it, first as it is, and then as the user wants if local changes stand in its way: a second time with them stashed, or
    /// overwriting them.
    pub async fn run(&self, operation: GitOperation, cx: &mut AsyncApp) -> Result<(), Refused> {
        self.in_window(cx, |this, window, cx| {
            this.editors().update(cx, |editors, cx| editors.save_all(SaveReason::Asked, window, cx));
        });
        let Some(done) = self.attempt(operation.clone(), GitLocalChanges::Keep, cx).await else { return Ok(()) };
        let Err(failure) = done.failure else { return Ok(()) };
        let UpdateFailure::LocalChangesOverwritten(blocked) = &failure else { return Err(Refused { failure, is_known: false }) };
        let local_changes = match self.ask(blocked, cx).await {
            Choice::Cancel => return Err(Refused { failure, is_known: true }),
            Choice::Force => GitLocalChanges::Overwrite,
            Choice::Smart => {
                let with_index = cx.update(|cx| update_process::git_options(cx).staging_area);
                GitLocalChanges::Stash { message: update_process::saved_as(&self.name), with_index }
            }
        };
        let Some(GitOperationDone { failure, stashed }) = self.attempt(operation, local_changes, cx).await else { return Ok(()) };
        let is_known = matches!(stashed, GitStashedChanges::NotStashed(_));
        if let Some(notice) = update_process::stashed_notice(stashed, &self.name, self.repository.root()) {
            self.in_window(cx, |_, _, cx| notice.show(&cx.weak_entity(), cx));
        }
        failure.map_err(|failure| Refused { failure, is_known })
    }

    /// Has the worker do it as a process of the status bar's; without a workbench any more it isn't done.
    async fn attempt(&self, operation: GitOperation, local_changes: GitLocalChanges, cx: &mut AsyncApp) -> Option<GitOperationDone> {
        let (progress, repository) = (self.progress.clone(), self.repository.clone());
        let work = async move { repository.run_operation(operation, local_changes).await };
        let task = self.workbench.update(cx, |this, cx| this.run_in_background(progress, String::new(), work, cx)).ok()?;
        Some(task.await)
    }

    pub fn in_window(&self, cx: &mut AsyncApp, act: impl FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>)) {
        let workbench = self.workbench.clone();
        let done = cx.update_window(self.window, |_, window, cx| workbench.update(cx, |this, cx| act(this, window, cx)));
        if let Err(error) = done.and_then(|done| done) {
            log::error!("cannot tell about {}: {error}", self.name);
        }
    }

    /// `showSmartOperationDialog`.
    async fn ask(&self, blocked: &Overwritten, cx: &mut AsyncApp) -> Choice {
        let files: HashSet<MachinePathBuf> = blocked.files.iter().map(MachinePathBuf::from).collect();
        let repository = self.repository.clone();
        // `GitUtil.findLocalChangesForPaths`.
        let changes = {
            let files = files.clone();
            let changes =
                cx.background_spawn(async move { repository.status(false).await.map(|status| status.changes).unwrap_or_default() });
            let is_blocked = |change: &Change| {
                files.contains(MachinePath::new(&change.path))
                    || change.old_path.as_ref().is_some_and(|old| files.contains(MachinePath::new(old)))
            };
            changes.await.into_iter().filter(is_blocked).collect::<Vec<_>>()
        };
        let mut paths: Vec<MachinePathBuf> = files.into_iter().collect();
        paths.sort();
        let (answer, answered) = oneshot::channel();
        self.in_window(cx, |this, window, cx| self.show_question(this, changes, paths, answer, window, cx));
        answered.await.unwrap_or(Choice::Cancel)
    }

    fn show_question(
        &self,
        workbench: &Workbench,
        changes: Vec<Change>,
        paths: Vec<MachinePathBuf>,
        answer: oneshot::Sender<Choice>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let name = capitalize(&self.name);
        let text = |key: &str, cx: &App| message(GIT, &format!("smart.operation.dialog.{key}"), &[&name], cx);
        let label = RichLabel::new(message(GIT, "smart.operation.dialog.north.panel.label.stash.text", &[&name, "Jolt"], cx));
        let (root, repository, this) = (workbench.root().to_owned(), self.repository.clone(), self.workbench.clone());
        let content = cx.new(|cx| Question::new(repository, root.clone(), this, label, changes, paths, cx));
        let force = self
            .force
            .map(|key| DialogButton::new(control_text(GIT, key, &[], cx)).tooltip(text("operation.name.and.overwrite.local.changes", cx)));
        let options = DialogOptions {
            buttons: vec![
                DialogButton::new(text("don.t.operation.name", cx)).focused(),
                DialogButton::default(text("smart.operation.name", cx)).tooltip(text("ok.action.stash.description", cx)),
            ],
            left_buttons: force.into_iter().collect(),
            place: Some(jolt_settings::window_state::dialog_place(&root, "git4idea.branch.GitSmartOperationDialog", window, cx)),
            pack: Some(Follow::Minimum(content.read(cx).minimum_size(window, cx))),
            ..DialogOptions::new(text("git.operation.name.problem", cx), content.clone(), content.read(cx).preferred_size(window, cx))
        };
        let done = move |result, _: &mut App| {
            let choice = match result {
                DialogResult::Button(1) => Choice::Smart,
                DialogResult::Left(_) => Choice::Force,
                _ => Choice::Cancel,
            };
            _ = answer.send(choice);
        };
        DialogWrapper::open(options, window, done, cx);
    }

    /// Tells in the important group's balloon why it didn't take place (`GitBranchOperation.fatalError` and those beside it): `title`
    /// is for what has no words of its own.
    pub fn tell(&self, refused: Refused, title: &str, cx: &mut AsyncApp) {
        if refused.is_known {
            return;
        }
        self.in_window(cx, |_, _, cx| {
            let notification = match &refused.failure {
                UpdateFailure::Unmerged => self.unmerged_notification(cx),
                UpdateFailure::UntrackedOverwritten(blocked) => self.untracked_notification(blocked, cx),
                failure => error(title, "git.branch.operation.error", escape_html(&failure.presentable())),
            };
            notify(&cx.weak_entity(), notification, cx);
        });
    }

    /// `showUnmergedFilesNotification`.
    fn unmerged_notification(&self, cx: &App) -> Notification {
        let title = message(GIT, "branch.ui.handler.can.not.operation.name.because.of.unmerged.files", &[&self.name], cx);
        let content = message(GIT, "branch.ui.handler.unmerged.files.error.notification.text", &[&self.name], cx);
        let mut notification = error(&title, "git.unresolved.conflicts", content);
        let resolve = message(GIT, "branch.ui.handler.unmerged.files.error.resolve.conflicts.action.text", &[], cx);
        notification.actions.push(NotificationAction::unported(resolve));
        notification
    }

    /// `GitUntrackedFilesHelper.notifyUntrackedFilesOverwrittenBy`.
    fn untracked_notification(&self, blocked: &Overwritten, cx: &App) -> Notification {
        let title = message(GIT, "notification.title.untracked.files.prevent.operation", &[&capitalize(&self.name)], cx);
        let content = message(GIT, "notification.content.untracked.files.prevent.operation.move.or.commit", &[&self.name, ""], cx);
        let mut notification = error(&title, "untracked.files.overwritten", content);
        let files: Vec<MachinePathBuf> = blocked.files.iter().map(MachinePathBuf::from).collect();
        let (name, root, workbench) = (self.name.clone(), self.repository.root().to_owned(), self.workbench.clone());
        let view = message(VCS, "action.NotificationAction.VFSListener.text.view.files", &[], cx);
        // It stays, to look again.
        notification.actions.push(NotificationAction {
            expire: false,
            ..NotificationAction::expiring(view, move |window, cx| {
                let project = workbench.read_with(cx, |this, _| this.root().to_owned()).unwrap_or_else(|_| root.clone());
                show_untracked(&name, files.clone(), &root, &project, workbench.clone(), window, cx);
            })
        });
        notification
    }
}

fn error(title: &str, display_id: &'static str, content: String) -> Notification {
    let mut notification = Notification::new(IMPORTANT, title.to_owned(), content, NotificationType::Error);
    notification.display_id = Some(display_id.into());
    notification.sticky = true;
    notification
}

/// `StringUtil.capitalize`.
fn capitalize(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect()
}

/// `UntrackedFilesDialog`: the untracked files in the way of the operation called `name`.
fn show_untracked(
    name: &str,
    files: Vec<MachinePathBuf>,
    root: &MachinePath,
    project: &MachinePath,
    workbench: WeakEntity<Workbench>,
    window: &mut Window,
    cx: &mut App,
) {
    let prompt = message(GIT, "dialog.message.untracked.files.will.be.overwritten.by.operation", &[name], cx);
    let title = message(GIT, "dialog.title.untracked.files.preventing.operation", &[&capitalize(name)], cx);
    let content = cx.new(|cx| SelectFilesDialog::to_look_at(files, root, project, workbench, cx).prompt(&prompt));
    let (north, browser) = (content.read(cx).north_size(window, cx), browser_size(cx));
    let options = DialogOptions {
        buttons: vec![DialogButton::default("OK")],
        focus: Some(content.read(cx).tree_focus(cx)),
        ..DialogOptions::new(title, content, size(browser.width.max(north.width.ceil()), browser.height + north.height))
    };
    DialogWrapper::open(options, window, |_, _| {}, cx);
}

/// The dialog's content: its text over the files.
struct Question {
    repository: Repository,
    project_root: MachinePathBuf,
    workbench: WeakEntity<Workbench>,
    text: RichLabel,
    /// The height the text has in the dialog's width.
    text_height: Rc<Cell<f32>>,
    /// The changes in the way when it opened (`myOriginalChanges`), of which those still there show.
    original: Vec<Change>,
    changes: Vec<Change>,
    tree: Entity<ChangesTree>,
    menu: ContextMenu,
    _statuses: Subscription,
}

impl Question {
    fn new(
        repository: Repository,
        project_root: MachinePathBuf,
        workbench: WeakEntity<Workbench>,
        text: RichLabel,
        changes: Vec<Change>,
        paths: Vec<MachinePathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let tree = if changes.is_empty() {
            // `GitSimplePathsBrowser`: the files as Git names them, without anything to do with them.
            files_tree(Kind::Paths, paths, repository.root(), &project_root, None, cx)
        } else {
            let options = ChangesTreeOptions {
                kind: TreeKind::Browser,
                project: project_root.clone(),
                icon: file_icon_for,
                inclusion: None,
                actions: &["Diff.ShowDiff", "Diff.ShowStandaloneDiff", ROLLBACK],
                opens: true,
            };
            cx.new(|cx| ChangesTree::new(options, cx))
        };
        cx.subscribe(&tree, |this, _, event: &ChangesTreeEvent, cx| match event {
            ChangesTreeEvent::Open(_) => this.perform("Diff.ShowDiff", cx),
            ChangesTreeEvent::Perform(id) => this.perform(id, cx),
            ChangesTreeEvent::SelectionChanged { .. } => cx.notify(),
            ChangesTreeEvent::ContextMenu(position) if !this.original.is_empty() => {
                show_dialog_menu(cx.entity_id(), |this| &mut this.menu, *position, Self::menu_entries, Self::perform, cx)
            }
            _ => {}
        })
        .detach();
        // `MyChangeListListener`.
        let statuses = cx.observe_global::<FileStatuses>(|this, cx| this.read_changes(cx));
        let original = changes.clone();
        let menu = ContextMenu::default();
        let this = Self {
            repository,
            project_root,
            workbench,
            text,
            text_height: Rc::default(),
            original,
            changes,
            tree,
            menu,
            _statuses: statuses,
        };
        if !this.original.is_empty() {
            this.show_changes(cx);
            this.tree.update(cx, |tree, cx| tree.reset_state(cx));
        }
        this
    }

    fn show_changes(&self, cx: &mut Context<Self>) {
        let (place, changes) = (Place::new(self.repository.root(), &self.project_root), self.changes.clone());
        self.tree
            .update(cx, |tree, cx| tree.set_nodes(place, move |place, grouping| stage_tree::commit_changes(&changes, place, grouping), cx));
    }

    fn read_changes(&mut self, cx: &mut Context<Self>) {
        if self.original.is_empty() {
            return;
        }
        let repository = self.repository.clone();
        let changes = cx.background_spawn(async move { repository.status(false).await.map(|status| status.changes) });
        cx.spawn(async move |this, cx| {
            let changes = changes.await;
            this.update(cx, |this, cx| {
                let Ok(changes) = changes else { return };
                let changes: Vec<Change> = changes.into_iter().filter(|change| this.original.contains(change)).collect();
                if changes != this.changes {
                    this.changes = changes;
                    this.show_changes(cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// `VcsDataKeys.CHANGES`: the selected changes, or all of them without a selection.
    fn chosen(&self, cx: &App) -> Vec<MachinePathBuf> {
        let tree = self.tree.read(cx);
        let selected = tree.selected_files(cx);
        let files = if selected.is_empty() { tree.all_files() } else { selected };
        files.into_iter().map(|file| file.path.clone()).collect()
    }

    fn menu_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let rollback = MenuItem {
            enabled: !self.changes.is_empty(),
            shortcut: ActionShortcuts::text(ROLLBACK, cx),
            icon: action_icon("AllIcons.Actions.Rollback"),
            ..MenuItem::new(ROLLBACK, rollback_text(cx))
        };
        diff_items(!self.changes.is_empty(), cx).into_iter().chain([MenuEntry::Item(rollback)]).collect()
    }

    fn perform(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            ROLLBACK => self.roll_back(cx),
            _ => self.show_diff(cx),
        }
    }

    fn show_diff(&mut self, cx: &mut Context<Self>) {
        let (files, index) = self.tree.read(cx).selection_or_all(cx);
        let changes = files.into_iter().filter_map(|file| self.changes.iter().find(|change| change.path == file.path));
        let changes: Vec<Change> = changes.cloned().collect();
        let (repository, owner) = (self.repository.clone(), cx.entity_id());
        let head = Box::pin({
            let repository = repository.clone();
            async move { repository.head().await }
        });
        crate::workers::detach(crate::workers::then(head, self, cx, move |this, head, cx| {
            let chain = changes.iter().map(|change| ChangeRequest::local(repository.root(), change, head.as_deref())).collect();
            crate::diff_window::open(chain, index, &this.project_root, owner, cx);
        }));
    }

    /// `RollbackDialogAction`.
    fn roll_back(&mut self, cx: &mut Context<Self>) {
        let files = self.chosen(cx);
        if files.is_empty() {
            return;
        }
        let (view, workbench, repository) = (cx.entity_id(), self.workbench.clone(), self.repository.clone());
        // The dialog's window is being updated.
        cx.defer(move |cx| {
            let Some(window) = DialogWrapper::window_of(view, cx) else { return };
            let shown = window.update(cx, |_, window, cx| {
                workbench.update(cx, |this, cx| this.show_rollback(repository, files, window, cx)).ok();
            });
            if let Err(error) = shown {
                log::error!("cannot show the changes to roll back: {error}");
            }
        });
    }

    fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        let (text, browser) = (self.text.preferred_size(window, cx), browser_size(cx));
        size(text.width.max(browser.width), text.height + TEXT_GAP + browser.height)
    }

    /// Its text wraps in a narrow dialog, which is then at least as high as the text needs (`BasicLabelUI.getMinimumSize`).
    fn minimum_size(&self, window: &Window, cx: &App) -> Rc<PackCheck> {
        self.text_height.set(self.text.preferred_size(window, cx).height);
        let (pane_width, pane_height) = scroll_pane_minimum_size(1., false);
        let (width, height) = (self.text.least_width(window, cx).max(pane_width), self.text_height.clone());
        Rc::new(move |cx| size(width, height.get() + TEXT_GAP + jolt_ui::action_toolbar::height(cx.theme()) + pane_height))
    }
}

/// `RollbackUtil.getRollbackOperationName` with the dots of `RollbackDialogAction`.
fn rollback_text(cx: &App) -> String {
    format!("{}...", message(VCS, "changes.action.rollback.text", &[], cx))
}

impl Render for Question {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut toolbar = ActionToolbar::new("smart-operation-toolbar");
        if !self.original.is_empty() {
            let help = HelpTooltip::new(rollback_text(cx)).shortcut(ActionShortcuts::text(ROLLBACK, cx));
            toolbar = toolbar
                .button(
                    ActionButton::new("smart-operation-diff", "expui/vcs/diff.svg")
                        .action("Diff.ShowDiff", None)
                        .disabled(self.changes.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.show_diff(cx))),
                )
                .button(
                    ActionButton::new("smart-operation-rollback", "expui/vcs/revert.svg")
                        .help(help)
                        .disabled(self.changes.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.roll_back(cx))),
                )
                .separator();
        }
        let (text, height) = (self.text.clone(), self.text_height.clone());
        let browser = browser_panel(toolbar, &self.tree, None, window, cx).into_any_element();
        div()
            .size_full()
            .child(size_aware(move |room, window, cx| {
                let text = text.within(room.width.into());
                let needed = text.preferred_size(window, cx).height;
                if height.replace(needed) != needed {
                    // The dialog's least height goes by it.
                    jolt_ui::refresh_after_draw(window, cx);
                }
                let text = div().flex_none().pb(px(TEXT_GAP)).child(text);
                div().size_full().flex().flex_col().child(text).child(div().flex_1().min_h_0().child(browser))
            }))
            .children(self.menu.render(window))
    }
}

#[cfg(test)]
mod tests {
    use jolt_git::{Checkout, ResetMode};

    use super::*;
    use crate::test_support::{commit, git, on_worker, repository};

    fn stash(name: &str) -> GitLocalChanges {
        GitLocalChanges::Stash { message: update_process::saved_as(name), with_index: false }
    }

    fn text(folder: &tempfile::TempDir) -> String {
        std::fs::read_to_string(folder.path().join("a.txt")).expect("the file")
    }

    #[gpui::test]
    async fn local_changes_come_back_after_a_checkout(cx: &mut gpui::TestAppContext) {
        let (folder, repository) = repository(&[("a.txt", "1\n2\n3\n4\n5\n6\n7\n8\n9\n")]);
        git(MachinePath::new(folder.path()), &["checkout", "-q", "-b", "other"]);
        commit(MachinePath::new(folder.path()), &[("a.txt", "one\n2\n3\n4\n5\n6\n7\n8\n9\n")], "second");
        git(MachinePath::new(folder.path()), &["checkout", "-q", "main"]);
        std::fs::write(folder.path().join("a.txt"), "1\n2\n3\n4\n5\n6\n7\n8\nnine\n").expect("written");
        let target = Checkout::Reference("other".to_owned());
        let refused = repository.checkout(&target, false).expect_err("the change is in the way");
        assert!(matches!(refused, UpdateFailure::LocalChangesOverwritten(blocked) if blocked.files == ["a.txt"]));
        let check_out = GitOperation::CheckOut { target, is_shared: false };
        let done = on_worker(&repository, cx).run_operation(check_out, stash("checkout")).await;
        assert_eq!(done, GitOperationDone { failure: Ok(()), stashed: GitStashedChanges::Restored });
        assert_eq!(repository.current_branch().as_deref(), Some("other"));
        assert_eq!(text(&folder), "one\n2\n3\n4\n5\n6\n7\n8\nnine\n");
        assert_eq!(git(MachinePath::new(folder.path()), &["stash", "list"]), "");
    }

    #[gpui::test]
    async fn changes_that_do_not_fit_any_more_are_told_about(cx: &mut gpui::TestAppContext) {
        let (folder, repository) = repository(&[("a.txt", "1\n")]);
        let first = repository.head().expect("a commit");
        commit(MachinePath::new(folder.path()), &[("a.txt", "2\n")], "second");
        std::fs::write(folder.path().join("a.txt"), "3\n").expect("written");
        assert!(repository.reset_head(ResetMode::Keep, &first).is_err());
        let reset = GitOperation::Reset { mode: ResetMode::Keep, commit: first.clone() };
        let GitOperationDone { failure, stashed } = on_worker(&repository, cx).run_operation(reset, stash("reset")).await;
        assert_eq!((failure, matches!(stashed, GitStashedChanges::NotRestored(_))), (Ok(()), true));
        assert!(update_process::stashed_notice(stashed, "reset", MachinePath::new(repository.root())).is_some());
        assert_eq!(repository.head(), Some(first));
        assert!(text(&folder).contains("<<<<<<<"));
        assert!(!git(MachinePath::new(folder.path()), &["stash", "list"]).is_empty(), "the change is safe");
    }
}
