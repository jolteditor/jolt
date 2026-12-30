// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/undo/src/com/intellij/openapi/command/impl/UndoClientState.java
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedo.java
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedoStacksHolder.java
// - platform/undo/src/com/intellij/openapi/command/impl/DefaultUndoReportHandler.java
// - platform/lvcs-impl/src/com/intellij/openapi/command/impl/FileUndoProvider.java
// - platform/platform-impl/src/com/intellij/ide/actions/UndoRedoAction.java
// - platform/lsp/src/api/customization/LspIntentionAction.kt

//! Changes of several files, or of the files themselves, that are one step to undo (a global
//! `UndoableGroup`). The files' editors keep their own edits, each naming its command.

use std::fs;
use std::io;
use std::sync::Arc;

use jolt_editor::Document;
use jolt_lsp::{FileChange, FileEdit};
use jolt_protocol::{ContentHash, FileSaved};
use jolt_ui::popup_menu::ActionTexts;

use super::disk;
use super::files::Stored;
use super::staged_documents::Staged;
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
    file: Stored,
    before: Arc<Document>,
    after: Arc<Document>,
}

#[derive(Clone)]
pub(crate) enum FileStep {
    /// A file with a text.
    Create(PathBuf, String),
    CreateFolder(PathBuf),
    Rename {
        old: PathBuf,
        new: PathBuf,
    },
    /// With what there was; none if it was too much to keep.
    Delete(PathBuf, Option<Vec<Kept>>),
    /// A file's copy, and what it was like when it was made.
    Copy {
        from: PathBuf,
        to: PathBuf,
        made: std::cell::Cell<Option<Stamp>>,
    },
    Encoding(super::encodings::EncodingChange),
    /// Other contents for a file, and those it had, if they weren't too much to keep.
    Write {
        path: PathBuf,
        before: Option<Arc<[u8]>>,
        after: Arc<[u8]>,
    },
    /// A file or link where there was nothing, just as it is given.
    Make(PathBuf, Contents),
    /// Whether a file can be run, which was the other way round.
    Executable(PathBuf, bool),
}

/// What a file or link has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Contents {
    File(Arc<[u8]>),
    /// Where it leads.
    Link(PathBuf),
}

impl Contents {
    /// Whether they are what is at the path.
    fn are_at(&self, path: &Path) -> bool {
        match self {
            Self::File(bytes) => fs::read(path).is_ok_and(|now| now[..] == bytes[..]),
            Self::Link(target) => fs::read_link(path).is_ok_and(|now| now == *target),
        }
    }

    fn make(&self, path: &Path) -> io::Result<()> {
        match self {
            Self::File(bytes) => fs::File::create_new(path).and_then(|mut file| io::Write::write_all(&mut file, bytes)),
            Self::Link(target) => make_link(target, path),
        }
    }
}

fn make_link(target: &Path, path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, path);
    #[cfg(not(unix))]
    std::os::windows::fs::symlink_file(target, path)
}

/// `File.setExecutable`; elsewhere files have no such mode.
fn set_executable(path: &Path, executable: bool) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut permissions = fs::metadata(path)?.permissions();
        let mode = permissions.mode();
        // For those who may read it.
        permissions.set_mode(if executable { mode | (mode & 0o444) >> 2 } else { mode & !0o111 });
        fs::set_permissions(path, permissions)?;
    }
    #[cfg(not(unix))]
    let _ = (path, executable);
    Ok(())
}

/// Changes a document's text.
pub(super) type TextChange = Box<dyn FnOnce(&mut Editor, &mut Context<Editor>)>;

/// A file's size and when it was changed.
type Stamp = (u64, std::time::SystemTime);

fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

/// A deleted file or folder.
#[derive(Clone)]
pub(crate) struct Kept {
    path: PathBuf,
    content: Content,
    permissions: Option<fs::Permissions>,
}

impl Kept {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_folder(&self) -> bool {
        matches!(self.content, Content::Folder)
    }
}

#[derive(Clone)]
enum Content {
    Folder,
    File(Vec<u8>),
    Link(PathBuf),
}

/// What stands in the way of undoing or redoing a command.
#[derive(Default)]
struct Obstacles {
    /// Files changed since (`collectClashingActions`).
    changed: Vec<Stored>,
    /// Files of which too little is known (`isUndoable`).
    not_undoable: Vec<PathBuf>,
}

fn at<E: std::fmt::Display>(path: &Path) -> impl FnOnce(E) -> String {
    move |error| format!("{}: {error}", path.display())
}

/// Whether there is something at the path, a broken link too.
fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// `path` after `from` became `to`, if it was in it.
pub(super) fn moved(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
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
            Content::Link(target) => make_link(target, path),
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
    /// Copies a file to where there is none.
    pub(crate) fn copy(from: &Path, to: &Path) -> Result<Self, String> {
        let step = Self::Copy { from: from.to_owned(), to: to.to_owned(), made: Default::default() };
        step.make_copy()?;
        Ok(step)
    }

    fn make_copy(&self) -> Result<(), String> {
        let Self::Copy { from, to, made } = self else { return Ok(()) };
        if is_there(to) {
            return Err(format!("{} already exists", to.display()));
        }
        fs::copy(from, to).map_err(at(from))?;
        made.set(stamp(to));
        Ok(())
    }

    pub(crate) fn create_folder(path: &Path) -> Result<Self, String> {
        fs::create_dir(path).map_err(at(path))?;
        Ok(Self::CreateFolder(path.to_owned()))
    }

    /// Deletes a file or folder that isn't open.
    pub(crate) fn delete(path: &Path) -> Result<Self, String> {
        let mut kept = Vec::new();
        let is_kept = keep(path, &mut MOST_KEPT.clone(), &mut kept).map_err(at(path))?.is_some();
        crate::dialogs::delete_files(&[path.to_owned()]);
        if is_there(path) {
            return Err(format!("cannot delete {}", path.display()));
        }
        Ok(Self::Delete(path.to_owned(), is_kept.then_some(kept)))
    }

    /// Takes a file away for another in its place. It goes to the trash only if undoing couldn't bring it back.
    pub(crate) fn make_room(path: &Path) -> Result<Self, String> {
        let mut kept = Vec::new();
        if keep(path, &mut MOST_KEPT.clone(), &mut kept).map_err(at(path))?.is_none() {
            return Self::delete(path);
        }
        fs::remove_file(path).map_err(at(path))?;
        Ok(Self::Delete(path.to_owned(), Some(kept)))
    }

    /// Whether the step made the file at `path`, as it is now, or moved it there.
    fn leads_to(&self, path: &Path) -> bool {
        match self {
            Self::Create(new, text) => new == path && fs::metadata(new).is_ok_and(|metadata| metadata.len() == text.len() as u64),
            Self::Copy { to, made, .. } => to == path && stamp(to) == made.get(),
            Self::Rename { new, .. } => path.starts_with(new),
            Self::Write { path: written, after, .. } => written == path && fs::read(path).is_ok_and(|now| now[..] == after[..]),
            Self::Make(new, contents) => new == path && contents.are_at(path),
            Self::CreateFolder(_) | Self::Delete(..) | Self::Encoding(_) | Self::Executable(..) => false,
        }
    }

    /// The text that the file at `path` had before the step wrote another into it.
    fn text_before(&self, path: &Path) -> Option<Arc<Document>> {
        match self {
            Self::Write { path: written, before: Some(before), .. } if written == path => {
                match jolt_editor::document::opened(before, path) {
                    jolt_editor::document::Opened::Text(text) => Some(text),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Where a file that is at `path` after the step was before it; none if it wasn't there.
    fn before(&self, path: PathBuf) -> Option<PathBuf> {
        match self {
            Self::Create(new, _) | Self::Copy { to: new, .. } | Self::Make(new, _) if *new == path => None,
            Self::Rename { old, new } => Some(moved(&path, new, old).unwrap_or(path)),
            _ => Some(path),
        }
    }

    /// The same for a file's text, of which git's index has another.
    fn stored_before(&self, file: Stored) -> Option<Stored> {
        match file {
            Stored::Disk(path) => self.before(path).map(Stored::Disk),
            Stored::Index(_) => Some(file),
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
            let events = if edits.is_ok() { FileEvents::of(&files) } else { FileEvents::default() };
            self.files_changed(events, had_focus, window, cx);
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

    /// Replaces parts of files, each at its place in the text that it is given for, as one step to undo; gives the files that
    /// have another text by now, which stay as they are.
    #[allow(clippy::type_complexity)]
    pub(crate) fn edit_files(
        &mut self,
        name: &str,
        files: Vec<(PathBuf, Arc<Document>, Vec<(std::ops::Range<usize>, String)>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<PathBuf> {
        let (mut edits, mut missed) = (Vec::new(), Vec::new());
        for (path, text, replaced) in files {
            match self.document_editor(&path, super::disk::Read::text(text.clone()), window, cx) {
                Some(editor) if editor.read(cx).document().same_text(&text) => edits.push((path, editor, replaced)),
                _ => missed.push(path),
            }
        }
        if !edits.is_empty() {
            self.run_command(name, false, Vec::new(), edits, None, cx);
        }
        missed
    }

    /// Has what was done to files already as one step to undo.
    pub(crate) fn add_command(&mut self, name: &str, steps: Vec<FileStep>, window: &mut Window, cx: &mut Context<Self>) {
        if steps.is_empty() {
            return;
        }
        let had_focus = self.focus_handle.contains_focused(window, cx);
        let replaced = |step: &FileStep| match step {
            FileStep::Copy { to, .. } => Some(to.clone()),
            _ => None,
        };
        let replaced: Vec<_> = steps.iter().filter_map(replaced).filter(|path| self.entry(path).is_some()).collect();
        self.reload(&replaced, window, cx);
        self.files_changed(FileEvents::of(&steps), had_focus, window, cx);
        self.run_command(name, true, steps, Vec::new(), None, cx);
    }

    /// A closed editor's focus goes to the one shown instead.
    pub(super) fn files_changed(&mut self, events: FileEvents, had_focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        if had_focus {
            self.focus_active(window, cx);
        }
        cx.emit(EditorAreaEvent::FilesChanged(events));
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
        let used = self.used_document(cx);
        let changes = edits.into_iter().map(|(path, editor, edits)| {
            let live = live.as_ref().filter(|(of, ..)| *of == path).map(|(_, index, snippet)| (*index, snippet.clone()));
            let change: TextChange = Box::new(move |editor, cx| {
                editor.replace_ranges_with_snippet(&edits, live.as_ref().map(|(index, snippet)| (*index, &**snippet)), cx);
            });
            (Stored::Disk(path), editor, change)
        });
        self.run_command_in(used, name, asks, files, changes.collect(), cx);
    }

    /// The text of the editor in use (`CommandBuilder.originalDocument`).
    fn used_document(&self, cx: &App) -> Option<Stored> {
        let tab = self.tabs.get(self.active?)?;
        match &tab.content {
            TabContent::Editor(_) => Some(Stored::Disk(tab.path.clone())),
            TabContent::Diff(diff) => self.stored_of(&diff.view.read(cx).viewer().read(cx).current_source()?),
            TabContent::Loading(_) | TabContent::Notice(_) | TabContent::Log(_) => None,
        }
    }

    /// Where the text is stored that `editor` has the document of.
    fn stored_of(&self, editor: &Entity<Editor>) -> Option<Stored> {
        let has = |tab: &&EditorTab| matches!(&tab.content, TabContent::Editor(own) if own == editor);
        let on_disk = self.tabs.iter().chain(&self.documents).find(has).map(|tab| Stored::Disk(tab.path.clone()));
        on_disk.or_else(|| self.staged_path_of(editor).map(Stored::Index))
    }

    /// The editor whose document and history are those of the text, if it has any.
    fn cached_document(&self, file: &Stored) -> Option<Entity<Editor>> {
        match file {
            Stored::Disk(path) => self.cached_editor(path),
            Stored::Index(path) => self.cached_staged(path),
        }
    }

    /// The same, read when it has none.
    pub(super) fn document_of(&mut self, file: &Stored, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<Editor>> {
        match file {
            Stored::Disk(path) => self.document_here(path, window, cx),
            Stored::Index(path) => self.cached_staged(path).or_else(|| {
                let repository = crate::git::Repository::discover(path.parent()?, cx)?;
                let staged = cx.foreground_executor().block_on(Staged::read_now(&repository, path));
                self.staged_editor(staged.ok()??, window, cx)
            }),
        }
    }

    /// Replaces parts of the document of `editor` while the one of `beside` is in use: a comparison's other side.
    pub(super) fn replace_beside(
        &mut self,
        editor: &Entity<Editor>,
        beside: &gpui::WeakEntity<Editor>,
        name: Option<SharedString>,
        edits: Vec<(std::ops::Range<usize>, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.stored_of(editor) else { return };
        let used = beside.upgrade().and_then(|beside| self.stored_of(&beside));
        let change: TextChange = Box::new(move |editor, cx| editor.replace_ranges_with_snippet(&edits, None, cx));
        self.run_command_in(used, &name.unwrap_or_default(), true, Vec::new(), vec![(file, editor.clone(), change)], cx);
    }

    /// Gives the command's number if it is one to undo here, not just in an editor.
    pub(super) fn run_command_in(
        &mut self,
        used: Option<Stored>,
        name: &str,
        asks: bool,
        files: Vec<FileStep>,
        edits: Vec<(Stored, Entity<Editor>, TextChange)>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        self.commands.last_id += 1;
        let id = self.commands.last_id;
        // `CommandBuilder.originalDocument`: the editor in use has the command to undo too, whatever it changes.
        // `affectsMultiplePhysical`, or a `GlobalUndoableAction`.
        let is_elsewhere = |(file, ..): &(Stored, _, _)| used.as_ref().is_some_and(|used| used != file);
        let is_global = !files.is_empty() || edits.len() > 1 || edits.iter().any(is_elsewhere);
        let mut texts = Vec::new();
        for (file, editor, change) in edits {
            editor.update(cx, |editor, cx| {
                let before = editor.document().clone();
                if !is_global {
                    editor.in_named_command(Some(name.to_owned().into()), |editor| change(editor, cx));
                } else if editor.in_command(id, |editor| change(editor, cx)) {
                    texts.push(TextStep { file, before, after: editor.document().clone() });
                }
            });
        }
        let is_kept = is_global && !(files.is_empty() && texts.is_empty());
        if is_kept {
            for command in std::mem::take(&mut self.commands.redo) {
                self.forget_redo(&command, cx);
            }
            let staged = used.iter().filter(|used| matches!(used, Stored::Index(_))).cloned();
            for file in self.document_paths().into_iter().map(Stored::Disk).chain(staged) {
                let is_of_step = |step: &FileStep| match (step, &file) {
                    (
                        FileStep::Create(new, _) | FileStep::Rename { new, .. } | FileStep::Copy { to: new, .. } | FileStep::Make(new, _),
                        Stored::Disk(path),
                    ) => path.starts_with(new),
                    (FileStep::Encoding(change), Stored::Disk(path)) => *path == change.path,
                    _ => false,
                };
                if !files.iter().any(is_of_step) && used.as_ref() != Some(&file) || texts.iter().any(|text| text.file == file) {
                    continue;
                }
                if let Some(editor) = self.cached_document(&file) {
                    let text = editor.update(cx, |editor, cx| {
                        editor.mention_command(id, cx);
                        editor.document().clone()
                    });
                    self.sync_mirrors(&file, cx);
                    texts.push(TextStep { file, before: text.clone(), after: text });
                }
            }
            self.commands.undo.push(Command { id, name: name.to_owned(), asks, files, texts });
        }
        cx.notify();
        is_kept.then_some(id)
    }

    /// Tells a file's editor, made after them, of the commands to undo there: those that changed, made or moved the file.
    pub(super) fn recall_commands(&mut self, file: &Stored, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        if self.commands.undo.is_empty() || editor.read(cx).has_history() {
            return;
        }
        let text = editor.read(cx).document().clone();
        let mut recalled = Vec::new();
        let mut at = file.clone();
        for command in self.commands.undo.iter_mut().rev() {
            if let Some(step) = command.texts.iter().find(|step| step.file == at) {
                recalled.push((command.id, step.before.clone(), step.after.clone()));
            } else if matches!(&at, Stored::Disk(path) if command.files.iter().rev().any(|step| step.leads_to(path))) {
                // As if it had been open then.
                let text = recalled.last().map_or(&text, |(_, before, _)| before).clone();
                let written = command.files.iter().find_map(|step| step.text_before(at.path()));
                let before = written.unwrap_or_else(|| text.clone());
                command.texts.push(TextStep { file: at.clone(), before: before.clone(), after: text.clone() });
                recalled.push((command.id, before, text));
            }
            match command.files.iter().rev().try_fold(at, |file, step| step.stored_before(file)) {
                Some(before) => at = before,
                None => break,
            }
        }
        editor.update(cx, |editor, _| editor.recall_commands(&recalled));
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
                    self.make_step(FileStep::Create(path, String::new()), done, cx)?;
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
            let editor = self.document_here(&path, window, cx).ok_or_else(|| format!("cannot open {}", path.display()))?;
            let edits = jolt_lsp::placed_edits(editor.read(cx).document().rope(), &edits);
            let edits = edits.ok_or_else(|| format!("the changes don't fit {}", path.display()))?;
            if !edits.is_empty() {
                found.push((path, editor, edits));
            }
        }
        Ok(found)
    }

    /// Makes an empty file or a folder, and the folders missing on the way to it, as one step to undo (`CreateFileAction`,
    /// `CreateDirectoryOrPackageHandler`).
    pub(crate) fn create(
        &mut self,
        name: &str,
        path: &Path,
        is_folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let path = path.to_owned();
        self.create_step(name, if is_folder { FileStep::CreateFolder(path) } else { FileStep::Create(path, String::new()) }, window, cx)
    }

    /// The same for a file with a text.
    pub(super) fn create_file(
        &mut self,
        name: &str,
        path: &Path,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.create_step(name, FileStep::Create(path.to_owned(), text), window, cx)
    }

    fn create_step(&mut self, name: &str, step: FileStep, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let (FileStep::Create(path, _) | FileStep::CreateFolder(path)) = &step else { return Ok(()) };
        let mut done = Vec::new();
        let made = self.create_folders(&path.clone(), &mut done).and_then(|()| self.make_step(step, &mut done, cx));
        self.add_command(name, done, window, cx);
        made
    }

    /// Renames files, in the project or not, as one step to undo without a question, up to one that can't be.
    pub(super) fn rename_files(
        &mut self,
        name: &str,
        files: Vec<(PathBuf, PathBuf)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (done, renamed) = self.relocate_files(files, window, cx);
        if !done.is_empty() {
            self.run_command(name, false, done, Vec::new(), None, cx);
        }
        renamed
    }

    /// Renames or moves files up to one that can't be, with nothing to undo.
    pub(crate) fn relocate_files(
        &mut self,
        files: Vec<(PathBuf, PathBuf)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<FileStep>, Result<(), String>) {
        let mut done = Vec::new();
        let had_focus = self.focus_handle.contains_focused(window, cx);
        let renamed = files.into_iter().try_for_each(|(old, new)| self.make_step(FileStep::Rename { old, new }, &mut done, cx));
        if !done.is_empty() {
            self.files_changed(FileEvents::of(&done), had_focus, window, cx);
        }
        (done, renamed)
    }

    /// Deletes files and folders as one step to undo (`DeleteHandler.deleteInCommand`), up to one that can't be.
    pub(crate) fn delete_files(
        &mut self,
        name: &str,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), (PathBuf, String)> {
        let had_focus = self.focus_handle.contains_focused(window, cx);
        let mut done = Vec::new();
        let deleted = paths.iter().try_for_each(|path| self.delete(path, &mut done, window, cx).map_err(|error| (path.to_owned(), error)));
        if !done.is_empty() {
            self.files_changed(FileEvents::of(&done), had_focus, window, cx);
            self.run_command(name, true, done, Vec::new(), None, cx);
        }
        deleted
    }

    /// `findOrCreateParentDir`.
    pub(super) fn create_folders(&mut self, path: &Path, done: &mut Vec<FileStep>) -> Result<(), String> {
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
            if !self.save_here(&open, window, cx) {
                return Err(format!("cannot save {}", open.display()));
            }
        }
        let mut kept = Vec::new();
        let is_kept = keep(path, &mut MOST_KEPT.clone(), &mut kept).map_err(at(path))?.is_some();
        self.make_step(FileStep::Delete(path.to_owned(), is_kept.then_some(kept)), done, cx)
    }

    pub(super) fn make_step(&mut self, step: FileStep, done: &mut Vec<FileStep>, cx: &mut Context<Self>) -> Result<(), String> {
        self.do_step(&step, cx)?;
        done.push(step);
        Ok(())
    }

    fn do_step(&mut self, step: &FileStep, cx: &mut Context<Self>) -> Result<(), String> {
        match step {
            FileStep::Create(path, text) => {
                crate::encodings::creating(&self.root, path);
                let bytes = crate::encodings::of_new_file(path, text);
                let made = fs::File::create_new(path).and_then(|mut file| io::Write::write_all(&mut file, &bytes));
                made.map_err(at(path))
            }
            FileStep::CreateFolder(path) => fs::create_dir(path).map_err(at(path)),
            FileStep::Copy { .. } => step.make_copy(),
            // `execute_writable` changes it once everything else is done.
            FileStep::Encoding(_) => Ok(()),
            FileStep::Write { path, before, after } => self.write_over(path, before.as_deref(), after, cx),
            FileStep::Make(path, contents) => contents.make(path).map_err(at(path)),
            FileStep::Executable(path, executable) => set_executable(path, *executable).map_err(at(path)),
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

    /// Replaces what a file has. `known` is that, if it is known.
    fn write_over(&self, path: &Path, known: Option<&[u8]>, bytes: &[u8], cx: &mut Context<Self>) -> Result<(), String> {
        let is_small = |bytes: &[u8]| bytes.len() as u64 <= jolt_editor::document::CONTENT_LOAD_LIMIT;
        let Some(known) = known.filter(|known| is_small(known) && is_small(bytes)) else {
            return fs::write(path, bytes).map_err(at(path));
        };
        let expected = Some(ContentHash::of(known));
        let file = disk::ToSave { path: path.to_owned(), expected, content: bytes.to_vec() };
        let saved = disk::save(&self.root, vec![file], cx);
        match cx.foreground_executor().block_on(saved).pop() {
            Some(FileSaved::Saved(_)) => Ok(()),
            Some(FileSaved::Changed(_)) => Err(format!("{} has changed", path.display())),
            Some(FileSaved::Failed(error)) => Err(at(path)(error)),
            None => Err(at(path)("No answer from the project's worker")),
        }
    }

    fn reverse_step(&mut self, step: &FileStep, cx: &mut Context<Self>) -> Result<(), String> {
        match step {
            FileStep::Create(path, _) | FileStep::Copy { to: path, .. } | FileStep::Make(path, _) => {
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
            FileStep::Write { path, before: Some(before), after } => self.write_over(path, Some(after), before, cx),
            FileStep::Executable(path, executable) => set_executable(path, !executable).map_err(at(path)),
            FileStep::Encoding(_) | FileStep::Write { before: None, .. } => Ok(()),
        }
    }

    /// Renames or moves a file or folder, its editors following it.
    fn rename_file(&mut self, old: &Path, new: &Path, cx: &mut Context<Self>) -> io::Result<()> {
        fs::rename(old, new)?;
        self.renamed(old, new, cx);
        Ok(())
    }

    /// The name of the command that undoing or redoing comes to: the last one, or in an editor the last thing done there, if that is
    /// one (`UndoRedoStacksHolder.getLastAction`).
    pub(crate) fn command_to_undo(&self, redo: bool, in_editor: bool, cx: &App) -> Option<String> {
        let stack = if redo { &self.commands.redo } else { &self.commands.undo };
        let content = self.active.filter(|_| in_editor).and_then(|active| self.tabs.get(active)).map(|tab| &tab.content);
        let editor = match content {
            Some(TabContent::Editor(editor)) => Some(editor),
            Some(TabContent::Diff(diff)) => Some(diff.view.read(cx).viewer().read(cx).undo_side()),
            Some(TabContent::Loading(_) | TabContent::Notice(_) | TabContent::Log(_)) | None => None,
        };
        let command = if let Some(editor) = editor {
            let editor = editor.read(cx);
            let Some(id) = editor.last_command(redo) else { return editor.step_name(redo, cx).map(String::from) };
            stack.iter().find(|command| command.id == id)
        } else {
            stack.last()
        };
        command.map(|command| command.name.clone()).filter(|name| !name.is_empty())
    }

    /// Undoes or redoes the last command, without an editor in use; whether there is one.
    pub(crate) fn undo_last_command(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.commands.stack(redo).last().map(|command| command.id) else { return false };
        self.undo_command(id, redo, None, window, cx);
        true
    }

    /// Undoes or redoes a command that one of its files' editors came to
    /// (`UndoClientState.undoOrRedo`): asks first, or says what is in the way.
    pub(crate) fn undo_command(
        &mut self,
        id: u64,
        redo: bool,
        editor: Option<&Entity<Editor>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stack = self.commands.stack(redo);
        let Some(command) = stack.iter().find(|command| command.id == id).cloned() else {
            return log::error!("there is no command {id} to undo or redo");
        };
        let last = stack.last().filter(|last| last.id != id).cloned();
        let used = editor.and_then(|editor| self.stored_of(editor).or_else(|| self.used_document(cx)));
        let obstacles = self.obstacles(&command, redo, used.as_ref(), window, cx);
        let question = |command: &Command| jolt_editor::undo_question(&command.name, redo, cx);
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
            None if !command.asks => {
                if editor.is_none_or(|editor| !editor.update(cx, |editor, cx| editor.take_carets_back(redo, cx))) {
                    self.execute(command, redo, used, window, cx);
                }
                return;
            }
            None => {
                let text = question(&command);
                (command, text)
            }
        };
        let (area, handle) = (cx.weak_entity(), window.window_handle());
        let execute = move |cx: &mut App| {
            handle.update(cx, |_, window, cx| area.update(cx, |area, cx| area.execute(command, redo, used, window, cx)).ok()).ok();
        };
        jolt_editor::confirm_undo(text, redo, execute, window, cx);
    }

    /// `UndoRedo.execute`, once the user agreed.
    fn execute(&mut self, command: Command, redo: bool, used: Option<Stored>, window: &mut Window, cx: &mut Context<Self>) {
        // Nothing may have changed while the question was open.
        if self.commands.stack(redo).last().is_none_or(|last| last.id != command.id) {
            return;
        }
        let obstacles = self.obstacles(&command, redo, used.as_ref(), window, cx);
        if !obstacles.changed.is_empty() || !obstacles.not_undoable.is_empty() {
            return self.report_obstacles(&command, obstacles, redo, window, cx);
        }
        // `collectReadOnlyAffectedFiles`.
        let on_disk = |text: &TextStep| matches!(text.file, Stored::Disk(_)).then(|| text.file.path().to_owned());
        let paths = command.texts.iter().filter_map(on_disk).collect();
        let execute = move |this: &mut Self, answer: Result<(), String>, window: &mut Window, cx: &mut Context<Self>| {
            if answer.is_ok() {
                this.execute_writable(command, redo, window, cx);
            }
        };
        self.read_only_handler(cx.weak_entity()).ensure_writable(paths, self, execute, window, cx);
    }

    fn execute_writable(&mut self, command: Command, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let had_focus = self.focus_handle.contains_focused(window, cx);
        let (result, events) = self.repeat(&command, redo, window, cx);
        if !command.files.is_empty() {
            self.files_changed(events, had_focus, window, cx);
        }
        self.commands.stack(redo).pop();
        self.commands.stack(!redo).push(command.clone());
        for step in &command.files {
            if let FileStep::Encoding(change) = step {
                self.repeat_encoding_change(change, redo, window, cx);
            }
        }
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
                help: None,
            };
            jolt_ui::alert_dialog::AlertDialog::show(options, window, |_, _| {}, cx);
        }
        cx.notify();
    }

    /// Undoes or redoes the last command without the question.
    #[cfg(test)]
    pub(super) fn repeat_last(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let command = self.commands.stack(redo).last().expect("a command").clone();
        self.execute_writable(command, redo, window, cx);
    }

    /// Takes back all that the last command did, which is as if it had never been then.
    pub(super) fn take_back(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let Some(command) = self.commands.undo.pop_if(|last| last.id == id) else {
            return Err("something else has changed since".into());
        };
        let had_focus = self.focus_handle.contains_focused(window, cx);
        let (result, _) = self.repeat(&command, false, window, cx);
        self.forget_redo(&command, cx);
        for text in &command.texts {
            if let Stored::Disk(path) = &text.file {
                self.save_now(path, window, cx);
            }
        }
        self.files_changed(FileEvents::default(), had_focus, window, cx);
        cx.notify();
        result
    }

    /// Does everything again, or takes it back, and tells what that did to files.
    fn repeat(&mut self, command: &Command, redo: bool, window: &mut Window, cx: &mut Context<Self>) -> (Result<(), String>, FileEvents) {
        let (files, mut done) = (&command.files, 0);
        let result = if redo {
            let mut redone = files.iter().map(|step| self.do_step(step, cx)).inspect(|step| done += usize::from(step.is_ok()));
            redone.try_for_each(|step| step).and_then(|()| self.undo_texts(command, redo, window, cx))
        } else {
            self.undo_texts(command, redo, window, cx).and_then(|()| {
                let mut undone =
                    files.iter().rev().map(|step| self.reverse_step(step, cx)).inspect(|step| done += usize::from(step.is_ok()));
                undone.try_for_each(|step| step)
            })
        };
        // The documents have the text already, but not how the file has it.
        for (index, step) in files.iter().enumerate() {
            let FileStep::Write { path, .. } = step else { continue };
            // It may have been moved before that.
            let moves = if redo { &[][..] } else { &files[..index] };
            let place = moves.iter().rev().try_fold(path.clone(), |path, step| step.before(path));
            if let Some(path) = place.filter(|path| self.entry(path).is_some()) {
                self.replace(&path, window, cx);
            }
        }
        (result, if redo { FileEvents::of(&files[..done]) } else { FileEvents::of_undoing(&files[files.len() - done..]) })
    }

    fn undo_texts(&mut self, command: &Command, redo: bool, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        for text in &command.texts {
            let editor = self.document_of(&text.file, window, cx);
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
                return Err(format!("{} has changed", text.file.presentable_url(cx)));
            }
            self.sync_mirrors(&text.file, cx);
        }
        Ok(())
    }

    /// Gives the file's other editors the history of the first, which a change of its text does too.
    fn sync_mirrors(&self, file: &Stored, cx: &mut Context<Self>) {
        let Stored::Disk(path) = file else { return };
        let (Some(tab), Some(editor)) = (self.entry(path), self.cached_editor(path)) else { return };
        for mirror in tab.mirrors.values() {
            if let TabContent::Editor(mirror) = mirror {
                mirror.update(cx, |mirror, cx| mirror.sync_document(&editor, cx));
            }
        }
    }

    /// `used`: the file that it is undone from.
    fn obstacles(
        &mut self,
        command: &Command,
        redo: bool,
        used: Option<&Stored>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Obstacles {
        let mut found = Obstacles::default();
        for text in &command.texts {
            // Where the file is now; one still to be made has its text to come.
            let file = match redo {
                true => command.files.iter().rev().try_fold(text.file.clone(), |file, step| step.stored_before(file)),
                false => Some(text.file.clone()),
            };
            let Some(file) = file else { continue };
            let is_ready = (matches!(file, Stored::Index(_)) || file.path().exists())
                && self.document_of(&file, window, cx).is_some_and(|editor| {
                    let editor = editor.read(cx);
                    let expected = if redo { &text.before } else { &text.after };
                    // Only the file in use has what a save stripped undone first (`UndoClientState.undoOrRedo`).
                    let is_last = redo || used == Some(&file) || !editor.has_transparent_step();
                    is_last && editor.last_command(redo) == Some(command.id)
                        || editor.is_untouched(redo) && editor.document().same_text(expected)
                });
            if !is_ready {
                found.changed.push(file);
            }
        }
        // What the steps find on disk, those before them having been made.
        let (mut made, mut gone) = (Vec::new(), Vec::new());
        let steps: Vec<_> = if redo { command.files.iter().collect() } else { command.files.iter().rev().collect() };
        for step in steps {
            let (needed, free) = match step {
                FileStep::Encoding(_) => (None, None),
                FileStep::Executable(path, _) => (Some(path), None),
                FileStep::Write { path, before, after } => {
                    let has_text = command.texts.iter().any(|text| text.file == Stored::Disk(path.clone()));
                    match (before, redo) {
                        (None, false) => found.not_undoable.push(path.clone()),
                        (Some(before), _) if !has_text => {
                            let expected = if redo { before } else { after };
                            // One that isn't there is told of below.
                            if fs::read(path).is_ok_and(|now| now[..] != expected[..]) {
                                found.changed.push(Stored::Disk(path.clone()));
                            }
                        }
                        _ => {}
                    }
                    (Some(path), None)
                }
                FileStep::Make(path, contents) => {
                    let has_text = command.texts.iter().any(|text| text.file == Stored::Disk(path.clone()));
                    if !redo && !has_text && is_there(path) && !contents.are_at(path) {
                        found.changed.push(Stored::Disk(path.clone()));
                    }
                    if redo { (None, Some(path)) } else { (Some(path), None) }
                }
                FileStep::CreateFolder(path) => {
                    if redo {
                        (None, Some(path))
                    } else {
                        (None, None)
                    }
                }
                FileStep::Create(path, text) => {
                    let length = crate::encodings::of_new_file(path, text).len() as u64;
                    let has_text = command.texts.iter().any(|text| text.file == Stored::Disk(path.clone()));
                    if !redo && !has_text && fs::metadata(path).is_ok_and(|metadata| metadata.len() != length) {
                        found.changed.push(Stored::Disk(path.clone()));
                    }
                    if redo { (None, Some(path)) } else { (Some(path), None) }
                }
                FileStep::Copy { from, to, made } => {
                    let has_text = command.texts.iter().any(|text| text.file == Stored::Disk(to.clone()));
                    if !redo && !has_text && stamp(to) != made.get() {
                        found.changed.push(Stored::Disk(to.clone()));
                    }
                    // The one it is copied from stays.
                    if redo && !is_there(from) {
                        found.changed.push(Stored::Disk(from.clone()));
                    }
                    if redo { (None, Some(to)) } else { (Some(to), None) }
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
                found.changed.push(Stored::Disk(path.clone()));
            }
            if let Some(path) = free.filter(|path| is_there(path) && !gone.iter().any(|gone| path.starts_with(gone))) {
                found.changed.push(Stored::Disk(path.clone()));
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
            (
                ActionTexts::message(IDE, "cannot.undo.error.contains.nonundoable.changes.message", &[&name], cx),
                not_undoable.into_iter().map(Stored::Disk).collect(),
            )
        };
        let files = files.into_iter().map(|file: Stored| (file.presentable_url(cx), file.path().to_owned())).collect();
        let area = cx.weak_entity();
        crate::cannot_undo_dialog::show(&text.unwrap_or_default(), files, area, window, cx);
    }

    /// The commands that `path` was a part of can't be redone once something else changed its text
    /// (`UndoRedoStacksHolder.clearStacks`).
    pub(super) fn drop_lost_redos(&mut self, file: &Stored, cx: &mut Context<Self>) {
        if self.commands.redo.is_empty() {
            return;
        }
        let Some(editor) = self.cached_document(file) else { return };
        let is_lost = |command: &Command| {
            let before = |text: &TextStep| command.files.iter().rev().try_fold(text.file.clone(), |file, step| step.stored_before(file));
            command.texts.iter().any(|text| before(text).as_ref() == Some(file)) && !editor.read(cx).may_redo_command(command.id)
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
                editor.update(cx, |editor, cx| editor.forget_redo(command.id, cx));
            }
        }
        for path in self.staged_document_paths() {
            if let Some(editor) = self.cached_staged(&path) {
                editor.update(cx, |editor, cx| editor.forget_redo(command.id, cx));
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
        let steps = [FileStep::Rename { old: path("/a"), new: path("/b") }, FileStep::Create(path("/b/new"), String::new())];
        let before = |of: &str| steps.iter().rev().try_fold(path(of), |path, step| step.before(path));
        assert_eq!(before("/b/x"), Some(path("/a/x")));
        assert_eq!(before("/b"), Some(path("/a")));
        assert_eq!(before("/bc"), Some(path("/bc")));
        assert_eq!(before("/b/new"), None);
    }
}
