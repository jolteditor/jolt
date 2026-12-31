// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/RevertCommittedStuffAbstractAction.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/formove/PatchApplier.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/formove/PathsVerifier.kt
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/formove/UndoApplyPatchDialog.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/history/actions/GetVersionAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/GetVersionFromRepositoryActionProvider.java
// - platform/vcs-api/src/com/intellij/openapi/vcs/ui/ReplaceFileConfirmationDialog.java
// - platform/util/ui/src/com/intellij/util/ui/SplitByLetterPolicy.java

//! Reverts or applies a commit's changes of single files, and gets files as a commit has them.

use futures::channel::oneshot;
use gpui::{AsyncWindowContext, SharedString, WeakEntity, size};
use jolt_diff::patch_applier::ApplyStatus;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::form_layout::COMPONENT_GAP;
use jolt_ui::multi_line_label::MultiLineLabel;
use jolt_ui::notification_balloon::{Notification, NotificationType};

use super::*;
use crate::change_diff::ChangeRequest;
use crate::change_patches::{self, Checked, Obstacle};
use crate::changes_tree::{ChangesTree, browser_size, pane_size};
use crate::editor_area::{FilePatch, Patched, SaveReason};
use crate::file_statuses::FileStatuses;
use crate::files;
use crate::git::Repository;
use crate::main_menu::{control_text, message};
use crate::select_files_dialog::{SelectFilesDialog, files_tree};
use crate::stage_tree::Kind;

const VCS: &str = "messages.VcsBundle";
/// CommonBundle `button.overwrite`.
const OVERWRITE: &str = "Overwrite";
/// `ReplaceFileConfirmationDialog.createMessage`'s length of a path.
const SHOWN_PATH: usize = 40;

/// Reads something of the repository that `root` is in.
fn repository_at(root: &MachinePath, cx: &mut App) -> Result<Repository, String> {
    Repository::discover(root, cx).ok_or_else(|| format!("{} is in no Git repository", root.display()))
}

/// `SplitByLetterPolicy.getPresentableName`: `path` in no more than `count` characters, with dots in its middle.
fn split_by_letter(path: &MachinePath, count: usize) -> String {
    let (text, name) = (path.display().to_string(), path.file_name().map_or(0, |name| name.to_string_lossy().chars().count()));
    let letters: Vec<char> = text.chars().collect();
    let last = |count: usize| letters[letters.len() - count..].iter().collect::<String>();
    if count >= letters.len() {
        return text;
    }
    if count <= name {
        return last(count);
    }
    let dots = (count - name).min(3);
    let shown = count - dots;
    let left = (shown - name).div_ceil(2);
    letters[..left].iter().collect::<String>() + &".".repeat(dots) + &last(shown - left)
}

/// What a patch comes to nothing for, in the words of `PathsVerifier`.
fn obstacle_text(obstacle: &Obstacle, root: &MachinePath, cx: &App) -> String {
    let (key, path) = match obstacle {
        // As the patch has it.
        Obstacle::Missing(path) => ("cannot.find.file.to.patch", path.strip_prefix(root).unwrap_or(path)),
        Obstacle::AlreadyThere(path) => ("cannot.apply.file.already.exists", &**path),
        Obstacle::BehindLink(path) => ("patch.apply.symlink.message", &**path),
    };
    message(VCS, key, &[&path.display().to_string()], cx)
}

/// Shows a message with a button to close it, and waits until it is.
async fn tell(
    this: &WeakEntity<Workbench>,
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    icon: AlertIcon,
    cx: &mut AsyncWindowContext,
) {
    let (title, message) = (title.into(), text.into());
    let options = AlertOptions { title, message, options: vec!["OK".into()], default: 0, icon, do_not_ask: None, help: None };
    ask(this, options, cx).await;
}

/// Whether the first answer is chosen.
pub(super) async fn ask(this: &WeakEntity<Workbench>, options: AlertOptions, cx: &mut AsyncWindowContext) -> bool {
    let (answer, answered) = oneshot::channel();
    let done = move |chosen, _: &mut App| _ = answer.send(chosen == Some(0));
    this.update_in(cx, |_, window, cx| AlertDialog::show(options, window, done, cx)).ok();
    answered.await.unwrap_or_default()
}

/// `UndoApplyPatchDialog`'s content: the files that failed.
struct RollbackQuestion {
    prompt: MultiLineLabel,
    tree: Entity<ChangesTree>,
    bottom: MultiLineLabel,
}

impl RollbackQuestion {
    fn preferred_size(&self, window: &Window, cx: &App) -> gpui::Size<f32> {
        let (prompt, bottom, pane) = (self.prompt.preferred_size(window, cx), self.bottom.preferred_size(window, cx), pane_size());
        let width = prompt.width.max(bottom.width).max(pane.width).ceil();
        size(width, prompt.height + bottom.height + pane.height + 6. * COMPONENT_GAP)
    }
}

impl Render for RollbackQuestion {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = || div().flex_none().py(px(COMPONENT_GAP));
        let tree = jolt_ui::scrollbar::pane_border(self.tree.clone(), window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(row().child(self.prompt.clone()))
            .child(div().flex_1().min_h_0().py(px(COMPONENT_GAP)).child(tree))
            .child(row().child(self.bottom.clone()))
    }
}

impl Workbench {
    /// `RevertCommittedStuffAbstractAction.actionPerformed`: takes the changes back (`reverse`), or makes them here too.
    pub(super) fn apply_changes(&mut self, changes: Vec<ChangeRequest>, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = changes.first().map(|change| change.root.clone()) else { return };
        self.editors.update(cx, |editors, cx| editors.save_all(SaveReason::Asked, window, cx));
        let which = if reverse { "0" } else { "1" };
        let title = message(VCS, "changes.progress.title.choice.revert.apply.changes", &[which], cx);
        let failed = ActionTexts::message(VCS, "changes.dialog.message.failed.to.revert.apply.changes", &[which], cx).unwrap_or_default();
        let project = self.root.clone();
        let (repository, worker) = (repository_at(&root, cx), crate::workers::of_project(&self.root, cx));
        let work = async move {
            let repository = repository?;
            let patches = change_patches::of_changes(&repository, changes, reverse, &project).await?;
            let checked = change_patches::check(patches, &[&project, MachinePath::new(repository.root())], &worker).await;
            Ok((checked, repository.root().to_owned()))
        };
        let checked = self.run_in_background(title.clone(), String::new(), work, cx);
        cx.spawn_in(window, async move |this, cx| match checked.await {
            Ok((checked, root)) => _ = apply(&this, checked, &root, cx).await,
            Err(error) => {
                let error: String = error;
                tell(&this, title, format!("{failed}{error}"), AlertIcon::Error, cx).await
            }
        })
        .detach();
    }

    /// `GetVersionAction.doGet`: has each file as a commit has it, of the same path or another; one that has no version there goes.
    /// `finished` comes once that was tried.
    pub(super) fn get_versions(
        &mut self,
        root: MachinePathBuf,
        files: Vec<WantedVersion>,
        title: Option<SharedString>,
        finished: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let there: Vec<MachinePathBuf> = files.iter().map(|file| file.path.clone()).collect();
        let there = files::existing(there, cx);
        let unsaved = self.editors.read(cx).unsaved_paths();
        let is_modified = |path: &&MachinePathBuf| unsaved.contains(path) || FileStatuses::of(path, cx).is_some();
        let modified: Vec<MachinePathBuf> = there.iter().filter(is_modified).cloned().collect();
        let question = (!modified.is_empty()).then(|| {
            let (text, button) = match &modified[..] {
                [path] => {
                    let path = split_by_letter(path, SHOWN_PATH);
                    (message(VCS, "message.text.file.locally.modified", &[&path], cx), "button.text.overwrite.modified.file")
                }
                _ => (message(VCS, "message.text.several.files.locally.modified", &[], cx), "button.text.overwrite.modified.files"),
            };
            let button = ActionTexts::message(VCS, button, &[], cx).unwrap_or_default();
            AlertOptions {
                title: title.unwrap_or_else(|| message(VCS, "acton.name.get.revision", &[], cx).into()),
                message: text.into(),
                options: vec![button.into(), "Cancel".into()],
                default: 0,
                icon: AlertIcon::Warning,
                do_not_ask: None,
                help: None,
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Some(question) = question
                && !ask(&this, question, cx).await
            {
                return;
            }
            // Its handler has told what can't be written.
            if this_can_write(&this, there, cx).await.is_ok() {
                get(&this, root, files, cx).await;
                this.update_in(cx, finished).ok();
            }
        })
        .detach();
    }

    /// `AbstractVcsHelper.selectFilePathsToProcess` of those that a patch makes though they are there: which to overwrite.
    fn ask_to_overwrite(
        &mut self,
        patches: Vec<FilePatch>,
        root: &MachinePath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Vec<FilePatch>> {
        let (answer, answered) = oneshot::channel();
        let title = message(VCS, "patch.apply.overwrite.existing.title", &[], cx);
        if let [patch] = &patches[..] {
            let options = AlertOptions {
                title: title.into(),
                message: message(VCS, "patch.apply.overwrite.existing.file.prompt", &[&patch.path().display().to_string()], cx).into(),
                options: vec![OVERWRITE.into(), "Cancel".into()],
                default: 0,
                icon: AlertIcon::Question,
                do_not_ask: None,
                help: None,
            };
            let done = move |chosen, _: &mut App| _ = answer.send(if chosen == Some(0) { patches } else { Vec::new() });
            AlertDialog::show(options, window, done, cx);
            return answered;
        }
        let prompt = message(VCS, "patch.apply.overwrite.existing.files.prompt", &[], cx);
        let files = patches.iter().map(|patch| relative_to(patch.path(), root)).collect();
        let content = cx.new(|cx| SelectFilesDialog::new(Kind::Paths, files, root, &self.root, cx).prompt(&prompt));
        let (north, browser) = (content.read(cx).north_size(window, cx), browser_size(cx));
        let options = DialogOptions {
            buttons: vec![DialogButton::new("Cancel"), DialogButton::default(OVERWRITE)],
            focus: Some(content.read(cx).tree_focus(cx)),
            ..DialogOptions::new(title, content.clone(), size(browser.width.max(north.width.ceil()), browser.height + north.height))
        };
        let root = root.to_owned();
        let done = move |result, cx: &mut App| {
            let chosen = if result == DialogResult::Button(1) { content.read(cx).chosen() } else { Vec::new() };
            let is_chosen = |patch: &FilePatch| chosen.contains(&relative_to(patch.path(), &root));
            answer.send(patches.into_iter().filter(is_chosen).collect()).ok();
        };
        DialogWrapper::open(options, window, done, cx);
        answered
    }

    /// `PatchApplier.askToRollback`.
    fn ask_to_roll_back(
        &mut self,
        failed: &[MachinePathBuf],
        root: &MachinePath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<bool> {
        let (answer, answered) = oneshot::channel();
        let files: Vec<MachinePathBuf> = failed.iter().map(|path| relative_to(path, root)).collect();
        let label = |text: String| MultiLineLabel::new(&text);
        let content = RollbackQuestion {
            prompt: label(message(VCS, "patch.apply.rollback.prompt", &[&failed.len().to_string()], cx)),
            tree: files_tree(Kind::Paths, files, root, &self.root, None, cx),
            bottom: label(message(VCS, "patch.apply.rollback.prompt.bottom", &[], cx)),
        };
        let content_size = content.preferred_size(window, cx);
        let options = DialogOptions {
            buttons: vec![DialogButton::new("Cancel"), DialogButton::default(control_text(VCS, "patch.apply.rollback.action", &[], cx))],
            ..DialogOptions::new(message(VCS, "patch.apply.partly.failed.title", &[], cx), cx.new(|_| content), content_size)
        };
        DialogWrapper::open(options, window, move |result, _| _ = answer.send(result == DialogResult::Button(1)), cx);
        answered
    }
}

fn relative_to(path: &MachinePath, root: &MachinePath) -> MachinePathBuf {
    path.strip_prefix(root).unwrap_or(path).to_owned()
}

/// Waits until the files can be written, or tells why they can't.
async fn this_can_write(this: &WeakEntity<Workbench>, files: Vec<MachinePathBuf>, cx: &mut AsyncWindowContext) -> Result<(), String> {
    let (answer, answered) = oneshot::channel();
    let then = move |_: &mut Workbench, result, _: &mut Window, _: &mut Context<Workbench>| _ = answer.send(result);
    this.update_in(cx, |this, window, cx| {
        let handler = this.editors.read(cx).read_only_handler(this.editors.downgrade());
        handler.ensure_writable(files, this, then, window, cx);
    })
    .ok();
    answered.await.unwrap_or_else(|_| Err(String::new()))
}

/// `PatchApplier.execute` and `executePatchGroup`.
async fn apply(this: &WeakEntity<Workbench>, mut checked: Checked, root: &MachinePath, cx: &mut AsyncWindowContext) -> Option<()> {
    let title: SharedString = cx.update(|_, cx| message(VCS, "patch.apply.dialog.title", &[], cx)).ok()?.into();
    if !checked.obstacles.is_empty() {
        let texts =
            cx.update(|_, cx| checked.obstacles.iter().map(|obstacle| obstacle_text(obstacle, root, cx)).collect::<Vec<_>>()).ok()?;
        tell(this, title.clone(), texts.join("\n"), AlertIcon::Error, cx).await;
    }
    if !checked.overwriting.is_empty() {
        let overwriting = std::mem::take(&mut checked.overwriting);
        let count = overwriting.len();
        let answer = this.update_in(cx, |this, window, cx| this.ask_to_overwrite(overwriting, root, window, cx)).ok()?;
        let chosen = answer.await.unwrap_or_default();
        checked.skipped += count - chosen.len();
        checked.ready.extend(chosen);
    }
    let status = checked.status();
    let changed = checked.ready.iter().filter_map(|patch| patch.before.clone().or_else(|| patch.after.clone()));
    if let Err(reason) = this_can_write(this, changed.collect(), cx).await {
        tell(this, title, reason, AlertIcon::Error, cx).await;
        return cx.update(|_, cx| notify_rolled_back(this, cx)).ok();
    }
    let name = cx.update(|_, cx| message(VCS, "patch.apply.command", &[], cx)).ok()?;
    let patches = checked.ready;
    let Patched { command, events, status: applied, failed, messages } = patch(this, name, patches, cx).await?;
    if !messages.is_empty() {
        tell(this, title, messages.join("\n"), AlertIcon::Error, cx).await;
    }
    let status = applied.map_or(status, |applied| status.and(applied));
    let failed = [checked.failed, failed].concat();
    if status == ApplyStatus::Failure {
        let answer = this.update_in(cx, |this, window, cx| this.ask_to_roll_back(&failed, root, window, cx)).ok()?;
        if answer.await.unwrap_or_default() {
            return this.update_in(cx, |this, window, cx| this.roll_back_patches(command, window, cx)).ok();
        }
    }
    this.update_in(cx, |this, window, cx| {
        this.tell_git_of_patch(events, window, cx).detach();
        notify_applied(status, &cx.weak_entity(), cx);
    })
    .ok()
}

async fn patch(this: &WeakEntity<Workbench>, name: String, patches: Vec<FilePatch>, cx: &mut AsyncWindowContext) -> Option<Patched> {
    let (done, patched) = futures::channel::oneshot::channel();
    this.update_in(cx, |this, window, cx| {
        this.editors.update(cx, |editors, cx| {
            editors.apply_patches(&name, patches, window, cx, |_, patched, _, _| _ = done.send(patched));
        });
    })
    .ok()?;
    patched.await.ok()
}

/// `GetVersionAction.MyWriteVersionTask`.
async fn get(this: &WeakEntity<Workbench>, root: MachinePathBuf, files: Vec<WantedVersion>, cx: &mut AsyncWindowContext) -> Option<()> {
    let load = this.update(cx, |this, cx| {
        let project = this.root.clone();
        let repository = repository_at(&root, cx);
        let worker = crate::workers::of_project(&project, cx);
        let work = async move { change_patches::of_versions(&repository?, &files, &project, &worker).await };
        this.run_in_background(message(VCS, "show.diff.progress.title", &[], cx), String::new(), work, cx)
    });
    let title = cx.update(|_, cx| message(VCS, "message.title.get.revision.content", &[], cx)).ok()?;
    let patches = match load.ok()?.await {
        Ok(patches) => patches,
        Err(error) => {
            let text = cx.update(|_, cx| message(VCS, "message.text.cannot.load.revision", &[&error], cx)).ok()?;
            tell(this, title, text, AlertIcon::Information, cx).await;
            return None;
        }
    };
    let name = cx.update(|_, cx| message(VCS, "message.title.get.version", &[], cx)).ok()?;
    let Patched { events, messages, .. } = patch(this, name, patches, cx).await?;
    this.update_in(cx, |this, window, cx| this.tell_git_of_patch(events, window, cx)).ok()?.await;
    if !messages.is_empty() {
        let text = cx.update(|_, cx| message(VCS, "message.text.cannot.save.content", &[&messages.join("\n")], cx)).ok()?;
        tell(this, title, text, AlertIcon::Error, cx).await;
    }
    Some(())
}

impl Workbench {
    /// `PatchApplier.rollbackUnderProgressIfNeeded`.
    fn roll_back_patches(&mut self, command: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let rolled_back = |this: &mut Self, result: Result<(), String>, _: &mut Window, cx: &mut Context<Self>| {
            this.refresh_vcs(cx);
            match result {
                Ok(()) => notify_rolled_back(&cx.weak_entity(), cx),
                Err(error) => {
                    // IntelliJ's message sends to its Local History, which there is none of.
                    log::error!("cannot take a patch back: {error}");
                    let title = message(VCS, "patch.apply.rollback.failed.title", &[], cx);
                    notify_important_warning(&cx.weak_entity(), "vcs.patch.apply.rollback.failed", title, error, cx);
                }
            }
        };
        let Some(command) = command else { return rolled_back(self, Ok(()), window, cx) };
        let rolled_back = crate::editor_area::back_in(window, cx, rolled_back);
        self.editors.update(cx, |editors, cx| editors.roll_back_patches(command, window, cx, rolled_back));
    }
}

fn notify_rolled_back(project: &WeakEntity<Workbench>, cx: &mut App) {
    let [title, text] = ["patch.apply.aborted.title", "patch.apply.aborted.message"].map(|key| message(VCS, key, &[], cx));
    notify_important_warning(project, "vcs.patch.apply.aborted", title, text, cx);
}

/// `VcsNotifier.notifyImportantWarning`.
fn notify_important_warning(project: &WeakEntity<Workbench>, display_id: &'static str, title: String, text: String, cx: &mut App) {
    let mut notification = Notification::new("Vcs Important Notifications", title, text, NotificationType::Warning);
    notification.display_id = Some(display_id.into());
    notification.sticky = true;
    notify(project, notification, cx);
}

/// `PatchApplier.showApplyStatus`.
fn notify_applied(status: ApplyStatus, project: &WeakEntity<Workbench>, cx: &mut App) {
    let (display_id, key) = match status {
        ApplyStatus::Success => {
            let text = message(VCS, "patch.apply.success.applied.text", &[], cx);
            return notify_success(project, "vcs.patch.apply.success.applied", "", &text, cx);
        }
        ApplyStatus::AlreadyApplied => ("vcs.patch.already.applied", "patch.apply.already.applied"),
        ApplyStatus::Partial => ("vcs.patch.partially.applied", "patch.apply.partially.applied"),
        ApplyStatus::Skipped | ApplyStatus::Failure | ApplyStatus::Aborted => return,
    };
    let [title, text] = ["patch.apply.notification.title", key].map(|key| message(VCS, key, &[], cx));
    let mut notification = Notification::new(crate::git_operations::VCS_NOTIFICATIONS, title, text, NotificationType::Information);
    notification.display_id = Some(display_id.into());
    notify(project, notification, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_paths_by_letters() {
        let path = MachinePath::new("/one/two/three/four.txt");
        assert_eq!(split_by_letter(path, 23), "/one/two/three/four.txt");
        assert_eq!(split_by_letter(path, 20), "/one/...ree/four.txt");
        assert_eq!(split_by_letter(path, 10), "..four.txt");
        assert_eq!(split_by_letter(path, 5), "r.txt");
    }
}
