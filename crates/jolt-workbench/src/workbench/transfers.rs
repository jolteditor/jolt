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
use crate::editor_area::FileStep;
use crate::transfer_dialogs::{COPY_RECENT, CopyDialog, ExistingFiles, MOVE_RECENT, MoveDialog};
use gpui::ClipboardItem;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, DoNotAsk};
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::ContextMenu;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::{collections::BTreeMap, collections::HashSet, fs, io};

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
        directory: &Path,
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
fn without_nested(paths: &[PathBuf]) -> Vec<PathBuf> {
    let is_nested = |path: &&PathBuf| paths.iter().any(|other| other != *path && path.starts_with(other));
    paths.iter().filter(|path| !is_nested(path)).cloned().collect()
}

/// Whether the files and folders can be copied together (`CopyFilesOrDirectoriesHandler.canCopy`): no two of a name, none in
/// another.
pub(crate) fn can_copy(paths: &[PathBuf]) -> bool {
    let mut names = HashSet::new();
    !paths.is_empty() && paths.iter().all(|path| names.insert(path.file_name())) && without_nested(paths).len() == paths.len()
}

/// The folder that a drop on a row goes to: itself, or the one the file is in.
fn drop_folder(target: &Path) -> Option<PathBuf> {
    let folder = if target.is_dir() { Some(target) } else { target.parent() };
    folder.filter(|folder| !folder.as_os_str().is_empty()).map(Path::to_owned)
}

/// Whether they can be moved together (`MoveFilesOrDirectoriesHandler.canMove`): no two files of a name.
pub(crate) fn can_move(paths: &[PathBuf]) -> bool {
    let mut names = HashSet::new();
    !paths.is_empty() && paths.iter().all(|path| path.is_dir() || names.insert(path.file_name()))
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
fn common_parent(paths: &[PathBuf]) -> Option<PathBuf> {
    let parents = paths.iter().filter_map(|path| path.parent());
    parents.reduce(|common, parent| if common.starts_with(parent) { parent } else { common }).map(Path::to_owned)
}

/// `MoveFilesOrDirectoriesUtil.getInitialTargetDirectory` without a target: the folder all of them are in, else the first
/// one, or the folder of that file.
fn initial_target(paths: &[PathBuf]) -> Option<PathBuf> {
    let first = paths.first()?;
    let parent = first.parent().map(Path::to_owned);
    if first.is_dir() && paths.iter().any(|path| path.parent() != parent.as_deref()) { Some(first.clone()) } else { parent }
}

/// `MoveFilesOrDirectoriesUtil.checkIfMoveIntoSelf`.
fn check_not_into_itself(paths: &[PathBuf], target: &Path) -> Result<(), String> {
    match paths.iter().find(|path| path.is_dir() && target.starts_with(path)) {
        Some(path) if path == target => Err("Cannot place directory into itself.".into()),
        Some(_) => Err("Cannot place directory into its subdirectory.".into()),
        None => Ok(()),
    }
}

/// The folder a path names, if it is one or can be made (`DirectoryUtil.mkdirs`): something above it is a folder.
fn folder_named(text: &str) -> Option<PathBuf> {
    let path: PathBuf = Path::new(text).components().collect();
    let is_there = path.ancestors().find(|folder| folder.exists()).is_some_and(Path::is_dir);
    (path.is_absolute() && is_there).then_some(path)
}

/// What a copy makes (`ModPlanCopyRefactoring.CopyLayout`).
#[derive(Default)]
struct CopyPlan {
    /// The folders missing, each after the one it is in.
    folders: Vec<PathBuf>,
    /// Each file, from the first path to the second.
    files: Vec<(PathBuf, PathBuf)>,
}

impl CopyPlan {
    /// `askExistingFiles`: copies files and folders into `target`, a single one under a new `name`.
    fn new(paths: &[PathBuf], name: Option<&str>, target: &Path) -> Result<Self, String> {
        let mut plan = Self::default();
        let missing: Vec<_> = target.ancestors().take_while(|folder| !folder.exists()).map(Path::to_owned).collect();
        plan.folders.extend(missing.into_iter().rev());
        for path in paths {
            let name = name.map(std::ffi::OsStr::new).or(path.file_name()).unwrap_or_default();
            plan.add(path, target.join(name))?;
        }
        Ok(plan)
    }

    fn add(&mut self, from: &Path, to: PathBuf) -> Result<(), String> {
        let already_exists = |to: &Path| {
            let (name, parent) = (to.file_name().unwrap_or_default().to_string_lossy(), to.parent().unwrap_or(to));
            Err(format!("File '{name}' already exists in directory '{}'", parent.display()))
        };
        if !from.is_dir() {
            if !from.is_file() {
                log::info!("not a file to copy: {}", from.display());
                return Ok(());
            }
            if from == to || to.is_dir() {
                return already_exists(&to);
            }
            // Of several onto one path, the last one is made.
            match self.files.iter_mut().find(|(_, other)| *other == to) {
                Some(other) => other.0 = from.to_owned(),
                None => self.files.push((from.to_owned(), to)),
            }
            return Ok(());
        }
        // A link to a folder that it is in would go on forever.
        let is_loop =
            from.is_symlink() && matches!((dunce::canonicalize(from), from.parent()), (Ok(of), Some(parent)) if parent.starts_with(&of));
        if is_loop {
            return Ok(());
        }
        if !to.is_dir() {
            if to.exists() {
                return already_exists(&to);
            }
            if !self.folders.contains(&to) {
                self.folders.push(to.clone());
            }
        }
        // `PsiDirectory`'s files, then its folders.
        let mut children: Vec<_> =
            fs::read_dir(from).map_err(|error| error.to_string())?.filter_map(|child| Some(child.ok()?.path())).collect();
        children.sort_by_cached_key(|child| (child.is_dir(), child.clone()));
        for child in children {
            let name = child.file_name().unwrap_or_default();
            // The PSI has no folders that are ignored (`FileManagerImpl.findDirectory`).
            if child.is_dir() && crate::project_view::is_ignored(&name.to_string_lossy()) {
                continue;
            }
            self.add(&child, to.join(name))?;
        }
        Ok(())
    }

    /// The files in the way.
    fn existing(&self) -> Vec<PathBuf> {
        self.files.iter().filter(|(_, to)| to.exists()).map(|(_, to)| to.clone()).collect()
    }

    /// Leaves out the files with others in the way that aren't `overwritten` (`findChosenCopies`).
    fn choose(&mut self, overwritten: &[PathBuf]) {
        self.files.retain(|(_, to)| !to.exists() || overwritten.contains(to));
    }

    /// Does it (`buildCopyPlan`), until `cancelled`. What has been done is in `steps` even if the rest can't be.
    fn make(&self, steps: &Mutex<Vec<FileStep>>, cancelled: &AtomicBool) -> Result<(), String> {
        let done = |step: FileStep| steps.lock().unwrap_or_else(|error| error.into_inner()).push(step);
        for folder in &self.folders {
            done(FileStep::create_folder(folder)?);
        }
        for (from, to) in &self.files {
            if cancelled.load(Ordering::Relaxed) {
                break;
            }
            if to.exists() {
                done(FileStep::make_room(to)?);
            }
            done(FileStep::copy(from, to)?);
        }
        Ok(())
    }
}

/// Files copied or cut in the Project view (`PsiCopyPasteManager.MyData`), as long as the clipboard has them.
pub(super) struct FileClipboard {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

/// A file or folder to rename or move, over a file in the way if so.
pub(super) struct Relocation {
    pub old: PathBuf,
    pub new: PathBuf,
    pub overwrite: bool,
}

fn directory_diff(left: &Path, right: &Path) -> io::Result<Vec<(String, PathBuf, PathBuf)>> {
    fn walk(root: &Path, here: &Path, side: usize, files: &mut BTreeMap<PathBuf, [bool; 2]>) -> io::Result<()> {
        for item in fs::read_dir(here)? {
            let entry = item?;
            let p = entry.path();
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let ty = entry.file_type()?;
            if ty.is_dir() {
                walk(root, &p, side, files)?;
            } else if ty.is_file() {
                files.entry(p.strip_prefix(root).unwrap().to_owned()).or_default()[side] = true;
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    walk(left, left, 0, &mut files)?;
    walk(right, right, 1, &mut files)?;
    let mut result = vec![];
    for (rel, present) in files {
        let a = left.join(&rel);
        let b = right.join(&rel);
        let label = match present {
            [true, false] => "Only left",
            [false, true] => "Only right",
            _ => {
                if same(&a, &b)? {
                    continue;
                }
                "Changed"
            }
        };
        result.push((format!("{}   {label}", rel.display()), a, b));
    }
    Ok(result)
}
fn same(a: &Path, b: &Path) -> io::Result<bool> {
    use io::{BufRead, BufReader};
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (BufReader::new(fs::File::open(a)?), BufReader::new(fs::File::open(b)?));
    loop {
        let (x, y) = (a.fill_buf()?, b.fill_buf()?);
        let n = x.len().min(y.len());
        if n == 0 {
            return Ok(x.is_empty() && y.is_empty());
        }
        if x[..n] != y[..n] {
            return Ok(false);
        }
        a.consume(n);
        b.consume(n);
    }
}

/// A move that the dialog asks for.
struct Move {
    paths: Vec<PathBuf>,
    target: PathBuf,
    references: bool,
    open: Rc<Cell<bool>>,
    cut: bool,
}

impl Workbench {
    /// Copies files and folders (`CopyHandler.doCopy`): asks where to, and for the new name of a single one.
    pub(super) fn copy_files(&mut self, paths: Vec<PathBuf>, target: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if !can_copy(&paths) {
            return;
        }
        let target = target.or_else(|| common_parent(&paths));
        let content = cx.new(|cx| CopyDialog::new(&self.root, &paths, target.as_deref(), window, cx));
        let (preferred, minimum, focus) =
            content.update(cx, |dialog, cx| (dialog.preferred_size(window, cx), dialog.minimum_size(window, cx), dialog.focus(cx)));
        // `isOpenInEditorEnabledByDefault`: for a single file.
        let is_file = matches!(paths.as_slice(), [path] if !path.is_dir());
        let open = Rc::new(Cell::new(jolt_settings::AppProperties::get(OPEN_COPIED).and_then(|value| value.as_bool()).unwrap_or(is_file)));
        let has_texts = paths.iter().any(|path| path.is_dir() || !crate::file_type::of_file(path).is_binary());
        let (valid, asked) = (content.downgrade(), content.clone());
        let (workbench, owner, root) = (cx.weak_entity(), window.window_handle(), self.root.clone());
        let (opens, sources) = (open.clone(), paths.clone());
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
                let directory = asked.read(cx).directory(cx);
                jolt_settings::recents::register(&root, COPY_RECENT, &directory);
                let checked = folder_named(&directory).ok_or_else(|| CANNOT_CREATE_DIRECTORY.to_owned());
                let checked = checked.and_then(|target| check_not_into_itself(&sources, &target));
                if let Err(error) = checked {
                    show_error(error, window, cx);
                    return false;
                }
                true
            })),
            ..DialogOptions::new(COPY, content.clone(), preferred)
        };
        let closed = move |result, cx: &mut App| {
            if result != DialogResult::Button(1) {
                return;
            }
            if has_texts {
                jolt_settings::AppProperties::set(OPEN_COPIED, opens.get().into());
            }
            let dialog = content.read(cx);
            let (Some(target), name) = (folder_named(&dialog.directory(cx)), dialog.name(cx)) else { return };
            owner
                .update(cx, |_, window, cx| {
                    workbench.update(cx, |this, cx| this.copy_into(paths, name, target, has_texts && opens.get(), window, cx)).ok();
                })
                .ok();
        };
        DialogWrapper::open(options, window, closed, cx);
    }

    /// `ModPlanCopyFlow`: finds what there is to copy, asks which files in the way to overwrite, then copies.
    fn copy_into(
        &mut self,
        paths: Vec<PathBuf>,
        name: Option<String>,
        target: PathBuf,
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
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let saved = move |_: &mut EditorArea, is_saved: bool, _: &mut Window, cx: &mut Context<EditorArea>| {
            if is_saved {
                // The answer may have come while this is updated.
                cx.defer(move |cx| {
                    handle.update(cx, |_, window, cx| this.update(cx, |this, cx| then(this, window, cx)).ok()).ok();
                });
            }
        };
        self.editors.update(cx, |editors, cx| editors.save_all_then(crate::editor_area::SaveReason::Asked, window, cx, saved));
    }

    fn copy_saved_into(
        &mut self,
        paths: Vec<PathBuf>,
        name: Option<String>,
        target: PathBuf,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = without_nested(&paths);
        let plan = cx.background_spawn(async move {
            CopyPlan::new(&paths, name.as_deref().filter(|_| paths.len() == 1), &target).map(|plan| (plan.existing(), plan))
        });
        let plan = self.language_servers.update(cx, |servers, cx| servers.wait_for(COPY, plan, cx));
        cx.spawn_in(window, async move |this, cx| {
            let (existing, mut plan) = match plan.await {
                Some(Ok(plan)) => plan,
                Some(Err(error)) => return drop(cx.update(|window, cx| refuse_copy(&error, window, cx))),
                None => return,
            };
            if !existing.is_empty() {
                let (answer, answered) = futures::channel::oneshot::channel();
                if cx.update(|window, cx| ExistingFiles::ask(COPY, existing, answer, window, cx)).is_err() {
                    return;
                }
                let Ok(overwritten) = answered.await else { return };
                plan.choose(&overwritten);
            }
            let (steps, cancelled) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
            let first = plan.files.first().map(|(_, to)| to.clone()).filter(|_| open);
            let work = {
                let (steps, cancelled) = (steps.clone(), cancelled.clone());
                cx.background_spawn(async move { plan.make(&steps, &cancelled) })
            };
            let Ok(work) = this.update(cx, |this, cx| this.language_servers.update(cx, |servers, cx| servers.wait_for(COPY, work, cx)))
            else {
                return;
            };
            let result = work.await;
            cancelled.store(result.is_none(), Ordering::Relaxed);
            let steps = std::mem::take(&mut *steps.lock().unwrap_or_else(|error| error.into_inner()));
            this.update_in(cx, |this, window, cx| {
                this.editors.update(cx, |editors, cx| editors.add_command(COPY, steps, window, cx));
                this.project_view.update(cx, |view, cx| view.refresh(cx));
                this.refresh_vcs(cx);
                match (result, first) {
                    (Some(Err(error)), _) => refuse_copy(&error, window, cx),
                    (Some(Ok(())), Some(first)) => this.open_file(first, window, cx),
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }

    /// Moves files and folders (`MoveHandler.doMove`): asks where to. `cut` ones leave the clipboard with it.
    pub(super) fn move_files(
        &mut self,
        paths: Vec<PathBuf>,
        target: Option<PathBuf>,
        cut: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The project's own folder can't move while it is open.
        if !can_move(&paths) || paths.contains(&self.root) {
            return;
        }
        let paths = without_nested(&paths);
        let target = target.or_else(|| initial_target(&paths));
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
                let Some(target) = folder_named(&directory) else {
                    crate::dialogs::show_refactoring_error(MOVE, CANNOT_CREATE_DIRECTORY.into(), "refactoring.moveFile", window, cx);
                    return false;
                };
                if paths.iter().all(|path| path.parent() == Some(&target)) {
                    error.replace(Some(ALREADY_THERE.into()));
                    window.refresh();
                    return false;
                }
                let dialog = window.window_handle();
                let request = Move { paths: paths.clone(), target, references, open: opens.clone(), cut };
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
        let Move { paths, target, references, open, cut } = request;
        cx.spawn_in(window, async move |this, cx| {
            let several = paths.len() > 1 || paths.iter().any(|path| path.is_dir());
            let (mut moves, mut all) = (Vec::new(), None);
            for path in paths.into_iter().filter(|path| path.parent() != Some(&target)) {
                let to = target.join(path.file_name().unwrap_or_default());
                let mut overwrite = false;
                if to.is_file() && !path.is_dir() {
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
                let is_in_the_way = to.exists() && !overwrite && !is_same_file(&path, &to);
                let kind = if path.is_dir() { "Directory" } else { "File" };
                let in_the_way = is_in_the_way.then(|| format!("{kind} '{}' already exists.", to.display()));
                let error = in_the_way.or_else(|| check_not_into_itself(std::slice::from_ref(&path), &target).err());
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
            this.update_in(cx, |this, window, cx| {
                this.once_all_saved(window, cx, move |this, window, cx| {
                    this.relocate_all(moves, references, MOVE.into(), window, cx, move |this, moved, window, cx| {
                        if cut {
                            this.clear_cut(cx);
                            jolt_ui::clipboard::write(String::new(), cx);
                        }
                        if opened {
                            for path in moved.iter().filter(|path| path.is_file()) {
                                this.open_file(path.clone(), window, cx);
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
    fn cut_files(&self, cx: &App) -> Option<&[PathBuf]> {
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
    pub(super) fn file_operation(&mut self, id: &str, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) -> bool {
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
                let files: Vec<_> = jolt_ui::clipboard::files(cx).into_iter().filter(|file| file.exists()).collect();
                if files.is_empty() {
                    return false;
                }
                let target = if path.is_dir() { Some(path.clone()) } else { path.parent().map(Path::to_owned) };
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
                let folders = paths.iter().filter(|path| path.is_dir()).count();
                if self.layout_actions(paths, folders, cx).contains(&step) {
                    crate::layout_code::start(step, paths, self, window, cx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Files and folders of the Project view dropped on a row there (`ProjectViewDropTarget.doValidDrop`).
    pub(super) fn drop_rows(&mut self, sources: &[PathBuf], target: &Path, copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let sources: Vec<_> = sources.iter().filter(|path| !path.as_os_str().is_empty()).cloned().collect();
        let Some(folder) = drop_folder(target) else { return };
        if copy {
            self.copy_files(sources, Some(folder), window, cx);
        } else if sources.iter().any(|source| source.parent() != Some(&folder)) {
            // All of them, also those that are there already.
            self.move_files(sources, Some(folder), false, window, cx);
        }
    }

    /// Files from another program dropped there (`doDropFiles`).
    pub(super) fn drop_files(&mut self, paths: &[PathBuf], target: &Path, copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let paths: Vec<_> = paths.iter().filter(|path| path.exists()).cloned().collect();
        let Some(folder) = drop_folder(target) else { return };
        if copy {
            self.copy_files(paths, Some(folder), window, cx);
        } else if folder == target {
            // `MoveHandler` takes no file as the place to move to, and here nothing looks for its folder.
            self.move_files(paths, Some(folder), false, window, cx);
        }
    }

    /// `CompareFilesAction` with one file or folder: the system's chooser has the other one.
    fn compare_with(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let is_folder = path.is_dir();
        let options = gpui::PathPromptOptions { files: !is_folder, directories: is_folder, multiple: false, prompt: None, directory: None };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(chosen))) = chosen.await else { return };
            let Some(other) = chosen.into_iter().next() else { return };
            this.update_in(cx, |this, window, cx| this.compare_paths(path, other, window, cx)).ok();
        })
        .detach();
    }

    fn compare_paths(&mut self, left: PathBuf, right: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !left.is_dir() {
            self.editors.update(cx, |ed, cx| ed.compare(left, right, window, cx));
            return;
        }
        let task = cx.background_spawn(async move { directory_diff(&left, &right) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(e) => {
                        notify_error(&cx.weak_entity(), "diff.directory", "Cannot compare directories", &e.to_string(), cx);
                        return;
                    }
                };
                let mut entries: Vec<_> = rows
                    .iter()
                    .enumerate()
                    .map(|(i, (label, _, _))| ListEntry::Item(ListItem::new(i.to_string(), label.clone())))
                    .collect();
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
                        if let Ok(i) = id.parse::<usize>()
                            && let Some((_, a, b)) = rows.get(i)
                        {
                            if a.is_file() && b.is_file() {
                                this.compare_paths(a.clone(), b.clone(), window, cx);
                            } else {
                                this.open_file(if a.is_file() { a.clone() } else { b.clone() }, window, cx);
                            }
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
    use super::*;

    #[test]
    fn copies_join_folders_and_know_the_files_in_the_way() {
        let dir = tempfile::tempdir().unwrap();
        let (a, target) = (dir.path().join("a"), dir.path().join("target"));
        fs::create_dir_all(a.join("sub")).unwrap();
        fs::create_dir_all(a.join(".git")).unwrap();
        fs::create_dir_all(target.join("a")).unwrap();
        fs::write(a.join("one"), "one").unwrap();
        fs::write(a.join("sub/two"), "two").unwrap();
        fs::write(target.join("a/one"), "other").unwrap();
        let plan = || CopyPlan::new(std::slice::from_ref(&a), None, &target).unwrap();
        let make = |plan: &CopyPlan| {
            let steps = Mutex::new(Vec::new());
            plan.make(&steps, &AtomicBool::new(false)).unwrap();
            steps.into_inner().unwrap().len()
        };
        let mut skipping = plan();
        assert_eq!(skipping.existing(), [target.join("a/one")]);
        assert_eq!(skipping.folders, [target.join("a/sub")]);
        skipping.choose(&[]);
        assert_eq!(skipping.files, [(a.join("sub/two"), target.join("a/sub/two"))]);
        assert_eq!(make(&skipping), 2);
        assert_eq!(fs::read(target.join("a/one")).unwrap(), b"other");
        assert!(!target.join("a/.git").exists());
        assert_eq!(directory_diff(&a, &target.join("a")).unwrap().len(), 1);
        let mut overwriting = plan();
        overwriting.choose(&[target.join("a/one")]);
        assert_eq!(overwriting.files, [(a.join("one"), target.join("a/one"))]);
        assert_eq!(make(&overwriting), 2);
        assert_eq!(fs::read(target.join("a/one")).unwrap(), b"one");
    }

    #[test]
    fn copies_onto_themselves_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::create_dir_all(path("a")).unwrap();
        fs::create_dir_all(path("b")).unwrap();
        for name in ["a/x", "b/x"] {
            fs::write(path(name), name).unwrap();
        }
        let plan = |paths: &[PathBuf], name, target: &str| CopyPlan::new(paths, name, &path(target));
        let refused = format!("File 'x' already exists in directory '{}'", path("a").display());
        assert_eq!(plan(&[path("a/x")], None, "a").err(), Some(refused));
        assert_eq!(plan(&[path("a/x")], Some("y"), "a").unwrap().files, [(path("a/x"), path("a/y"))]);
        // A file where a folder would go, and the other way around.
        fs::write(path("b/a"), "").unwrap();
        assert!(plan(&[path("a")], None, "b").is_err() && plan(&[path("a/x")], Some("b"), "").is_err());
        // Of two onto one path the last is made, in folders that are missing.
        let both = plan(&[path("a/x"), path("b/x")], None, "new/one").unwrap();
        assert_eq!(both.files, [(path("b/x"), path("new/one/x"))]);
        assert_eq!(both.folders, [path("new"), path("new/one")]);
    }

    #[test]
    fn what_goes_together() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::create_dir_all(path("a/b")).unwrap();
        fs::create_dir_all(path("c/b")).unwrap();
        for name in ["x", "a/x", "a/y"] {
            fs::write(path(name), "").unwrap();
        }
        assert!(can_copy(&[path("x"), path("a")]));
        assert!(!can_copy(&[path("x"), path("a/x")]) && !can_copy(&[path("a"), path("a/y")]) && !can_copy(&[path("a/b"), path("c/b")]));
        assert!(!can_move(&[path("x"), path("a/x")]) && can_move(&[path("a/b"), path("c/b")]) && can_move(&[path("a"), path("a/y")]));
        assert_eq!(without_nested(&[path("a/y"), path("a"), path("x")]), [path("a"), path("x")]);
        assert_eq!(common_parent(&[path("a/y"), path("x")]), Some(path("")).map(|path| path.components().collect()));
        assert_eq!(initial_target(&[path("a/x"), path("a/y")]), Some(path("a")));
        assert_eq!(initial_target(&[path("a"), path("c/b")]), Some(path("a")));
        assert_eq!(initial_target(&[path("a/x"), path("c/b")]), Some(path("a")));
        assert!(check_not_into_itself(&[path("a")], &path("a")).unwrap_err().contains("itself"));
        assert!(check_not_into_itself(&[path("a")], &path("a/b/new")).unwrap_err().contains("subdirectory"));
        assert!(check_not_into_itself(&[path("a")], &path("ab")).is_ok());
        let named = |name: &str| folder_named(&path(name).display().to_string());
        assert_eq!(named("new/one/"), Some(path("new/one")));
        assert!(named("x/new").is_none() && folder_named("relative").is_none());
        assert_eq!(action_text("Move", 1, 0), "Move File\u{2026}");
        assert_eq!(action_text("CopyElement", 2, 1), "Copy Files and Directories\u{2026}");
    }
}
