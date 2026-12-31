// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/CreatePatchFromChangesAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/patch/CreatePatchCommitExecutor.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/SessionDialog.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/util/VcsLogUtil.java

//! "Create Patch…" and "Copy as Patch to Clipboard".

use gpui::{AppContext as _, Context, SharedString, Window};
use jolt_settings::vcs_configuration;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::notification_balloon::{Notification, NotificationType};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::{Workbench, notify, notify_success};
use crate::change_diff::ChangeRequest;
use crate::context_menus;
use crate::create_patch::{self, LocalTexts, PatchSettings, PatchTarget};
use crate::editor_area::{Kinds, PartialTexts};
use crate::log_changes::{self, CommitChanges, LogChange};
use crate::main_menu::message;

const VCS: &str = "messages.VcsBundle";

/// What to make a patch of, and what it says of them.
struct Request {
    changes: Vec<ChangeRequest>,
    message: Option<String>,
}

impl Workbench {
    /// The changes of the log's commits, the newest one first, with their subjects as the message (`PRESET_COMMIT_MESSAGE`).
    pub(super) fn create_patch_of_commits(&mut self, commits: Vec<jolt_git::Commit>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = crate::git::Repository::discover(&self.root, cx) else { return };
        let message = commits.iter().map(|commit| commit.subject.as_str()).collect::<Vec<_>>().join("\n");
        let changes = cx.background_spawn(async move {
            // `VcsLogUtil.collectChanges`.
            let mut changes: Vec<Vec<LogChange>> = Vec::new();
            for commit in &commits {
                changes.push(CommitChanges::read(&repository, &commit.hash, &commit.parents).await?.own);
            }
            let changes = log_changes::collect_changes(&changes);
            Ok(changes.iter().map(|change| ChangeRequest::revisions(repository.root(), change)).collect::<Vec<_>>())
        });
        cx.spawn_in(window, async move |this, cx| {
            let changes: jolt_git::Result<_> = changes.await;
            this.update_in(cx, |this, window, cx| match changes {
                Ok(changes) => this.create_patch(changes, Some(message), window, cx),
                Err(error) => log::error!("cannot read the commits' changes: {error}"),
            })
            .ok();
        })
        .detach();
    }

    /// `CreatePatchAction`: a patch of the selected changes, or of all. IntelliJ shows its commit dialog first, where the changes
    /// can be chosen.
    pub(super) fn create_patch_of_local_changes(&mut self, takes_selected: bool, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.commit_view.read(cx);
        let selected = if takes_selected { view.selected_changes(cx) } else { Vec::new() };
        let changes = if selected.is_empty() { view.all_changes() } else { selected };
        if !changes.is_empty() {
            let message = view.message().read(cx).text();
            self.create_patch(changes, Some(message), window, cx);
        }
    }

    /// `createWithDialog`: asks where the patch goes, then writes it.
    pub(super) fn create_patch(
        &mut self,
        changes: Vec<ChangeRequest>,
        message: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (reader, folder) = (crate::project_files::Reader::new(&self.root, cx), create_patch::patch_folder(&self.root));
        let taken = async move { reader.read(&folder).await };
        crate::workers::detach(crate::workers::then_in(taken, self, window, cx, move |this, taken, window, cx| {
            this.ask_about_patch(changes, message, &taken, window, cx);
        }));
    }

    fn ask_about_patch(
        &mut self,
        changes: Vec<ChangeRequest>,
        message: Option<String>,
        taken: &[crate::project_files::Entry],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let content = cx.new(|cx| PatchSettings::new(&self.root, &changes, message.as_deref().unwrap_or_default(), taken, cx));
        let (content_size, minimum) =
            content.update(cx, |content, cx| (content.preferred_size(window, cx), content.minimum_size(window, cx)));
        let (enabled, result) = (content.downgrade(), content.clone());
        let options = DialogOptions {
            content_min_size: Some(minimum),
            buttons: vec![
                DialogButton::new("Cancel"),
                DialogButton::default("OK").enabled_when(move |cx| enabled.upgrade().is_some_and(|content| content.read(cx).is_valid())),
            ],
            help: Some("reference.dialogs.PatchFileSettings"),
            focus: Some(content.read(cx).focus()),
            ..DialogOptions::new(self::message(VCS, "create.patch.settings.dialog.title", &[], cx), content, content_size)
        };
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let closed = move |closed, cx: &mut gpui::App| {
            if closed != DialogResult::Button(1) {
                return;
            }
            let target = result.read(cx).target(cx);
            let request = Request { changes, message };
            handle.update(cx, |_, window, cx| this.update(cx, |this, cx| this.check_patch_file(request, target, window, cx))).ok();
        };
        DialogWrapper::open(options, window, closed, cx);
    }

    /// `checkIsFileValid`: asks before a file is written over.
    fn check_patch_file(&mut self, request: Request, target: PatchTarget, window: &mut Window, cx: &mut Context<Self>) {
        create_patch::remember_to_clipboard(&self.root, target.file.is_none());
        let Some(file) = target.file.clone() else { return self.make_patch(request, target, window, cx) };
        let kinds = Kinds::read(&self.root, vec![file.clone()], cx);
        crate::workers::detach(crate::workers::then_in(kinds, self, window, cx, move |this, kinds, window, cx| {
            if kinds.exists(&file) {
                this.ask_about_patch_file(file, request, target, window, cx);
            } else {
                this.make_patch(request, target, window, cx);
            }
        }));
    }

    fn ask_about_patch_file(
        &mut self,
        file: MachinePathBuf,
        request: Request,
        target: PatchTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = file.parent().unwrap_or(MachinePath::new("")).display().to_string();
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let options = AlertOptions {
            title: message(VCS, "patch.creation.save.patch.file.title", &[], cx).into(),
            message: message(VCS, "patch.apply.already.exists.overwrite.prompt", &[&name, &folder], cx).into(),
            // CommonBundle `button.overwrite` and `button.cancel`.
            options: vec!["Overwrite".into(), "Cancel".into()],
            default: 0,
            icon: AlertIcon::Warning,
            do_not_ask: None,
            help: None,
        };
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let answered = move |chosen, cx: &mut gpui::App| {
            if chosen == Some(0) {
                handle.update(cx, |_, window, cx| this.update(cx, |this, cx| this.make_patch(request, target, window, cx))).ok();
            }
        };
        AlertDialog::show(options, window, answered, cx);
    }

    /// `CommitSession.execute`: writes the patch, with what is included in the commit of the files that it takes a part of.
    fn make_patch(&mut self, request: Request, target: PatchTarget, window: &mut Window, cx: &mut Context<Self>) {
        let paths = request.changes.iter().filter_map(ChangeRequest::local_path).map(Into::into).collect();
        let partial = self.editors.update(cx, |editors, cx| editors.read_partial(paths, cx));
        crate::workers::detach(crate::workers::then_in(partial, self, window, cx, move |this, partial, window, cx| {
            let texts = this.local_texts(&request.changes, Some(&partial), cx);
            this.make_patch_with(request, texts, target, window, cx);
        }));
    }

    fn make_patch_with(&mut self, request: Request, texts: LocalTexts, target: PatchTarget, window: &mut Window, cx: &mut Context<Self>) {
        let (project, file) = (self.root.clone(), target.file.clone());
        self.write_patch(
            request,
            texts,
            target,
            move |this, result, window, cx| match (result, file) {
                (Ok(()), None) => notify_patch_copied(&cx.weak_entity(), cx),
                (Ok(()), Some(file)) => this.show_created_patch(&project, file, window, cx),
                (Err(error), _) => {
                    let options = AlertOptions {
                        // CommonBundle `title.error`.
                        title: "Error".into(),
                        message: message(VCS, "create.patch.error.title", &[&error], cx).into(),
                        options: vec!["OK".into()],
                        default: 0,
                        icon: AlertIcon::Error,
                        do_not_ask: None,
                        help: None,
                    };
                    AlertDialog::show(options, window, |_, _| {}, cx);
                }
            },
            window,
            cx,
        );
    }

    /// `createIntoClipboard`: the whole changes, whatever the commit takes of them.
    pub(super) fn copy_as_patch(
        &mut self,
        changes: Vec<ChangeRequest>,
        message: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if changes.is_empty() {
            return;
        }
        let texts = self.local_texts(&changes, None, cx);
        let base = create_patch::base_folder(&self.root, &changes);
        let target = PatchTarget { file: None, base, reverse: false, charset: jolt_editor::charset::Charset::UTF_8 };
        let copied = |_: &mut Self, result: Result<(), String>, _: &mut Window, cx: &mut Context<Self>| match result {
            Ok(()) => notify_patch_copied(&cx.weak_entity(), cx),
            Err(error) => {
                let title = self::message(VCS, "patch.creation.failed", &[], cx);
                let error = jolt_ui::notification_balloon::escape_html(&error);
                let mut notification = Notification::new(crate::git_operations::VCS_NOTIFICATIONS, title, error, NotificationType::Error);
                notification.display_id = Some("vcs.patch.creation.failed".into());
                notify(&cx.weak_entity(), notification, cx);
            }
        };
        self.write_patch(Request { changes, message }, texts, target, copied, window, cx);
    }

    /// The texts of the changed files' documents, and, for a patch of what is included, what the commit takes of them.
    fn local_texts(&mut self, changes: &[ChangeRequest], partial: Option<&PartialTexts>, cx: &mut Context<Self>) -> LocalTexts {
        let mut texts = LocalTexts::default();
        let paths: Vec<MachinePathBuf> = changes.iter().filter_map(ChangeRequest::local_path).map(Into::into).collect();
        self.editors.update(cx, |editors, cx| {
            for path in paths {
                if let Some(editor) = editors.cached_editor(&path) {
                    texts.open.insert(path.clone(), editor.read(cx).text());
                }
                if let Some((text, _)) = partial.and_then(|partial| editors.partial_content(&path, partial, cx)) {
                    texts.partial.insert(path, text.to_string());
                }
            }
        });
        texts
    }

    /// Makes the patch while the window waits, and writes it to its file or the clipboard.
    fn write_patch(
        &mut self,
        request: Request,
        texts: LocalTexts,
        target: PatchTarget,
        done: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Request { changes, message } = request;
        let root = changes.first().map_or_else(|| self.root.clone(), |change| change.root.clone());
        let project = self.root.clone();
        let to_file = target.file.is_some();
        let work = async move |progress: super::modal_progress::ModalProgress, cx: &mut gpui::AsyncWindowContext| {
            let PatchTarget { file, base, reverse, charset } = target;
            let repository = cx.update(|_, cx| crate::git::Repository::discover(&root, cx)).ok().flatten();
            let built = cx.background_spawn(async move {
                let repository = repository.ok_or_else(|| "Not a Git repository".to_owned())?;
                let patches = create_patch::build(&repository, &changes, &texts, &base, reverse).await?;
                Ok::<_, String>(jolt_diff::patch::write(&patches, message.as_deref()))
            });
            let text = match progress.unless_cancelled(built).await? {
                Ok(text) => text,
                Err(error) => return Some(Err(error)),
            };
            let Some(file) = file else { return Some(Ok(Some(text))) };
            let folder = file.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(&project);
            create_patch::remember_patch_folder(&project, folder);
            let (path, content) = (crate::workers::folder(&project.join(&file)), charset.encode(&text).0);
            let written = cx.update(|_, cx| {
                crate::workers::change(&project, |_| jolt_protocol::OverwriteFile { path, content }, &jolt_git::Progress::default(), cx)
            });
            let written = written.ok()?.await.and_then(|written| written);
            Some(written.map(|()| None).map_err(|error| error.to_string()))
        };
        let finished =
            move |this: &mut Self, result: Option<Result<Option<String>, String>>, window: &mut Window, cx: &mut Context<Self>| {
                // Nothing is told of what was cancelled.
                let Some(result) = result else { return };
                let result = result.map(|copied| copied.into_iter().for_each(|text| jolt_ui::clipboard::write(text, cx)));
                if to_file {
                    this.commit_view.update(cx, |view, cx| view.refresh(cx));
                    this.project_view.update(cx, |view, cx| view.refresh(cx));
                }
                done(this, result, window, cx);
            };
        self.run_modally(message_text("create.patch.commit.action.progress", cx), work, finished, window, cx);
    }

    /// Shows the file in the system's file manager, or asks whether to, as the settings say (`SHOW_PATCH_IN_EXPLORER`).
    fn show_created_patch(&mut self, project: &MachinePath, file: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match vcs_configuration::shows_created_patch(project) {
            Some(true) => return context_menus::reveal(&file, cx),
            Some(false) => return,
            None => {}
        }
        let options = AlertOptions {
            title: message_text("create.patch.commit.action.title", cx),
            message: message(VCS, "create.patch.success.confirmation", &[&file.display().to_string()], cx).into(),
            // IdeBundle `action.close`.
            options: vec![context_menus::reveal_text().into(), "_Close".into()],
            default: 0,
            icon: AlertIcon::Information,
            // IdeCoreBundle `dialog.options.do.not.ask`.
            do_not_ask: Some("Don't ask again".into()),
            help: None,
        };
        let project = project.to_path_buf();
        let answered = move |chosen, do_not_ask, cx: &mut gpui::App| {
            let shows = chosen == Some(0);
            if do_not_ask {
                vcs_configuration::set_shows_created_patch(&project, Some(shows));
            }
            if shows {
                context_menus::reveal(&file, cx);
            }
        };
        AlertDialog::show_checked(options, window, answered, cx);
    }
}

fn message_text(key: &str, cx: &gpui::App) -> SharedString {
    message(VCS, key, &[], cx).into()
}

fn notify_patch_copied(project: &gpui::WeakEntity<Workbench>, cx: &mut gpui::App) {
    notify_success(project, "vcs.patch.copied.to.clipboard", "", &message(VCS, "patch.copied.to.clipboard", &[], cx), cx);
}
