// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/undo/src/com/intellij/openapi/command/impl/UndoClientState.java
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedo.java
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedoStacksHolder.java
// - platform/undo/src/com/intellij/openapi/command/impl/DefaultUndoReportHandler.java
// - platform/lvcs-impl/src/com/intellij/openapi/command/impl/FileUndoProvider.java
// - platform/lsp/src/api/customization/LspIntentionAction.kt

//! Changes of several files, or of the files themselves, that are one step to undo (a global
//! `UndoableGroup`). The files' editors keep their own edits, each naming its command.

use std::fs;
use std::io;
use std::sync::Arc;

use jolt_editor::Document;
use jolt_lsp::{FileChange, FileEdit};
use jolt_ui::popup_menu::ActionTexts;

use super::files::SaveOutcome;
use super::*;

const IDE: &str = "messages.IdeBundle";

/// The most that is kept of what a command deletes, to undo it.
const MOST_KEPT: u64 = 20 << 20;

#[derive(Default)]
pub(super) struct Commands {
    last_id: u64,
    undo: Vec<Command>,
    redo: Vec<Command>,
}

impl Commands {
    fn stack(&mut self, redo: bool) -> &mut Vec<Command> {
        if redo { &mut self.redo } else { &mut self.undo }
    }
}

#[derive(Clone)]
struct Command {
    id: u64,
    name: String,
    /// Whether to ask before undoing it (`UndoConfirmationPolicy`).
    asks: bool,
    /// What was done to the files, before their texts changed.
    files: Vec<FileStep>,
    texts: Vec<TextStep>,
}

/// A file's text before and after, for when its editor is gone.
#[derive(Clone)]
struct TextStep {
    path: PathBuf,
    before: Arc<Document>,
    after: Arc<Document>,
}

#[derive(Clone)]
pub(super) enum FileStep {
    /// An empty file.
    Create(PathBuf),
    CreateFolder(PathBuf),
    Rename {
        old: PathBuf,
        new: PathBuf,
    },
    /// With what there was; none if it was too much to keep.
    Delete(PathBuf, Option<Vec<Kept>>),
}

/// A deleted file or folder.
#[derive(Clone)]
pub(super) struct Kept {
    path: PathBuf,
    content: Content,
    permissions: Option<fs::Permissions>,
}

#[derive(Clone)]
pub(super) enum Content {
    Folder,
    File(Vec<u8>),
    Link(PathBuf),
}

/// What stands in the way of undoing or redoing a command.
#[derive(Default)]
struct Obstacles {
    /// Files changed since (`collectClashingActions`).
    changed: Vec<PathBuf>,
    /// Files of which too little is known (`isUndoable`).
    not_undoable: Vec<PathBuf>,
}

fn at(path: &Path) -> impl FnOnce(io::Error) -> String {
    move |error| format!("{}: {error}", path.display())
}

/// Whether there is something at the path, a broken link too.
fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// `path` after `from` became `to`, if it was in it.
fn moved(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    Some(if rest.as_os_str().is_empty() { to.to_owned() } else { to.join(rest) })
}

/// Reads what is at `path`, folders before what is in them; none if that is more than `left`.
fn keep(path: &Path, left: &mut u64, kept: &mut Vec<Kept>) -> io::Result<Option<()>> {
    let metadata = fs::symlink_metadata(path)?;
    let is_folder = metadata.is_dir();
    let content = if is_folder {
        Content::Folder
    } else if metadata.is_symlink() {
        Content::Link(fs::read_link(path)?)
    } else {
        let Some(rest) = left.checked_sub(metadata.len()) else { return Ok(None) };
        *left = rest;
        Content::File(fs::read(path)?)
    };
    let permissions = (!metadata.is_symlink()).then(|| metadata.permissions());
    kept.push(Kept { path: path.to_owned(), content, permissions });
    if is_folder {
        for entry in fs::read_dir(path)? {
            if keep(&entry?.path(), left, kept)?.is_none() {
                return Ok(None);
            }
        }
    }
    Ok(Some(()))
}

fn put_back(kept: &[Kept]) -> Result<(), String> {
    for Kept { path, content, .. } in kept {
        match content {
            Content::Folder => fs::create_dir(path),
            Content::File(bytes) => fs::File::create_new(path).and_then(|mut file| io::Write::write_all(&mut file, bytes)),
            #[cfg(unix)]
            Content::Link(target) => std::os::unix::fs::symlink(target, path),
            #[cfg(not(unix))]
            Content::Link(target) => std::os::windows::fs::symlink_file(target, path),
        }
        .map_err(at(path))?;
    }
    // Last, as a folder may not let anything be put into it.
    for Kept { path, permissions, .. } in kept.iter().rev() {
        if let Some(permissions) = permissions {
            fs::set_permissions(path, permissions.clone()).map_err(at(path))?;
        }
    }
    Ok(())
}

impl FileStep {
    /// Where a file that is at `path` after the step was before it; none if it wasn't there.
    fn before(&self, path: PathBuf) -> Option<PathBuf> {
        match self {
            Self::Create(new) if *new == path => None,
            Self::Rename { old, new } => Some(moved(&path, new, old).unwrap_or(path)),
            _ => Some(path),
        }
    }
}

impl EditorArea {
    /// Makes a language server's changes, all or none of them, and only to files of the project, as
    /// one step to undo: first what it does to files, then in the texts, each at its place in the
    /// text before all of them. The first snippet in the active editor's file goes live
    /// (`applyWorkspaceEdit`). `asks` is whether undoing it asks first.
    pub(crate) fn make_changes(
        &mut self,
        name: &str,
        asks: bool,
        changes: Vec<FileChange>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut files = Vec::new();
        let had_focus = self.focus_handle.contains_focused(window, cx);
        let edits = self.prepared_changes(changes, &mut files, window, cx).inspect_err(|_| {
            for step in files.iter().rev() {
                self.reverse_step(step, cx).unwrap_or_else(|error| log::error!("cannot take back a change: {error}"));
            }
        });
        if !files.is_empty() {
            self.files_changed(had_focus, window, cx);
        }
        let edits = edits?;
        let active = self.active.and_then(|active| self.tabs.get(active)).map(|tab| tab.path.clone());
        let live = edits.iter().filter(|(path, ..)| Some(path) == active.as_ref()).find_map(|(path, _, edits)| {
            let index = edits.iter().position(|(_, edit)| edit.is_snippet)?;
            Some((path.clone(), index, edits[index].1.new_text.clone()))
        });
        let mut plain = Vec::new();
        for (path, editor, edits) in edits {
            let text = |edit: FileEdit| if edit.is_snippet { jolt_editor::plain_text(&edit.new_text) } else { edit.new_text };
            plain.push((path, editor, edits.into_iter().map(|(range, edit)| (range, text(edit))).collect::<Vec<_>>()));
        }
        self.run_command(name, asks, files, plain, live, cx);
        Ok(())
    }

    /// A closed editor's focus goes to the one shown instead.
    fn files_changed(&mut self, had_focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        if had_focus {
            self.focus_active(window, cx);
        }
        cx.emit(EditorAreaEvent::FilesChanged);
    }

    /// Replaces parts of texts, as one step to undo if there are several or files changed.
    #[allow(clippy::type_complexity)]
    pub(super) fn run_command(
        &mut self,
        name: &str,
        asks: bool,
        files: Vec<FileStep>,
        edits: Vec<(PathBuf, Entity<Editor>, Vec<(std::ops::Range<usize>, String)>)>,
        live: Option<(PathBuf, usize, String)>,
        cx: &mut Context<Self>,
    ) {
        self.commands.last_id += 1;
        let id = self.commands.last_id;
        // `CommandBuilder.originalDocument`: the editor in use has the command to undo too, whatever it changes.
        let used = self.active.and_then(|active| self.tabs.get(active)).filter(|tab| matches!(tab.content, TabContent::Editor(_)));
        let used = used.map(|tab| tab.path.clone());
        // `affectsMultiplePhysical`, or a `GlobalUndoableAction`.
        let is_elsewhere = |(path, ..): &(PathBuf, _, _)| used.as_ref().is_some_and(|used| used != path);
        let is_global = !files.is_empty() || edits.len() > 1 || edits.iter().any(is_elsewhere);
        let mut texts = Vec::new();
        for (path, editor, edits) in edits {
            let live = live.as_ref().filter(|(of, ..)| *of == path).map(|(_, index, snippet)| (*index, snippet.as_str()));
            editor.update(cx, |editor, cx| {
                let before = editor.document().clone();
                if !is_global {
                    editor.replace_ranges_with_snippet(&edits, live, cx);
                } else if editor.in_command(id, |editor| editor.replace_ranges_with_snippet(&edits, live, cx)) {
                    texts.push(TextStep { path, before, after: editor.document().clone() });
                }
            });
        }
        if is_global && !(files.is_empty() && texts.is_empty()) {
            for command in std::mem::take(&mut self.commands.redo) {
                self.forget_redo(&command, cx);
            }
            for path in self.document_paths() {
                let is_of_step = |step: &FileStep| match step {
                    FileStep::Create(new) | FileStep::Rename { new, .. } => path.starts_with(new),
                    FileStep::CreateFolder(_) | FileStep::Delete(..) => false,
                };
                if !files.iter().any(is_of_step) && used.as_ref() != Some(&path) || texts.iter().any(|text| text.path == path) {
                    continue;
                }
                if let Some(editor) = self.cached_editor(&path) {
                    let text = editor.update(cx, |editor, _| {
                        editor.mention_command(id);
                        editor.document().clone()
                    });
                    self.sync_mirrors(&path, cx);
                    texts.push(TextStep { path, before: text.clone(), after: text });
                }
            }
            self.commands.undo.push(Command { id, name: name.to_owned(), asks, files, texts });
        }
        cx.notify();
    }

    /// Does what the changes do to files, and finds what to replace in which document.
    #[allow(clippy::type_complexity)]
    fn prepared_changes(
        &mut self,
        changes: Vec<FileChange>,
        done: &mut Vec<FileStep>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Vec<(PathBuf, Entity<Editor>, Vec<(std::ops::Range<usize>, FileEdit)>)>, String> {
        for change in &changes {
            let (path, other) = match change {
                FileChange::Edit { path, .. } | FileChange::Create { path, .. } | FileChange::Delete { path, .. } => (path, None),
                FileChange::Rename { old, new, .. } => (old, Some(new)),
            };
            for path in std::iter::once(path).chain(other) {
                let is_inside = path.starts_with(&self.root) && !path.components().any(|part| part == std::path::Component::ParentDir);
                if !is_inside || *path == self.root {
                    return Err(format!("{} is not in the project", path.display()));
                }
            }
        }
        let mut by_file: Vec<(PathBuf, Vec<_>)> = Vec::new();
        for change in changes {
            match change {
                FileChange::Edit { path, edits, .. } => match by_file.iter_mut().find(|(known, _)| *known == path) {
                    Some((_, known)) => known.extend(edits),
                    None => by_file.push((path, edits)),
                },
                FileChange::Create { path, overwrite, ignore_if_exists } => {
                    if is_there(&path) {
                        if ignore_if_exists && !overwrite {
                            continue;
                        }
                        if !overwrite || path.is_dir() {
                            return Err(format!("{} already exists", path.display()));
                        }
                        self.delete(&path, done, window, cx)?;
                    }
                    self.create_folders(&path, done)?;
                    self.make_step(FileStep::Create(path), done, cx)?;
                }
                FileChange::Rename { old, new, overwrite, ignore_if_exists } => {
                    if !is_there(&old) {
                        return Err(format!("{} doesn't exist", old.display()));
                    }
                    if is_there(&new) && !crate::workbench::is_same_file(&old, &new) {
                        if ignore_if_exists && !overwrite {
                            continue;
                        }
                        if !overwrite || new.is_dir() {
                            return Err(format!("{} already exists", new.display()));
                        }
                        self.delete(&new, done, window, cx)?;
                    }
                    self.create_folders(&new, done)?;
                    for (path, _) in &mut by_file {
                        if let Some(moved) = moved(path, &old, &new) {
                            *path = moved;
                        }
                    }
                    self.make_step(FileStep::Rename { old, new }, done, cx)?;
                }
                FileChange::Delete { path, recursive, ignore_if_not_exists } => {
                    if !is_there(&path) {
                        if !ignore_if_not_exists {
                            log::warn!("{} is to be deleted, but isn't there", path.display());
                        }
                        continue;
                    }
                    let is_full = path.is_dir() && fs::read_dir(&path).map_err(at(&path))?.next().is_some();
                    if is_full && !recursive {
                        return Err(format!("{} is not empty", path.display()));
                    }
                    by_file.retain(|(edited, _)| !edited.starts_with(&path));
                    self.delete(&path, done, window, cx)?;
                }
            }
        }
        let mut found = Vec::new();
        for (path, edits) in by_file {
            let editor = self.document_editor(&path, None, window, cx).ok_or_else(|| format!("cannot open {}", path.display()))?;
            let edits = jolt_lsp::placed_edits(editor.read(cx).document().rope(), &edits);
            let edits = edits.ok_or_else(|| format!("the changes don't fit {}", path.display()))?;
            if !edits.is_empty() {
                found.push((path, editor, edits));
            }
        }
        Ok(found)
    }

    /// `findOrCreateParentDir`.
    fn create_folders(&mut self, path: &Path, done: &mut Vec<FileStep>) -> Result<(), String> {
        let missing: Vec<_> = path.ancestors().skip(1).take_while(|folder| !folder.exists()).map(Path::to_owned).collect();
        for folder in missing.into_iter().rev() {
            fs::create_dir(&folder).map_err(at(&folder))?;
            done.push(FileStep::CreateFolder(folder));
        }
        Ok(())
    }

    /// Deletes a file or folder, its unsaved texts saved first, to come back with an undo.
    fn delete(&mut self, path: &Path, done: &mut Vec<FileStep>, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        for open in self.document_paths().into_iter().filter(|open| open.starts_with(path)) {
            if !matches!(self.save_document(&open, window, cx), SaveOutcome::Saved) {
                return Err(format!("cannot save {}", open.display()));
            }
        }
        let mut kept = Vec::new();
        let is_kept = keep(path, &mut MOST_KEPT.clone(), &mut kept).map_err(at(path))?.is_some();
        self.make_step(FileStep::Delete(path.to_owned(), is_kept.then_some(kept)), done, cx)
    }

    fn make_step(&mut self, step: FileStep, done: &mut Vec<FileStep>, cx: &mut Context<Self>) -> Result<(), String> {
        self.do_step(&step, cx)?;
        done.push(step);
        Ok(())
    }

    fn do_step(&mut self, step: &FileStep, cx: &mut Context<Self>) -> Result<(), String> {
        match step {
            FileStep::Create(path) => fs::File::create_new(path).map(drop).map_err(at(path)),
            FileStep::CreateFolder(path) => fs::create_dir(path).map_err(at(path)),
            FileStep::Rename { old, new } => self.rename_file(old, new, cx).map_err(at(old)),
            FileStep::Delete(path, _) => {
                crate::dialogs::delete_files(std::slice::from_ref(path));
                if is_there(path) {
                    return Err(format!("cannot delete {}", path.display()));
                }
                self.close_missing(cx);
                Ok(())
            }
        }
    }

    fn reverse_step(&mut self, step: &FileStep, cx: &mut Context<Self>) -> Result<(), String> {
        match step {
            FileStep::Create(path) => {
                fs::remove_file(path).map_err(at(path))?;
                self.close_missing(cx);
                Ok(())
            }
            // Only if nothing else came into it.
            FileStep::CreateFolder(path) => {
                fs::remove_dir(path).unwrap_or_else(|error| log::info!("{} stays: {error}", path.display()));
                Ok(())
            }
            FileStep::Rename { old, new } => self.rename_file(new, old, cx).map_err(at(new)),
            FileStep::Delete(_, kept) => put_back(kept.as_deref().unwrap_or_default()),
        }
    }

    /// Renames or moves a file or folder, its editors and Git following it (`GitVFSListener`).
    pub(crate) fn rename_file(&mut self, old: &Path, new: &Path, cx: &mut Context<Self>) -> io::Result<()> {
        fs::rename(old, new)?;
        if let Some(repository) = new.parent().and_then(jolt_git::Repository::discover)
            && let Err(error) = repository.record_move(old, new)
        {
            log::error!("cannot record the move of {} in Git: {error}", old.display());
        }
        self.renamed(old, new, cx);
        Ok(())
    }

    /// Undoes or redoes a command that one of its files' editors came to
    /// (`UndoClientState.undoOrRedo`): asks first, or says what is in the way.
    pub(crate) fn undo_command(&mut self, id: u64, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let stack = self.commands.stack(redo);
        let Some(command) = stack.iter().find(|command| command.id == id).cloned() else {
            return log::error!("there is no command {id} to undo or redo");
        };
        let last = stack.last().filter(|last| last.id != id).cloned();
        let obstacles = self.obstacles(&command, redo, window, cx);
        let question = |command: &Command| {
            let key = if redo { "redo.command" } else { "undo.command" };
            format!("{}?", ActionTexts::message(IDE, key, &[&command.name], cx).unwrap_or_default())
        };
        if !obstacles.not_undoable.is_empty() {
            return self.report_obstacles(&command, obstacles, redo, window, cx);
        }
        let (command, text) = match last {
            // `confirmSwitchTo`: a later change of several files comes first.
            Some(last) => {
                let conflict = ActionTexts::message(IDE, "undo.conflicting.change.confirmation", &[], cx).unwrap_or_default();
                let text = format!("{conflict}\n{}", question(&last));
                (last, text)
            }
            None if !obstacles.changed.is_empty() => return self.report_obstacles(&command, obstacles, redo, window, cx),
            None if !command.asks => return self.execute(command, redo, window, cx),
            None => {
                let text = question(&command);
                (command, text)
            }
        };
        let title = if redo { "redo.dialog.title" } else { "undo.dialog.title" };
        // `Messages.showOkCancelDialog`.
        let options = jolt_ui::alert_dialog::AlertOptions {
            title: ActionTexts::message(IDE, title, &[], cx).unwrap_or_default().into(),
            message: text.into(),
            options: vec!["OK".into(), "Cancel".into()],
            default: 0,
            icon: jolt_ui::alert_dialog::AlertIcon::Question,
            do_not_ask: None,
            help: false,
        };
        let (area, handle) = (cx.weak_entity(), window.window_handle());
        let answered = move |choice, cx: &mut App| {
            if choice == Some(0) {
                cx.defer(move |cx| {
                    handle.update(cx, |_, window, cx| area.update(cx, |area, cx| area.execute(command, redo, window, cx)).ok()).ok();
                });
            }
        };
        jolt_ui::alert_dialog::AlertDialog::show(options, window, answered, cx);
    }

    /// `UndoRedo.execute`, once the user agreed.
    fn execute(&mut self, command: Command, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Nothing may have changed while the question was open.
        if self.commands.stack(redo).last().is_none_or(|last| last.id != command.id) {
            return;
        }
        let obstacles = self.obstacles(&command, redo, window, cx);
        if !obstacles.changed.is_empty() || !obstacles.not_undoable.is_empty() {
            return self.report_obstacles(&command, obstacles, redo, window, cx);
        }
        let had_focus = self.focus_handle.contains_focused(window, cx);
        let result = if redo {
            command.files.iter().try_for_each(|step| self.do_step(step, cx)).and_then(|()| self.undo_texts(&command, redo, window, cx))
        } else {
            self.undo_texts(&command, redo, window, cx)
                .and_then(|()| command.files.iter().rev().try_for_each(|step| self.reverse_step(step, cx)))
        };
        if !command.files.is_empty() {
            self.files_changed(had_focus, window, cx);
        }
        self.commands.stack(redo).pop();
        self.commands.stack(!redo).push(command);
        if let Err(error) = result {
            // `reportException`.
            let (title, text) =
                if redo { ("cannot.redo.title", "cannot.redo.message") } else { ("cannot.undo.title", "cannot.undo.message") };
            let message = |key: &str| ActionTexts::message(IDE, key, &[], cx).unwrap_or_default();
            let options = jolt_ui::alert_dialog::AlertOptions {
                title: message(title).into(),
                message: format!("{}.\n{error}", message(text)).into(),
                options: vec!["OK".into()],
                default: 0,
                icon: jolt_ui::alert_dialog::AlertIcon::Error,
                do_not_ask: None,
                help: false,
            };
            jolt_ui::alert_dialog::AlertDialog::show(options, window, |_, _| {}, cx);
        }
        cx.notify();
    }

    fn undo_texts(&mut self, command: &Command, redo: bool, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        for text in &command.texts {
            let editor = self.document_editor(&text.path, None, window, cx);
            let is_ready = editor.is_some_and(|editor| {
                editor.update(cx, |editor, cx| {
                    let is_ready = editor.last_command(redo) == Some(command.id)
                        || editor.restore_command(command.id, &text.before, &text.after, redo);
                    if is_ready {
                        editor.undo_or_redo(redo, cx);
                    }
                    is_ready
                })
            });
            if !is_ready {
                return Err(format!("{} has changed", text.path.display()));
            }
            self.sync_mirrors(&text.path, cx);
        }
        Ok(())
    }

    /// Gives the file's other editors the history of the first, which a change of its text does too.
    fn sync_mirrors(&self, path: &Path, cx: &mut Context<Self>) {
        let (Some(tab), Some(editor)) = (self.entry(path), self.cached_editor(path)) else { return };
        for mirror in tab.mirrors.values() {
            if let TabContent::Editor(mirror) = mirror {
                mirror.update(cx, |mirror, cx| mirror.sync_document(&editor, cx));
            }
        }
    }

    fn obstacles(&mut self, command: &Command, redo: bool, window: &mut Window, cx: &mut Context<Self>) -> Obstacles {
        let mut found = Obstacles::default();
        for text in &command.texts {
            // Where the file is now; one still to be made has its text to come.
            let path = match redo {
                true => command.files.iter().rev().try_fold(text.path.clone(), |path, step| step.before(path)),
                false => Some(text.path.clone()),
            };
            let Some(path) = path else { continue };
            let is_ready = path.exists()
                && self.document_editor(&path, None, window, cx).is_some_and(|editor| {
                    let editor = editor.read(cx);
                    let expected = if redo { &text.before } else { &text.after };
                    editor.last_command(redo) == Some(command.id) || !editor.has_history() && editor.document().same_text(expected)
                });
            if !is_ready {
                found.changed.push(path);
            }
        }
        // What the steps find on disk, those before them having been made.
        let (mut made, mut gone) = (Vec::new(), Vec::new());
        let steps: Vec<_> = if redo { command.files.iter().collect() } else { command.files.iter().rev().collect() };
        for step in steps {
            let (needed, free) = match step {
                FileStep::CreateFolder(path) => {
                    if redo {
                        (None, Some(path))
                    } else {
                        (None, None)
                    }
                }
                FileStep::Create(path) => {
                    let has_text = command.texts.iter().any(|text| text.path == *path);
                    if !redo && !has_text && fs::metadata(path).is_ok_and(|metadata| metadata.len() > 0) {
                        found.changed.push(path.clone());
                    }
                    if redo { (None, Some(path)) } else { (Some(path), None) }
                }
                FileStep::Rename { old, new } => {
                    let (from, to) = if redo { (old, new) } else { (new, old) };
                    (Some(from), Some(to).filter(|to| !crate::workbench::is_same_file(from, to)))
                }
                FileStep::Delete(path, kept) => {
                    if !redo && kept.is_none() {
                        found.not_undoable.push(path.clone());
                    }
                    if redo { (Some(path), None) } else { (None, Some(path)) }
                }
            };
            if let Some(path) = needed.filter(|path| !is_there(path) && !made.iter().any(|made| path.starts_with(made))) {
                found.changed.push(path.clone());
            }
            if let Some(path) = free.filter(|path| is_there(path) && !gone.iter().any(|gone| path.starts_with(gone))) {
                found.changed.push(path.clone());
            }
            gone.extend(needed);
            made.extend(free);
        }
        found.changed.dedup();
        found
    }

    /// `UndoProblemReport`.
    fn report_obstacles(&self, command: &Command, obstacles: Obstacles, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Obstacles { changed, not_undoable } = obstacles;
        let (text, files) = if not_undoable.is_empty() {
            (ActionTexts::message(IDE, "cannot.undo.error.other.affected.files.changed.message", &[], cx), changed)
        } else {
            let key = if redo { "redo.command" } else { "undo.command" };
            let name = ActionTexts::message(IDE, key, &[&command.name], cx).unwrap_or_default();
            (ActionTexts::message(IDE, "cannot.undo.error.contains.nonundoable.changes.message", &[&name], cx), not_undoable)
        };
        let area = cx.weak_entity();
        crate::cannot_undo_dialog::show(&text.unwrap_or_default(), files, area, window, cx);
    }

    /// The commands that `path` was a part of can't be redone once something else changed its text
    /// (`UndoRedoStacksHolder.clearStacks`).
    pub(super) fn drop_lost_redos(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.commands.redo.is_empty() {
            return;
        }
        let Some(editor) = self.cached_editor(path) else { return };
        let is_lost = |command: &Command| {
            let before = |text: &TextStep| command.files.iter().rev().try_fold(text.path.clone(), |path, step| step.before(path));
            command.texts.iter().any(|text| before(text).as_deref() == Some(path)) && !editor.read(cx).may_redo_command(command.id)
        };
        let Some(lost) = self.commands.redo.iter().rposition(is_lost) else { return };
        // Those below it can't come before it.
        for command in self.commands.redo.drain(..=lost).collect::<Vec<_>>() {
            self.forget_redo(&command, cx);
        }
    }

    fn forget_redo(&mut self, command: &Command, cx: &mut Context<Self>) {
        for content in self.tabs.iter().chain(&self.documents).flat_map(|tab| std::iter::once(&tab.content).chain(tab.mirrors.values())) {
            if let TabContent::Editor(editor) = content {
                editor.update(cx, |editor, _| editor.forget_redo(command.id));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_deleted_comes_back() {
        let root = std::env::temp_dir().join(format!("jolt-commands-{}", std::process::id()));
        let folder = root.join("a");
        fs::create_dir_all(folder.join("b")).unwrap();
        fs::write(folder.join("b/one"), "1").unwrap();
        fs::write(folder.join("two"), [0, 255]).unwrap();
        let mut kept = Vec::new();
        assert!(keep(&folder, &mut 3, &mut kept).unwrap().is_some());
        assert!(keep(&folder, &mut 2, &mut Vec::new()).unwrap().is_none());
        fs::remove_dir_all(&folder).unwrap();
        put_back(&kept).unwrap();
        assert_eq!(fs::read(folder.join("b/one")).unwrap(), b"1");
        assert_eq!(fs::read(folder.join("two")).unwrap(), [0, 255]);
        // Not over what is there now.
        assert!(put_back(&kept).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn paths_follow_the_steps() {
        let path = |text: &str| PathBuf::from(text);
        let steps = [FileStep::Rename { old: path("/a"), new: path("/b") }, FileStep::Create(path("/b/new"))];
        let before = |of: &str| steps.iter().rev().try_fold(path(of), |path, step| step.before(path));
        assert_eq!(before("/b/x"), Some(path("/a/x")));
        assert_eq!(before("/b"), Some(path("/a")));
        assert_eq!(before("/bc"), Some(path("/bc")));
        assert_eq!(before("/b/new"), None);
    }
}
