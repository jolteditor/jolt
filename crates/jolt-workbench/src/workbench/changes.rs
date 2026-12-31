// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/RollbackAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/diff/ChangesViewShowDiffActionProvider.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ChangesViewPopupJumpToSource.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/ScheduleForAdditionAction.kt
// - platform/platform-impl/src/com/intellij/openapi/fileChooser/actions/VirtualFileDeleteProvider.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/SpecificFilesViewDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/ChangesViewContentManager.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/actions/ShowOnDoubleClickToggleAction.kt
// - plugins/git4idea/backend/src/index/actions/GitToggleStageSettingAction.kt
// - plugins/git4idea/backend/src/index/actions/GitEnableStagingAreaAction.kt

//! What the Commit tool window's trees can have done to their selection, from their popup menus and the keyboard, and the
//! window's options.

use super::*;
use crate::context_menus::ChangesContext;
use crate::main_menu::message;
use crate::stage_tree::{Kind, Operation};
use jolt_settings::{VcsAppOption, vcs_configuration};
use jolt_ui::notification_balloon::NotificationType;
use jolt_ui::popup_menu::{ActionGroups, MenuEntry, MenuIcon};

const VCS: &str = "messages.VcsBundle";
const UI: &str = "messages.UIBundle";

/// The staging tree's selection: its files, with the kind each is listed as, its status and its path from the repository root.
type StageFiles = Vec<(Kind, Option<jolt_git::FileStatus>, MachinePathBuf)>;

const COMPARE_ON_DOUBLE_CLICK: &str = "CommitView.ShowOnDoubleClick.EditorPreview";
const OPEN_ON_DOUBLE_CLICK: &str = "CommitView.ShowOnDoubleClick.Source";
const ENABLE_STAGING: &str = "Git.Stage.Enable";
const DISABLE_STAGING: &str = "Git.Stage.Disable";
const COMMIT_ALL: &str = "Git.Stage.ToggleCommitAll";
const HIDE_ON_COMMIT: &str = "CommitView.CloseWindowedFloatingTwOnCommit";

/// Does what one of [`Workbench::changes_options`] says, if `id` is one's.
pub(super) fn choose_option(id: &str, cx: &mut App) -> bool {
    match id {
        // `ShowOnDoubleClickToggleAction.setSelected`: from a menu, one that is checked stays so.
        COMPARE_ON_DOUBLE_CLICK => VcsAppOption::CompareOnDoubleClick.set(true, cx),
        OPEN_ON_DOUBLE_CLICK => VcsAppOption::CompareOnDoubleClick.set(false, cx),
        // `GitToggleStagingAreaAction.setSelected`: here one that is checked turns to the other.
        ENABLE_STAGING | DISABLE_STAGING => crate::update_process::update_git_options(cx, |git| git.staging_area = !git.staging_area),
        COMMIT_ALL => VcsAppOption::CommitAll.toggle(cx),
        HIDE_ON_COMMIT => VcsAppOption::HideWindowOnCommit.toggle(cx),
        _ => return false,
    }
    true
}

impl Workbench {
    /// The options that a version control tool window's menu begins with (`additionalGearActions`), of the group `group`.
    pub(super) fn changes_options(&self, group: &str, kind: ToolMenu, place: &str, cx: &App) -> Vec<MenuEntry> {
        let staging = crate::VcsSettings::get(cx).staging_area;
        // `CloseWindowedFloatingTwOnCommitAction.update`: the menu's window is the active one.
        let floats = self.tool_windows.iter().any(|tool| tool.id == "Commit" && tool.floating && tool.visible);
        jolt_ui::popup_menu::present(ActionGroups::entries_at(group, place, cx), &|item| {
            let is_on = match item.id.as_ref() {
                COMPARE_ON_DOUBLE_CLICK => VcsAppOption::CompareOnDoubleClick.is_on(cx),
                OPEN_ON_DOUBLE_CLICK => !VcsAppOption::CompareOnDoubleClick.is_on(cx),
                ENABLE_STAGING => staging,
                DISABLE_STAGING => !staging,
                // `GitToggleStageSettingAction.update`: the gear's menu has the data of the staging tree, the header's own don't.
                COMMIT_ALL if staging && kind == ToolMenu::Gear => VcsAppOption::CommitAll.is_on(cx),
                HIDE_ON_COMMIT if floats => VcsAppOption::HideWindowOnCommit.is_on(cx),
                COMMIT_ALL | HIDE_ON_COMMIT => return false,
                _ => {
                    item.set_enabled(item.submenu.is_some());
                    return true;
                }
            };
            item.icon = MenuIcon::toggle(is_on);
            item.set_enabled(true);
            true
        })
    }

    /// `hideWindowedFloatingTwOnCommit`.
    pub(super) fn hide_floating_commit_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(float) = self.floating.get("Commit").copied().filter(|_| VcsAppOption::HideWindowOnCommit.is_on(cx)) else { return };
        // An event of its content may come in the window itself, which can't be updated then.
        let is_active = match window.window_handle() == float.into() {
            true => window.is_window_active(),
            false => float.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false),
        };
        if is_active {
            self.hide_tool_window("Commit", window, cx);
        }
    }

    /// `navigateToSource`: opens what is selected in the tree that the Commit tool window shows.
    pub(super) fn edit_commit_selection(&mut self, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let files = match crate::VcsSettings::get(cx).staging_area {
            true => self.stage_context(&self.commit_view.read(cx).stage_selection(cx), cx).on_disk,
            false => self.commit_view.read(cx).changes_selection(cx).on_disk,
        };
        if focus {
            return self.edit_files(&files, window, cx);
        }
        for file in files.into_iter().filter(|file| crate::files::is_file(file, cx)).collect::<Vec<_>>() {
            self.editors.update(cx, |editors, cx| editors.select_from_tree(file, false, window, cx));
        }
    }

    /// An action from the keyboard on the selection of the tree the Commit tool window shows.
    pub(super) fn perform_on_commit_selection(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if crate::VcsSettings::get(cx).staging_area {
            let files = self.commit_view.read(cx).stage_selection(cx);
            let context = self.stage_context(&files, cx);
            self.perform_on_stage(id, &files, &context, window, cx);
        } else {
            let needs_git = file_actions::needs_git(id);
            let id = id.to_owned();
            let perform = move |this: &mut Self, info: FileInfo, window: &mut Window, cx: &mut Context<Self>| {
                let context = this.changes_context(info, cx);
                this.perform_on_changes(&id, &context, window, cx);
            };
            if !needs_git {
                return perform(self, FileInfo::default(), window, cx);
            }
            let info = FileInfo::read(&self.changes_subject(cx), None, cx);
            cx.spawn_in(window, async move |this, cx| {
                let info = info.await;
                this.update_in(cx, |this, window, cx| perform(this, info, window, cx)).ok();
            })
            .detach();
        }
    }

    /// Whose state in git the selected changes' actions go by: one file's own, that of the project's folder for more.
    fn changes_subject(&self, cx: &App) -> MachinePathBuf {
        let view = self.commit_view.read(cx);
        <[MachinePathBuf; 1]>::try_from(view.changes_selection(cx).files()).map_or_else(|_| view.root().to_path_buf(), |[file]| file)
    }

    /// `info` is about [`Self::changes_subject`].
    fn changes_context(&self, info: FileInfo, cx: &App) -> ChangesContext {
        let selection = self.commit_view.read(cx).changes_selection(cx);
        let files = selection.files();
        let path = self.changes_subject(cx);
        let mut file = FileContext::new(&path, info, self.editors.read(cx).is_annotated(&path, cx));
        if files.len() > 1
            && selection.changes.is_empty()
            && let Some(vcs) = &mut file.vcs
        {
            vcs.tracked = false;
            vcs.untracked = true;
        }
        file.selection = files;
        let lead_annotated = selection.lead.as_ref().is_some_and(|lead| self.editors.read(cx).is_annotated(&lead.path, cx));
        ChangesContext { selection, lead_annotated, file }
    }

    /// The changes tree's popup menu (`ChangesViewPopupMenu`) for its selection.
    pub(super) fn show_changes_menu(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let info = FileInfo::read(&self.changes_subject(cx), None, cx);
        let show = move |this: &mut Self, info: FileInfo, window: &mut Window, cx: &mut Context<Self>| {
            this.show_changes_menu_with(info, position, window, cx);
        };
        jolt_ui::popup_menu::ContextMenu::fill(self, |this| &mut this.context_menu, info, position, show, window, cx);
    }

    fn show_changes_menu_with(&mut self, info: FileInfo, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let context = self.changes_context(info, cx);
        let entries = context_menus::changes_view_menu(&context, cx);
        jolt_ui::popup_menu::ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            entries,
            position,
            move |this, id, window, cx| this.perform_on_changes(&id, &context, window, cx),
            window,
            cx,
        );
    }

    fn perform_on_changes(&mut self, id: &str, context: &ChangesContext, window: &mut Window, cx: &mut Context<Self>) {
        if super::ignoring::is_action(id)
            && let Some(repository) = context.file.vcs.as_ref().and_then(|vcs| vcs.repository(cx))
        {
            let files = if id == "Git.RemoveFromVcs" { &context.selection.on_disk } else { context.selection.to_ignore() };
            if self.perform_ignoring(id, &repository, files, window, cx) {
                return;
            }
        }
        match id {
            "ChangesView.Refresh" => self.commit_view.update(cx, |view, cx| view.refresh(cx)),
            "CopyReferencePopupGroup" => {
                let position = self.commit_view.read(cx).changes_popup_location(cx).unwrap_or_default();
                self.show_copy_reference(&context.file, position, window, cx);
            }
            // The selected changes, or all of them, checked in the Rollback Changes dialog.
            "ChangesView.Revert" => {
                if context.selection.has_changes {
                    self.commit_view.update(cx, |view, cx| view.rollback(cx));
                }
            }
            // `ShowDiffAction` opens the diff preview (`DiffPreview.performDiffAction`),
            // `ShowStandaloneDiffAction` a tab of its own, from the first selected change.
            "Diff.ShowDiff" | "Diff.ShowStandaloneDiff" => {
                let source = if id == "Diff.ShowDiff" { DiffSource::Commit } else { DiffSource::Chain };
                let (chain, index) = self.commit_view.read(cx).diff_chain(cx);
                if !context.file.selection.is_empty() && !chain.is_empty() {
                    self.editors.update(cx, |editors, cx| editors.show_change_diff(chain, index, source, window, cx));
                }
            }
            "EditSource" | "ChangesView.EditSource" => self.edit_files(&context.selection.on_disk, window, cx),
            "$Delete" => self.delete_to_trash(context.selection.on_disk.clone(), window, cx),
            "ChangesView.AddUnversioned" | "Git.Add" => self.add_to_vcs(&context.selection.files(), window, cx),
            context_menus::CREATE_LOCAL_PATCH => {
                self.create_patch_of_local_changes(true, window, cx);
            }
            context_menus::COPY_AS_PATCH => {
                let changes = self.commit_view.read(cx).selected_changes(cx);
                // `extractCommitMessage`: that of the change list, if it is selected.
                let message = context.selection.changelist.then(|| vcs_configuration::change_list_comment(&self.root));
                self.copy_as_patch(changes, message, window, cx);
            }
            "Annotate" => {
                if let Some(lead) = &context.selection.lead {
                    self.annotate(lead.path.clone(), window, cx);
                }
            }
            _ => self.perform_on_file(id, &context.file, window, cx),
        }
    }

    /// Does `work` in the background as a process with a title and a text (`Task.Backgroundable`).
    pub(crate) fn run_in_background<T: Send + 'static>(
        &self,
        title: String,
        text: String,
        work: impl Future<Output = T> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<T> {
        let processes = self.processes.clone();
        let status = crate::background_processes::Status { text: text.into(), ..Default::default() };
        let process = processes.update(cx, |processes, cx| processes.start(title, None, status, cx));
        let task = cx.background_spawn(work);
        cx.spawn(async move |_, cx| {
            let done = task.await;
            processes.update(cx, |processes, cx| processes.finish(process, cx));
            done
        })
    }

    /// `RollbackWorker.doRollback`: the changes rolled back in the background.
    pub(super) fn roll_back(
        &mut self,
        repository: crate::git::Repository,
        changes: Vec<jolt_git::Change>,
        delete_added: bool,
        cx: &mut Context<Self>,
    ) {
        let operation = message(VCS, "changes.action.rollback.text", &[], cx);
        let status = message(VCS, "changes.progress.text.vcs.name.performing.operation.name", &["Git", &operation.to_lowercase()], cx);
        let task = self.run_in_background(operation.clone(), status, async move { repository.rollback(&changes, delete_added).await }, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            cx.update(|cx| {
                // `AbstractVcsHelper.showErrors`, whose tab in the Messages tool window isn't there yet.
                if let Err(error) = result {
                    notify(&this, Notification::new("VCS Messages", operation, error.to_string(), NotificationType::Error), cx);
                }
                this.update(cx, |this, cx| {
                    this.commit_view.update(cx, |view, cx| view.refresh(cx));
                    this.project_view.update(cx, |view, cx| view.refresh(cx));
                })
                .ok();
            });
        })
        .detach();
    }

    /// `ScheduleForAdditionAction.Manager.performUnversionedFilesAddition`: `git add` of the selected files, once all is saved.
    pub(super) fn add_to_vcs(&mut self, files: &[MachinePathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = self.commit_view.read(cx).repository().cloned() else { return };
        let root = repository.root().to_path_buf();
        let paths: Vec<MachinePathBuf> = files.iter().filter_map(|file| Some(file.strip_prefix(&root).ok()?.to_path_buf())).collect();
        if paths.is_empty() {
            return;
        }
        self.editors.update(cx, |editors, cx| editors.save_all(crate::editor_area::SaveReason::Asked, window, cx));
        let title = message(VCS, "progress.title.adding.files.to.vcs", &[], cx);
        let task = self.run_in_background(title, String::new(), async move { repository.add(&paths, false).await }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let added = task.await;
            this.update(cx, |this, cx| {
                if let Err(error) = added {
                    let title = message(VCS, "error.adding.files.notification.title", &[], cx);
                    let text = format!("{}\n{error}", message(VCS, "error.adding.files.prompt", &[], cx));
                    notify(&cx.weak_entity(), Notification::new("VCS Messages", title, text, NotificationType::Error), cx);
                }
                this.commit_view.update(cx, |view, cx| view.refresh(cx));
            })
            .ok();
        })
        .detach();
    }

    /// `AnnotateToggleAction` on a file: its editor opens and toggles the annotation.
    pub(super) fn annotate(&mut self, path: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if crate::files::is_folder(&path, cx) {
            return;
        }
        self.editors.update(cx, |editors, cx| {
            editors.open(path, window, cx);
            editors.toggle_annotation(cx);
        });
    }

    /// `OpenInEditorAction.openEditor`: the files in the editor, the first one last to be selected.
    pub(super) fn edit_files(&mut self, files: &[MachinePathBuf], window: &mut Window, cx: &mut Context<Self>) {
        for file in files.iter().filter(|file| crate::files::is_file(file, cx)).collect::<Vec<_>>() {
            self.editors.update(cx, |editors, cx| editors.open(file.clone(), window, cx));
        }
    }

    /// `VirtualFileDeleteProvider.deleteElement`: asks only for files the trash can't take.
    pub(crate) fn delete_to_trash(&mut self, mut files: Vec<MachinePathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        files.sort();
        if files.is_empty() {
            return;
        }
        let command = message("messages.IdeBundle", "command.deleting.files", &[], cx);
        let has_trash = crate::workers::ask(&self.root, |_| jolt_protocol::CheckTrash { paths: crate::workers::folders(&files) }, cx);
        let asked = crate::workers::then_in(has_trash, self, window, cx, |this, has_trash, window, cx| match has_trash {
            Some(true) => this.delete(&files, Some(command), window, cx),
            _ => this.confirm_deletion(files, command, window, cx),
        });
        crate::workers::detach(asked);
    }

    /// For files that the trash can't take.
    fn confirm_deletion(&mut self, files: Vec<MachinePathBuf>, command: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = files.first() else { return };
        // `createConfirmationMessage`: the changes are files.
        let text = match files.len() {
            1 => {
                let name = first.file_name().unwrap_or_default().to_string_lossy().into_owned();
                message(UI, "are.you.sure.you.want.to.delete.selected.file.confirmation.message", &[&name], cx)
            }
            count => {
                message(UI, "are.you.sure.you.want.to.delete.selected.files.and.files.confirmation.message", &[&count.to_string()], cx)
            }
        };
        let options = jolt_ui::alert_dialog::AlertOptions {
            title: message(UI, "delete.dialog.title", &[], cx).into(),
            message: text.into(),
            options: vec!["Delete".into(), "Cancel".into()],
            default: 0,
            icon: jolt_ui::alert_dialog::AlertIcon::Question,
            do_not_ask: None,
            help: None,
        };
        let (workbench, handle) = (cx.weak_entity(), window.window_handle());
        let answered = move |choice, cx: &mut App| {
            if choice == Some(0) {
                let delete = |window: &mut Window, cx: &mut App| {
                    workbench.update(cx, |this, cx| this.delete(&files, Some(command), window, cx)).ok();
                };
                handle.update(cx, |_, window, cx| delete(window, cx)).ok();
            }
        };
        jolt_ui::alert_dialog::AlertDialog::show(options, window, answered, cx);
    }

    /// The dialog with the files of a kind that are too many for the tree (`SpecificFilesViewDialog`).
    pub(super) fn browse_files(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        use crate::specific_files_dialog::{SpecificFilesDialog, SpecificFilesEvent};
        use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
        let (view, project) = (self.commit_view.read(cx), self.root.clone());
        let (root, files) = (view.absolute_path(MachinePath::new("")), view.other_files(kind));
        let content = cx.new(|cx| SpecificFilesDialog::new(kind, root, project, files, cx));
        // `ChangeListAdapter.changeListUpdateDone`.
        let shown = content.downgrade();
        let updates = cx.observe(&self.commit_view, move |_, view, cx| {
            let files = view.read(cx).other_files(kind);
            shown.update(cx, |dialog, cx| dialog.set_files(files, cx)).ok();
        });
        let (main, workbench) = (window.window_handle(), cx.weak_entity());
        let requests = cx.subscribe(&content, move |_, content, event: &SpecificFilesEvent, cx| {
            let Some(dialog) = DialogWrapper::window_of(content.entity_id(), cx) else { return };
            let workbench = workbench.clone();
            // `window` is the one its questions are over.
            let (window, perform): (_, Box<dyn FnOnce(&mut Self, &mut Window, &mut Context<Self>)>) = match event {
                SpecificFilesEvent::Open(files) => {
                    let files = files.clone();
                    cx.defer(move |cx| {
                        dialog.update(cx, |_, window, cx| DialogWrapper::close_window(DialogResult::Button(0), window, cx)).ok();
                    });
                    (main, Box::new(move |this, window, cx| this.edit_files(&files, window, cx)))
                }
                SpecificFilesEvent::Add(files) => {
                    let files = files.clone();
                    (main, Box::new(move |this, window, cx| this.add_to_vcs(&files, window, cx)))
                }
                SpecificFilesEvent::Delete(files) => {
                    let files = files.clone();
                    (dialog, Box::new(move |this, window, cx| this.delete_to_trash(files, window, cx)))
                }
                SpecificFilesEvent::Ignore(id, files) => {
                    let (id, files) = (id.clone(), files.clone());
                    // Making a file asks first; the others open the file they write.
                    let window = if id == "CreateNewIgnoreFileAction" { dialog } else { main };
                    let perform = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        if let Some(repository) = this.commit_view.read(cx).repository().cloned() {
                            this.perform_ignoring(&id, &repository, &files, window, cx);
                        }
                    };
                    (window, Box::new(perform))
                }
            };
            cx.defer(move |cx| {
                window.update(cx, |_, window, cx| workbench.update(cx, |this, cx| perform(this, window, cx))).ok();
            });
        });
        let options = DialogOptions {
            buttons: vec![DialogButton::default("Close")],
            focus: Some(content.read(cx).tree_focus(cx)),
            place: Some(jolt_settings::window_state::dialog_place(
                &self.root,
                "com.intellij.openapi.vcs.changes.SpecificFilesViewDialog",
                window,
                cx,
            )),
            ..DialogOptions::new(content.read(cx).title(), content, crate::changes_tree::browser_size(cx))
        };
        DialogWrapper::open(options, window, move |_, _| drop((updates, requests)), cx);
    }

    fn stage_context(&self, files: &StageFiles, cx: &App) -> StageContext {
        let has = |kind: Kind| files.iter().any(|(k, ..)| *k == kind);
        let view = self.commit_view.read(cx);
        let has_history = |(kind, status, path): &(Kind, Option<jolt_git::FileStatus>, MachinePathBuf)| {
            *path == files[0].2 && *kind != Kind::Untracked && *status != Some(jolt_git::FileStatus::Added)
        };
        StageContext {
            has_history: !files.is_empty() && files.iter().all(has_history),
            staged: has(Kind::Staged),
            unstaged: has(Kind::Unstaged),
            untracked: has(Kind::Untracked),
            conflicted: has(Kind::Conflicted),
            on_disk: crate::files::existing(files.iter().map(|(.., path)| view.absolute_path(path)).collect(), cx),
            repository: view.repository().cloned(),
        }
    }

    /// The staging area tree's popup menu (`Git.Stage.Tree.Menu`) for its selection.
    pub(super) fn show_stage_menu(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let files = self.commit_view.read(cx).stage_selection(cx);
        if files.is_empty() {
            return;
        }
        let context = self.stage_context(&files, cx);
        let entries = context_menus::stage_menu(&context, cx);
        jolt_ui::popup_menu::ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            entries,
            position,
            move |this, id, window, cx| this.perform_on_stage(&id, &files, &context, window, cx),
            window,
            cx,
        );
    }

    fn perform_on_stage(&mut self, id: &str, files: &StageFiles, context: &StageContext, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(repository) = &context.repository
            && self.perform_ignoring(id, repository, &context.on_disk, window, cx)
        {
            return;
        }
        // `StagingAreaOperation`s on the files of their kinds.
        let paths = |kinds: &[Kind]| -> Vec<MachinePathBuf> {
            files.iter().filter(|(kind, ..)| kinds.contains(kind)).map(|(.., path)| path.clone()).collect()
        };
        match id {
            "Git.Stage.Add" => {
                let paths = paths(&[Kind::Unstaged, Kind::Untracked]);
                self.commit_view.update(cx, |view, cx| view.stage_operation(Operation::Add, paths, cx));
            }
            "Git.Stage.Reset" => {
                let paths = paths(&[Kind::Staged]);
                self.commit_view.update(cx, |view, cx| view.stage_operation(Operation::Reset, paths, cx));
            }
            // `GitRevertOperation` runs without asking.
            "Git.Stage.Revert" => {
                let paths = paths(&[Kind::Unstaged]);
                self.commit_view.update(cx, |view, cx| view.stage_operation(Operation::Revert, paths, cx));
            }
            "EditSource" => self.edit_files(&context.on_disk, window, cx),
            context_menus::CREATE_PATCH | context_menus::COPY_AS_PATCH => {
                let files: Vec<_> = files.iter().map(|(kind, _, path)| (*kind, path.clone())).collect();
                let changes = self.commit_view.read(cx).stage_changes(&files);
                if id == context_menus::CREATE_PATCH {
                    self.create_patch(changes, None, window, cx);
                } else {
                    self.copy_as_patch(changes, None, window, cx);
                }
            }
            "Vcs.ShowTabbedFileHistory" => {
                if let Some((.., path)) = files.first() {
                    let path = self.commit_view.read(cx).absolute_path(path);
                    self.show_file_history(&path, None, None, window, cx);
                }
            }
            "$Delete" => self.delete_to_trash(context.on_disk.clone(), window, cx),
            // `GitStageShowDiffAction`: the first selected file's two-sided comparison, in
            // the staging area's diff preview (`GitStageEditorDiffPreview`) or a tab of its own.
            "Diff.ShowDiff" | "Diff.ShowStandaloneDiff" => {
                let source = if id == "Diff.ShowDiff" { DiffSource::Commit } else { DiffSource::Chain };
                let view = self.commit_view.read(cx);
                let chain: Vec<_> = files.iter().filter_map(|(kind, _, path)| view.stage_request(*kind, path)).collect();
                if !chain.is_empty() {
                    self.editors.update(cx, |editors, cx| editors.show_change_diff(chain, 0, source, window, cx));
                }
            }
            _ => log::info!("action {id} is not ported yet"),
        }
    }
}
