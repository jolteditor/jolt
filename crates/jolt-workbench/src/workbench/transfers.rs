// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/CopyPasteDelegator.java
// - platform/lang-impl/src/com/intellij/ide/PsiCopyPasteManager.java
// - platform/lang-impl/src/com/intellij/refactoring/SkipOverwriteChoice.java
// - platform/lang-impl/src/com/intellij/refactoring/copy/CopyFilesOrDirectoriesHandler.java
// - platform/lang-impl/src/com/intellij/refactoring/modplan/copy/ModPlanCopyRefactoring.kt
// - platform/lang-impl/src/com/intellij/refactoring/modplan/copy/impl/ModPlanCopyFlow.kt
// - platform/lang-impl/src/com/intellij/refactoring/move/moveFilesOrDirectories/MoveFilesOrDirectoriesHandler.java
// - platform/lang-impl/src/com/intellij/refactoring/move/moveFilesOrDirectories/MoveFilesOrDirectoriesProcessor.java
// - platform/lang-impl/src/com/intellij/refactoring/move/moveFilesOrDirectories/MoveFilesOrDirectoriesUtil.java
// - platform/diff-impl/src/com/intellij/diff/actions/CompareFilesAction.java
// - platform/diff-impl/src/com/intellij/openapi/diff/impl/dir/DirDiffTableModel.java

//! Copying and moving files and folders: through their dialogs, and by the clipboard. Also comparing them.

use super::*;
use crate::editor_area::{Done, FileStep, Kinds, back_in};
use crate::files;
use crate::transfer_dialogs::{COPY_RECENT, CopyDialog, ExistingFiles, MOVE_RECENT, MoveDialog};
use crate::workers;
use futures::FutureExt as _;
use gpui::ClipboardItem;
use jolt_git::Progress;
use jolt_protocol::{CompareFolders, CopyFiles, FilesCopied, FilesToCopy, FolderDifference, FolderSide, PlanFileCopy};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, DoNotAsk};
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::ContextMenu;
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

/// RefactoringBundle `copy.files.copy.title`, `move.title` and `error.title`.
const COPY: &str = "Copy";
const MOVE: &str = "Move";
const ERROR: &str = "Error";
const CANNOT_CREATE_DIRECTORY: &str = "Cannot create directory";
/// RefactoringBundle `move.target.is.current.directory`.
const ALREADY_THERE: &str = "Already in this directory. Choose another one.";
/// RefactoringBundle `open.copy.in.editor`, and whether the dialogs have it checked.
const OPEN_IN_EDITOR: &str = "\u{1B}Open in editor";
const OPEN_COPIED: &str = "Copy.OpenInEditor";
const OPEN_MOVED: &str = "MoveFile.OpenInEditor";
/// `RefactoringSettings.MOVE_SEARCH_FOR_REFERENCES_FOR_FILE`.
const SEARCH_FOR_REFERENCES: &str = "MOVE_SEARCH_FOR_REFERENCES_FOR_FILE";

/// `SkipOverwriteChoice`: what to do with a file in the way of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SkipOverwrite {
    Overwrite,
    Skip,
    OverwriteAll,
    SkipAll,
}

impl SkipOverwrite {
    const ALL: [Self; 4] = [Self::Overwrite, Self::Skip, Self::OverwriteAll, Self::SkipAll];

    /// `askUser`; `answered` gets the answer. Several files have ones for all of them.
    pub fn ask(
        directory: &MachinePath,
        name: &str,
        title: &str,
        several: bool,
        window: &Window,
        cx: &mut App,
        answered: impl FnOnce(Self, &mut App) + 'static,
    ) {
        let texts = ["Overwrite", "Skip", "Overwrite for all", "Skip for all"];
        let options = AlertOptions {
            title: title.to_owned().into(),
            message: format!("File '{name}' already exists in directory '{}'", directory.display()).into(),
            options: texts.into_iter().take(if several { 4 } else { 2 }).map(Into::into).collect(),
            default: 0,
            icon: AlertIcon::Question,
            help: None,
            do_not_ask: None,
        };
        // Cancelled is skipped.
        AlertDialog::show(options, window, move |choice, cx| answered(choice.map_or(Self::Skip, |choice| Self::ALL[choice]), cx), cx);
    }
}

/// `Messages.showErrorDialog`.
fn show_error(message: impl Into<SharedString>, window: &Window, cx: &mut App) {
    let options = AlertOptions {
        title: ERROR.into(),
        message: message.into(),
        options: vec!["OK".into()],
        default: 0,
        icon: AlertIcon::Error,
        help: None,
        do_not_ask: None,
    };
    AlertDialog::show(options, window, |_, _| {}, cx);
}

/// `ModPlanDialogFlowUi.showError`.
fn refuse_copy(error: &str, window: &mut Window, cx: &mut App) {
    // `RefactoringBundle.getCannotRefactorMessage`.
    crate::dialogs::show_refactoring_error(COPY, format!("Cannot perform refactoring.\n{error}"), "refactoring.copyClass", window, cx);
}

/// `PsiTreeUtil.filterAncestors`: without what is inside another one.
fn without_nested(paths: &[MachinePathBuf]) -> Vec<MachinePathBuf> {
    let is_nested = |path: &&MachinePathBuf| paths.iter().any(|other| other != *path && path.starts_with(other));
    paths.iter().filter(|path| !is_nested(path)).cloned().collect()
}

/// Whether the files and folders can be copied together (`CopyFilesOrDirectoriesHandler.canCopy`): no two of a name, none in
/// another.
pub(crate) fn can_copy(paths: &[MachinePathBuf]) -> bool {
    let mut names = HashSet::new();
    !paths.is_empty() && paths.iter().all(|path| names.insert(path.file_name())) && without_nested(paths).len() == paths.len()
}

/// The folder that a drop on a row goes to: itself, or the one the file is in.
fn drop_folder(target: &MachinePath, cx: &App) -> Option<MachinePathBuf> {
    let folder = if files::is_folder(target, cx) { Some(target) } else { target.parent() };
    folder.filter(|folder| !folder.as_os_str().is_empty()).map(MachinePath::to_owned)
}

/// Whether they can be moved together (`MoveFilesOrDirectoriesHandler.canMove`): no two files of a name.
pub(crate) fn can_move(paths: &[MachinePathBuf], is_folder: impl Fn(&MachinePath) -> bool) -> bool {
    let mut names = HashSet::new();
    !paths.is_empty() && paths.iter().all(|path| is_folder(path) || names.insert(path.file_name()))
}

/// The text of the action that copies or moves so many files and folders (`getActionName`).
pub(crate) fn action_text(id: &str, files: usize, folders: usize) -> String {
    let action = if id == "Move" { MOVE } else { COPY };
    let what = match (files, folders) {
        (1, 0) => "File",
        (_, 0) => "Files",
        (0, 1) => "Directory",
        (0, _) => "Directories",
        _ => "Files and Directories",
    };
    format!("{action} {what}\u{2026}")
}

/// `CopyFilesOrDirectoriesHandler.getCommonParentDirectory`: the outermost of the folders they are in.
fn common_parent(paths: &[MachinePathBuf]) -> Option<MachinePathBuf> {
    let parents = paths.iter().filter_map(|path| path.parent());
    parents.reduce(|common, parent| if common.starts_with(parent) { parent } else { common }).map(MachinePath::to_owned)
}

/// `MoveFilesOrDirectoriesUtil.getInitialTargetDirectory` without a target: the folder all of them are in, else the first
/// one, or the folder of that file.
fn initial_target(paths: &[MachinePathBuf], is_folder: impl Fn(&MachinePath) -> bool) -> Option<MachinePathBuf> {
    let first = paths.first()?;
    let parent = first.parent().map(MachinePath::to_owned);
    if is_folder(first) && paths.iter().any(|path| path.parent() != parent.as_deref()) { Some(first.clone()) } else { parent }
}

/// `MoveFilesOrDirectoriesUtil.checkIfMoveIntoSelf`.
fn check_not_into_itself(paths: &[MachinePathBuf], target: &MachinePath, kinds: &Kinds) -> Result<(), String> {
    match paths.iter().find(|path| kinds.is_folder(path) && target.starts_with(path)) {
        Some(path) if path == target => Err("Cannot place directory into itself.".into()),
        Some(_) => Err("Cannot place directory into its subdirectory.".into()),
        None => Ok(()),
    }
}

/// The path that a text names on the machine of the project, without what makes no difference.
fn path_named(text: &str, root: &MachinePath) -> MachinePathBuf {
    root.on_same_machine(text).tidy()
}

/// Whether a path is a folder or one can be made there (`DirectoryUtil.mkdirs`): something above it is a folder. `kinds` has all
/// those.
fn can_be_folder(path: &MachinePath, kinds: &Kinds) -> bool {
    path.is_absolute() && path.ancestors().find(|folder| kinds.exists(folder)).is_some_and(|folder| kinds.is_folder(folder))
}

/// Files copied or cut in the Project view (`PsiCopyPasteManager.MyData`), as long as the clipboard has them.
pub(super) struct FileClipboard {
    pub paths: Vec<MachinePathBuf>,
    pub cut: bool,
}

/// A file or folder to rename or move, over a file in the way if so.
pub(super) struct Relocation {
    pub old: MachinePathBuf,
    pub new: MachinePathBuf,
    pub overwrite: bool,
}

/// A move that the dialog asks for.
struct Move {
    paths: Vec<MachinePathBuf>,
    target: MachinePathBuf,
    references: bool,
    open: Rc<Cell<bool>>,
    cut: bool,
    /// What the dialog shows is wrong.
    error: Rc<std::cell::RefCell<Option<SharedString>>>,
}

impl Workbench {
    /// Copies files and folders (`CopyHandler.doCopy`): asks where to, and for the new name of a single one.
    pub(super) fn copy_files(
        &mut self,
        paths: Vec<MachinePathBuf>,
        target: Option<MachinePathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !can_copy(&paths) {
            return;
        }
        let target = target.or_else(|| common_parent(&paths));
        let content = cx.new(|cx| CopyDialog::new(&self.root, &paths, target.as_deref(), window, cx));
        let (preferred, minimum, focus) =
            content.update(cx, |dialog, cx| (dialog.preferred_size(window, cx), dialog.minimum_size(window, cx), dialog.focus(cx)));
        // `isOpenInEditorEnabledByDefault`: for a single file.
        let is_file = matches!(paths.as_slice(), [path] if !files::is_folder(path, cx));
        let open = Rc::new(Cell::new(jolt_settings::AppProperties::get(OPEN_COPIED).and_then(|value| value.as_bool()).unwrap_or(is_file)));
        let has_texts = paths.iter().any(|path| files::is_folder(path, cx) || !crate::file_type::of_file(path).is_binary());
        let (valid, asked) = (content.downgrade(), content.clone());
        let (workbench, owner, root, sources) = (cx.weak_entity(), window.window_handle(), self.root.clone(), paths.clone());
        let options = DialogOptions {
            buttons: vec![
                DialogButton::new("Cancel"),
                DialogButton::default("OK").enabled_when(move |cx| valid.upgrade().is_some_and(|dialog| dialog.read(cx).is_valid(cx))),
            ],
            help: Some("refactoring.copyClass"),
            content_min_size: Some(minimum),
            do_not_ask: has_texts.then(|| DoNotAsk { text: OPEN_IN_EDITOR.into(), checked: open.clone() }),
            focus: Some(focus),
            // `doAction`.
            before_close: Some(Rc::new(move |closed, window, cx| {
                if closed != DialogResult::Button(1) {
                    return true;
                }
                let dialog = asked.read(cx);
                let (directory, name) = (dialog.directory(cx), dialog.name(cx));
                jolt_settings::recents::register(&root, COPY_RECENT, &directory);
                if has_texts {
                    jolt_settings::AppProperties::set(OPEN_COPIED, open.get().into());
                }
                let (dialog, paths, opens) = (window.window_handle(), sources.clone(), has_texts && open.get());
                // It is closed once the copy goes ahead.
                let started = owner.update(cx, |_, window, cx| {
                    workbench.update(cx, |this, cx| this.start_copy(paths, name, &directory, opens, dialog, window, cx)).is_ok()
                });
                !started.unwrap_or_default()
            })),
            ..DialogOptions::new(COPY, content, preferred)
        };
        DialogWrapper::open(options, window, |_, _| {}, cx);
    }

    /// Checks where a copy is to go, closes the dialog and copies.
    #[allow(clippy::too_many_arguments)]
    fn start_copy(
        &mut self,
        paths: Vec<MachinePathBuf>,
        name: Option<String>,
        directory: &str,
        open: bool,
        dialog: gpui::AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = path_named(directory, &self.root);
        let asked = target.ancestors().map(MachinePath::to_owned).chain(paths.iter().cloned()).collect();
        let kinds = Kinds::read(&self.root, asked, cx);
        let waiting = workers::then_in(kinds, self, window, cx, move |this, kinds, window, cx| {
            let checked = match can_be_folder(&target, &kinds) {
                true => check_not_into_itself(&paths, &target, &kinds),
                false => Err(CANNOT_CREATE_DIRECTORY.to_owned()),
            };
            let is_ready = checked.is_ok();
            // The dialog may be what asks.
            cx.defer(move |cx| {
                let answered = |_, window: &mut Window, cx: &mut App| match checked {
                    Ok(()) => window.remove_window(),
                    Err(error) => show_error(error, window, cx),
                };
                dialog.update(cx, answered).ok();
            });
            if is_ready {
                this.copy_into(paths, name, target, open, window, cx);
            }
        });
        workers::detach(waiting);
    }

    /// `ModPlanCopyFlow`: finds what there is to copy, asks which files in the way to overwrite, then copies.
    fn copy_into(
        &mut self,
        paths: Vec<MachinePathBuf>,
        name: Option<String>,
        target: MachinePathBuf,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.once_all_saved(window, cx, move |this, window, cx| this.copy_saved_into(paths, name, target, open, window, cx));
    }

    /// Goes on once all files are saved, not if one can't be.
    fn once_all_saved(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let saved = back_in(window, cx, |this: &mut Self, is_saved: bool, window, cx| {
            if is_saved {
                then(this, window, cx);
            }
        });
        self.editors.update(cx, |editors, cx| editors.save_all_then(crate::editor_area::SaveReason::Asked, window, cx, saved));
    }

    fn copy_saved_into(
        &mut self,
        paths: Vec<MachinePathBuf>,
        name: Option<String>,
        target: MachinePathBuf,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = without_nested(&paths);
        let files =
            FilesToCopy { name: name.filter(|_| paths.len() == 1), paths: workers::folders(&paths), target: workers::folder(&target) };
        let plan = workers::ask(&self.root, |_| PlanFileCopy { files: files.clone() }, cx);
        let plan = self.language_servers.update(cx, |servers, cx| servers.wait_for(COPY, plan, cx));
        cx.spawn_in(window, async move |this, cx| {
            let existing = match plan.await.flatten() {
                Some(Ok(existing)) => existing,
                Some(Err(error)) => return drop(cx.update(|window, cx| refuse_copy(&error.0, window, cx))),
                None => return,
            };
            let mut overwritten = Vec::new();
            if !existing.is_empty() {
                let existing = existing.iter().map(|path| target.machine().path(path)).collect();
                let (answer, answered) = futures::channel::oneshot::channel();
                if cx.update(|window, cx| ExistingFiles::ask(COPY, existing, answer, window, cx)).is_err() {
                    return;
                }
                let Ok(chosen) = answered.await else { return };
                overwritten = workers::folders(&chosen);
            }
            let progress = Progress::default();
            let copied = this.update(cx, |this, cx| {
                let copied = workers::change(&this.root, |_| CopyFiles { files, overwritten }, &progress, cx).shared();
                (copied.clone(), this.language_servers.update(cx, |servers, cx| servers.wait_for(COPY, copied, cx)))
            });
            let Ok((copied, waiting)) = copied else { return };
            let is_cancelled = waiting.await.is_none();
            if is_cancelled {
                progress.cancel();
            }
            let copied = copied.await.unwrap_or_else(|error| FilesCopied { error: Some(error.0), ..Default::default() });
            this.update_in(cx, |this, window, cx| {
                let FilesCopied { command, steps, error } = copied;
                let steps = FileStep::all_of(&this.root.machine(), steps);
                let copy = |step: &FileStep| if let FileStep::Copy(path, _) = step { Some(path.clone()) } else { None };
                let first = steps.iter().find_map(copy).filter(|_| open && !is_cancelled);
                this.editors.update(cx, |editors, cx| editors.add_copies(COPY, Done { command, steps }, window, cx));
                this.project_view.update(cx, |view, cx| view.refresh(cx));
                this.refresh_vcs(cx);
                match (error, first) {
                    (Some(error), _) => refuse_copy(&error, window, cx),
                    (None, Some(first)) => this.open_file(first, window, cx),
                    (None, None) => {}
                }
            })
            .ok();
        })
        .detach();
    }

    /// Moves files and folders (`MoveHandler.doMove`): asks where to. `cut` ones leave the clipboard with it.
    pub(super) fn move_files(
        &mut self,
        paths: Vec<MachinePathBuf>,
        target: Option<MachinePathBuf>,
        cut: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The project's own folder can't move while it is open.
        if !can_move(&paths, |path| files::is_folder(path, cx)) || paths.contains(&self.root) {
            return;
        }
        let paths = without_nested(&paths);
        let target = target.or_else(|| initial_target(&paths, |path| files::is_folder(path, cx)));
        let property = |key: &str| jolt_settings::AppProperties::get(key).and_then(|value| value.as_bool());
        let references = property(SEARCH_FOR_REFERENCES).unwrap_or(true);
        let content = cx.new(|cx| MoveDialog::new(&self.root, &paths, target.as_deref(), references, cx));
        let dialog = content.read(cx);
        let (preferred, minimum, focus) = (dialog.preferred_size(window, cx), dialog.minimum_size(window, cx), dialog.focus(cx));
        let open = Rc::new(Cell::new(property(OPEN_MOVED).unwrap_or(false)));
        let error: Rc<std::cell::RefCell<Option<SharedString>>> = Rc::default();
        let field = content.read(cx).field().clone();
        let cleared = error.clone();
        // `RefactoringDialog.validateButtons`.
        cx.subscribe(&field, move |_, _, _: &jolt_ui::path_field::PathChanged, _| _ = cleared.take()).detach();
        let (valid, shown, opens) = (content.downgrade(), error.clone(), open.clone());
        let (workbench, owner, root, asked) = (cx.weak_entity(), window.window_handle(), self.root.clone(), content.clone());
        let options = DialogOptions {
            buttons: vec![
                DialogButton::new("Cancel"),
                DialogButton::default("\u{1B}Refactor")
                    .enabled_when(move |cx| valid.upgrade().is_some_and(|dialog| dialog.read(cx).is_valid(cx))),
            ],
            help: Some("refactoring.moveFile"),
            content_min_size: Some(minimum),
            do_not_ask: Some(DoNotAsk { text: OPEN_IN_EDITOR.into(), checked: open }),
            focus: Some(focus),
            error: Some(Rc::new(move |_| shown.borrow().clone())),
            // `doAction`: the dialog closes once the move goes ahead.
            before_close: Some(Rc::new(move |closed, window, cx| {
                if closed != DialogResult::Button(1) {
                    return true;
                }
                let (directory, references) = (asked.read(cx).directory(cx), asked.read(cx).search_for_references());
                jolt_settings::recents::register(&root, MOVE_RECENT, &directory);
                jolt_settings::AppProperties::set(SEARCH_FOR_REFERENCES, references.into());
                let dialog = window.window_handle();
                let (paths, target) = (paths.clone(), path_named(&directory, &root));
                let request = Move { paths, target, references, open: opens.clone(), cut, error: error.clone() };
                let started = owner.update(cx, |_, window, cx| {
                    workbench.update(cx, |this, cx| this.move_into(request, dialog, window, cx)).ok();
                });
                started.is_err()
            })),
            ..DialogOptions::new(MOVE, content, preferred)
        };
        DialogWrapper::open(options, window, |_, _| {}, cx);
    }

    /// `MoveFilesOrDirectoriesUtil.doMove` with the folder chosen: asks about the files in the way, then closes the dialog and
    /// moves the rest.
    fn move_into(&mut self, request: Move, dialog: gpui::AnyWindowHandle, window: &mut Window, cx: &mut Context<Self>) {
        let Move { paths, target, references, open, cut, error } = request;
        let place = |path: &MachinePathBuf| target.join(path.file_name().unwrap_or_default());
        let asked = target.ancestors().map(MachinePath::to_owned).chain(paths.iter().cloned()).chain(paths.iter().map(place)).collect();
        let kinds = Kinds::read(&self.root, asked, cx);
        cx.spawn_in(window, async move |this, cx| {
            let kinds = kinds.await;
            if !can_be_folder(&target, &kinds) {
                let show = |_, window: &mut Window, cx: &mut App| {
                    crate::dialogs::show_refactoring_error(MOVE, CANNOT_CREATE_DIRECTORY.into(), "refactoring.moveFile", window, cx)
                };
                return dialog.update(cx, show).unwrap_or_default();
            }
            if paths.iter().all(|path| path.parent() == Some(&target)) {
                error.replace(Some(ALREADY_THERE.into()));
                return dialog.update(cx, |_, window, _| window.refresh()).unwrap_or_default();
            }
            let several = paths.len() > 1 || paths.iter().any(|path| kinds.is_folder(path));
            let (mut moves, mut all) = (Vec::new(), None);
            for path in paths.into_iter().filter(|path| path.parent() != Some(&target)) {
                let to = target.join(path.file_name().unwrap_or_default());
                let mut overwrite = false;
                if kinds.is_file(&to) && !kinds.is_folder(&path) {
                    let choice = match all {
                        Some(choice) => choice,
                        None => {
                            let (answer, answered) = futures::channel::oneshot::channel();
                            let name = to.file_name().unwrap_or_default().to_string_lossy().into_owned();
                            let asked = dialog.update(cx, |_, window, cx| {
                                SkipOverwrite::ask(&target, &name, MOVE, several, window, cx, |choice, _| _ = answer.send(choice));
                            });
                            if asked.is_err() {
                                return;
                            }
                            answered.await.unwrap_or(SkipOverwrite::Skip)
                        }
                    };
                    match choice {
                        SkipOverwrite::OverwriteAll => all = Some(SkipOverwrite::Overwrite),
                        SkipOverwrite::SkipAll => all = Some(SkipOverwrite::Skip),
                        _ => {}
                    }
                    if matches!(choice, SkipOverwrite::Skip | SkipOverwrite::SkipAll) {
                        continue;
                    }
                    overwrite = true;
                }
                // `checkMove`: CoreBundle `dir.already.exists.error` and `file.already.exists.error`.
                let is_in_the_way = kinds.exists(&to) && !overwrite && !kinds.is_same_file(&path, &to);
                let kind = if kinds.is_folder(&path) { "Directory" } else { "File" };
                let in_the_way = is_in_the_way.then(|| format!("{kind} '{}' already exists.", to.display()));
                let error = in_the_way.or_else(|| check_not_into_itself(std::slice::from_ref(&path), &target, &kinds).err());
                if let Some(error) = error {
                    let show = |_, window: &mut Window, cx: &mut App| {
                        crate::dialogs::show_refactoring_error(ERROR, error, "refactoring.moveFile", window, cx)
                    };
                    return dialog.update(cx, show).unwrap_or_default();
                }
                moves.push(Relocation { old: path, new: to, overwrite });
            }
            let opened = open.get();
            // `closeOKAction`.
            jolt_settings::AppProperties::set(OPEN_MOVED, opened.into());
            dialog.update(cx, |_, window, _| window.remove_window()).ok();
            if moves.is_empty() {
                return;
            }
            let files: Vec<MachinePathBuf> =
                moves.iter().filter(|moved| kinds.is_file(&moved.old)).map(|moved| moved.new.clone()).collect();
            this.update_in(cx, |this, window, cx| {
                this.once_all_saved(window, cx, move |this, window, cx| {
                    this.relocate_all(moves, references, MOVE.into(), window, cx, move |this, _, window, cx| {
                        if cut {
                            this.clear_cut(cx);
                            jolt_ui::clipboard::write(String::new(), cx);
                        }
                        if opened {
                            for path in files {
                                this.open_file(path, window, cx);
                            }
                        }
                    });
                });
            })
            .ok();
        })
        .detach();
    }

    /// The files that are cut, while the clipboard still has them (`PsiCopyPasteManager.isCutElement`).
    fn cut_files(&self, cx: &App) -> Option<&[MachinePathBuf]> {
        let cut = self.file_clipboard.as_ref().filter(|files| files.cut)?;
        (jolt_ui::clipboard::files(cx) == cut.paths).then_some(&cut.paths)
    }

    /// Something may have been copied, here or in another program. Looking at it can take a while, so nothing waits for that: on
    /// macOS IntelliJ does it in the background too as a frame is activated (`ClipboardSynchronizer`).
    pub(super) fn clipboard_changed(&mut self, cx: &mut Context<Self>) {
        let item = jolt_ui::clipboard::item_later(cx);
        self.clipboard_check = cx.spawn(async move |this, cx| {
            let item = item.await;
            this.update(cx, |this, cx| this.clipboard_has(item.as_ref(), cx)).ok();
        });
    }

    fn clipboard_has(&mut self, item: Option<&ClipboardItem>, cx: &mut Context<Self>) {
        let files = item.map(|item| jolt_ui::clipboard::files_in(item, cx)).unwrap_or_default();
        // Something else was copied: what was cut stays where it is.
        if self.file_clipboard.as_ref().is_some_and(|cut| cut.cut && cut.paths != files) {
            self.clear_cut(cx);
        }
        let can_paste = !files.is_empty();
        if std::mem::replace(&mut self.can_paste_files, can_paste) != can_paste {
            cx.notify();
        }
    }

    fn clear_cut(&mut self, cx: &mut Context<Self>) {
        self.file_clipboard = None;
        self.project_view.update(cx, |view, cx| view.set_cut(Vec::new(), cx));
    }

    /// `CopyPasteDelegator`'s Escape: what is cut isn't any more. False if nothing was.
    pub(super) fn forget_cut(&mut self, cx: &mut Context<Self>) -> bool {
        let was_cut = self.cut_files(cx).is_some();
        if was_cut {
            self.clear_cut(cx);
            jolt_ui::clipboard::write(String::new(), cx);
        }
        was_cut
    }

    /// Runs an action on files and folders; false for another.
    pub(super) fn file_operation(&mut self, id: &str, paths: &[MachinePathBuf], window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(path) = paths.first() else { return false };
        match id {
            "$Copy" | "$Cut" => {
                let cut = id == "$Cut";
                // `PsiCopyPasteManager.MyTransferable`: the names as its text.
                let names: Vec<_> = paths.iter().filter_map(|path| Some(path.file_name()?.to_string_lossy())).collect();
                jolt_ui::clipboard::write_files(paths, names.join("\n"), cx);
                self.file_clipboard = Some(FileClipboard { paths: paths.to_vec(), cut });
                self.project_view.update(cx, |view, cx| view.set_cut(if cut { paths.to_vec() } else { Vec::new() }, cx));
            }
            // `CopyPasteDelegator.DefaultPasteProvider` and `FileListPasteProvider`.
            "PasteGroup" | "$Paste" => {
                let files = files::existing(jolt_ui::clipboard::files(cx).into_iter().collect(), cx);
                if files.is_empty() {
                    return false;
                }
                let target = files::folder_of(path, cx);
                if self.cut_files(cx).is_some() {
                    self.move_files(files, target, true, window, cx);
                } else {
                    // A folder isn't copied into itself.
                    let target = target.filter(|target| files.as_slice() != std::slice::from_ref(target));
                    self.copy_files(files, target, window, cx);
                }
            }
            "CopyElement" => self.copy_files(paths.to_vec(), None, window, cx),
            "Move" => self.move_files(paths.to_vec(), None, false, window, cx),
            "CompareTwoFiles" => self.compare_with(path.clone(), window, cx),
            _ if let Some(step) = crate::layout_code::Step::of(id) => {
                let folders = paths.iter().filter(|path| files::is_folder(path, cx)).count();
                if self.layout_actions(paths, folders, cx).contains(&step) {
                    crate::layout_code::start(step, paths, self, window, cx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Files and folders of the Project view dropped on a row there (`ProjectViewDropTarget.doValidDrop`).
    pub(super) fn drop_rows(
        &mut self,
        sources: &[MachinePathBuf],
        target: &MachinePath,
        copy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sources: Vec<_> = sources.iter().filter(|path| !path.as_os_str().is_empty()).cloned().collect();
        let Some(folder) = drop_folder(target, cx) else { return };
        if copy {
            self.copy_files(sources, Some(folder), window, cx);
        } else if sources.iter().any(|source| source.parent() != Some(&folder)) {
            // All of them, also those that are there already.
            self.move_files(sources, Some(folder), false, window, cx);
        }
    }

    /// Files from another program dropped there (`doDropFiles`).
    pub(super) fn drop_files(
        &mut self,
        paths: &[MachinePathBuf],
        target: &MachinePath,
        copy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = files::existing(paths.to_vec(), cx);
        let Some(folder) = drop_folder(target, cx) else { return };
        if copy {
            self.copy_files(paths, Some(folder), window, cx);
        } else if folder == target {
            // `MoveHandler` takes no file as the place to move to, and here nothing looks for its folder.
            self.move_files(paths, Some(folder), false, window, cx);
        }
    }

    /// `CompareFilesAction` with one file or folder: the system's chooser has the other one.
    fn compare_with(&mut self, path: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let is_folder = files::is_folder(&path, cx);
        let options = gpui::PathPromptOptions { files: !is_folder, directories: is_folder, multiple: false, prompt: None, directory: None };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(chosen))) = chosen.await else { return };
            let Some(other) = chosen.into_iter().next() else { return };
            this.update_in(cx, |this, window, cx| this.compare_paths(path, other.into(), window, cx)).ok();
        })
        .detach();
    }

    fn compare_files(&mut self, left: MachinePathBuf, right: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.editors.update(cx, |editors, cx| editors.compare(left, right, window, cx));
    }

    /// Two files, or two folders.
    fn compare_paths(&mut self, left: MachinePathBuf, right: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let kinds = Kinds::read(&self.root, vec![left.clone()], cx);
        let request = CompareFolders { left: workers::folder(&left), right: workers::folder(&right) };
        let worker = workers::of_project(&self.root, cx);
        cx.spawn_in(window, async move |this, cx| {
            if !kinds.await.is_folder(&left) {
                return this.update_in(cx, |this, window, cx| this.compare_files(left, right, window, cx)).unwrap_or_default();
            }
            let Some(result) = worker.ask(request).await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(error) => {
                        notify_error(&cx.weak_entity(), "diff.directory", "Cannot compare directories", &error.0, cx);
                        return;
                    }
                };
                let label = |difference: &FolderDifference| {
                    let side = match difference.side {
                        FolderSide::Left => "Only left",
                        FolderSide::Right => "Only right",
                        FolderSide::Both => "Changed",
                    };
                    format!("{}   {side}", difference.path)
                };
                let mut entries: Vec<_> =
                    rows.iter().enumerate().map(|(index, row)| ListEntry::Item(ListItem::new(index.to_string(), label(row)))).collect();
                if rows.is_empty() {
                    entries.push(ListEntry::Item(ListItem::new("empty", "Contents are identical").enabled(false)))
                }
                let size = window.viewport_size();
                ContextMenu::show_list(
                    this,
                    |a| &mut a.context_menu,
                    Some("Compare Directories".into()),
                    entries,
                    gpui::point(size.width / 2., size.height / 2.),
                    move |this, id, window, cx| {
                        let Some(row) = id.parse::<usize>().ok().and_then(|index| rows.get(index)) else { return };
                        match row.side {
                            FolderSide::Both => this.compare_files(left.join(&row.path), right.join(&row.path), window, cx),
                            FolderSide::Left => this.open_file(left.join(&row.path), window, cx),
                            FolderSide::Right => this.open_file(right.join(&row.path), window, cx),
                        }
                    },
                    window,
                    cx,
                );
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[gpui::test]
    fn what_goes_together(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| MachinePathBuf::from(dir.path().join(name));
        fs::create_dir_all(path("a/b").as_local().unwrap()).unwrap();
        fs::create_dir_all(path("c/b").as_local().unwrap()).unwrap();
        for name in ["x", "a/x", "a/y"] {
            fs::write(path(name).as_local().unwrap(), "").unwrap();
        }
        assert!(can_copy(&[path("x"), path("a")]));
        assert!(!can_copy(&[path("x"), path("a/x")]) && !can_copy(&[path("a"), path("a/y")]) && !can_copy(&[path("a/b"), path("c/b")]));
        assert!(
            !can_move(&[path("x"), path("a/x")], crate::test_support::is_folder)
                && can_move(&[path("a/b"), path("c/b")], crate::test_support::is_folder)
                && can_move(&[path("a"), path("a/y")], crate::test_support::is_folder)
        );
        assert_eq!(without_nested(&[path("a/y"), path("a"), path("x")]), [path("a"), path("x")]);
        assert_eq!(common_parent(&[path("a/y"), path("x")]), Some(path("")).map(|path| path.tidy()));
        assert_eq!(initial_target(&[path("a/x"), path("a/y")], crate::test_support::is_folder), Some(path("a")));
        assert_eq!(initial_target(&[path("a"), path("c/b")], crate::test_support::is_folder), Some(path("a")));
        assert_eq!(initial_target(&[path("a/x"), path("c/b")], crate::test_support::is_folder), Some(path("a")));
        let named = |name: &str| path_named(&path(name).display().to_string(), MachinePath::new(""));
        let (new, in_file) = (named("new/one/"), named("x/new"));
        let asked = [&new, &in_file, &path("a")].into_iter().flat_map(|path| path.ancestors()).map(MachinePath::to_owned).collect();
        let kinds = cx.update(|cx| Kinds::read(MachinePath::new(dir.path()), asked, cx));
        let kinds = crate::test_support::wait(kinds, cx);
        assert!(check_not_into_itself(&[path("a")], &path("a"), &kinds).unwrap_err().contains("itself"));
        assert!(check_not_into_itself(&[path("a")], &path("a/b/new"), &kinds).unwrap_err().contains("subdirectory"));
        assert!(check_not_into_itself(&[path("a")], &path("ab"), &kinds).is_ok());
        assert_eq!(new, path("new/one"));
        assert!(can_be_folder(&new, &kinds) && !can_be_folder(&in_file, &kinds) && !can_be_folder(MachinePath::new("relative"), &kinds));
        assert_eq!(action_text("Move", 1, 0), "Move File\u{2026}");
        assert_eq!(action_text("CopyElement", 2, 1), "Copy Files and Directories\u{2026}");
    }
}
