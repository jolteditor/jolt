// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/undo/src/com/intellij/openapi/command/impl/UndoClientState.java
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedo.java
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedoStacksHolder.java
// - platform/undo/src/com/intellij/openapi/command/impl/DefaultUndoReportHandler.java
// - platform/platform-impl/src/com/intellij/ide/actions/UndoRedoAction.java
// - platform/lsp/src/api/customization/LspIntentionAction.kt

//! Changes of several files, or of the files themselves, that are one step to undo (a global
//! `UndoableGroup`). The files' editors keep their own edits, each naming its command.

use std::sync::Arc;

use futures::FutureExt as _;
use jolt_editor::Document;
use jolt_lsp::{FileChange, FileEdit};
use jolt_protocol::{CheckFileCommand, FileAction, FileObstacles, IfFileExists};
use jolt_ui::popup_menu::ActionTexts;

use super::file_steps::{self, Done, FileStep, Operation, moved};
use super::files::Stored;
use super::staged_documents::Staged;
use super::*;
use crate::workers;

const IDE: &str = "messages.IdeBundle";

#[derive(Default)]
pub(super) struct Commands {
    last_id: u64,
    undo: Vec<Command>,
    redo: Vec<Command>,
    /// Whether one is being undone or redone. No other is until that is done.
    is_busy: bool,
}

impl Commands {
    fn stack(&mut self, redo: bool) -> &mut Vec<Command> {
        if redo { &mut self.redo } else { &mut self.undo }
    }

    /// Those that the worker keeps something for.
    pub fn on_worker(&self) -> Vec<u64> {
        self.undo.iter().chain(&self.redo).filter_map(|command| command.on_worker).collect()
    }
}

#[derive(Clone)]
struct Command {
    id: u64,
    name: String,
    /// Whether to ask before undoing it (`UndoConfirmationPolicy`).
    asks: bool,
    /// By what the worker undoes what was done to files.
    on_worker: Option<u64>,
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

/// Changes a document's text.
pub(super) type TextChange = Box<dyn FnOnce(&mut Editor, &mut Context<Editor>)>;

/// What to replace in a document, each at its place in the text before all of them.
type Edits<Edit> = Vec<(MachinePathBuf, Entity<Editor>, Vec<(std::ops::Range<usize>, Edit)>)>;

/// What stands in the way of undoing or redoing a command.
#[derive(Default)]
struct Obstacles {
    /// Files changed since (`collectClashingActions`).
    changed: Vec<Stored>,
    /// Files of which too little is known (`isUndoable`).
    not_undoable: Vec<MachinePathBuf>,
}

/// Goes on once it is known how something went.
type Then<A> = Box<dyn FnOnce(&mut EditorArea, A, &mut Window, &mut Context<EditorArea>)>;

/// The changes of a language server to texts, as they are at the end of what it does to files, by the file.
#[derive(Default)]
struct TextEdits(Vec<(MachinePathBuf, Vec<FileEdit>)>);

impl TextEdits {
    /// `done` has what was done for each change of files.
    fn of(changes: Vec<FileChange>, done: Vec<Operation>) -> Self {
        let mut found = Self::default();
        let mut done = done.into_iter();
        for change in changes {
            if let FileChange::Edit { path, edits, .. } = change {
                match found.0.iter_mut().find(|(known, _)| *known == path) {
                    Some((_, known)) => known.extend(edits),
                    None => found.0.push((path, edits)),
                }
                continue;
            }
            for step in done.next().into_iter().flat_map(|(steps, _)| steps) {
                match step {
                    FileStep::Rename { old, new } => {
                        for (path, _) in &mut found.0 {
                            if let Some(moved) = moved(path, &old, &new) {
                                *path = moved;
                            }
                        }
                    }
                    FileStep::Delete(gone, _) => found.0.retain(|(edited, _)| !edited.starts_with(&gone)),
                    _ => {}
                }
            }
        }
        found
    }

    /// Finds the places in the documents. `known` has the texts that the edits are for, of those that were there before.
    fn place(
        self,
        editors: Vec<Option<Entity<Editor>>>,
        known: &[(Entity<Editor>, Arc<Document>)],
        cx: &App,
    ) -> Result<Edits<FileEdit>, String> {
        let mut found = Vec::new();
        for ((path, edits), editor) in self.0.into_iter().zip(editors) {
            let editor = editor.ok_or_else(|| format!("cannot open {}", path.display()))?;
            let document = editor.read(cx).document();
            if known.iter().any(|(known, text)| *known == editor && !document.same_text(text)) {
                return Err("the text has changed meanwhile".into());
            }
            let edits = jolt_lsp::placed_edits(document.rope(), &edits);
            let edits = edits.ok_or_else(|| format!("the changes don't fit {}", path.display()))?;
            if !edits.is_empty() {
                found.push((path, editor, edits));
            }
        }
        Ok(found)
    }
}

/// What the worker does for a change; none for one of a text.
fn action_of(change: &FileChange, area: &EditorArea) -> Option<FileAction> {
    let if_exists = |overwrite: bool, ignore: bool| match (overwrite, ignore) {
        (true, _) => IfFileExists::Overwrite,
        (false, true) => IfFileExists::Skip,
        (false, false) => IfFileExists::Fail,
    };
    Some(match change {
        FileChange::Edit { .. } => return None,
        FileChange::Create { path, overwrite, ignore_if_exists } => area.new_file(path, "", if_exists(*overwrite, *ignore_if_exists)),
        FileChange::Rename { old, new, overwrite, ignore_if_exists } => {
            FileAction::Rename { old: workers::folder(old), new: workers::folder(new), if_exists: if_exists(*overwrite, *ignore_if_exists) }
        }
        FileChange::Delete { path, recursive, .. } => FileAction::Delete { path: workers::folder(path), is_recursive: *recursive },
    })
}

impl EditorArea {
    /// Makes a language server's changes, all or none of them, and only to files of the project, as
    /// one step to undo: first what it does to files, then in the texts, each at its place in the
    /// text before all of them. The first snippet in the active editor's file goes live
    /// (`applyWorkspaceEdit`). `asks` is whether undoing it asks first. `then` hears how it went.
    pub(crate) fn make_changes(
        &mut self,
        name: &str,
        asks: bool,
        changes: Vec<FileChange>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (mut going, mut known) = (Vec::new(), Vec::new());
        for change in &changes {
            let (path, other) = match change {
                FileChange::Edit { path, .. } | FileChange::Create { path, .. } | FileChange::Delete { path, .. } => (path, None),
                FileChange::Rename { old, new, .. } => (old, Some(new)),
            };
            for path in std::iter::once(path).chain(other) {
                let is_inside = path.starts_with(&self.root) && !path.components().any(|part| part == std::path::Component::ParentDir);
                if !is_inside || *path == self.root {
                    return then(self, Err(format!("{} is not in the project", path.display())), window, cx);
                }
            }
            match change {
                FileChange::Edit { path, .. } => {
                    known.extend(self.cached_editor(path).map(|editor| (editor.clone(), editor.read(cx).document().clone())));
                }
                FileChange::Create { path, overwrite: true, .. }
                | FileChange::Rename { new: path, overwrite: true, .. }
                | FileChange::Delete { path, .. } => going.push(path.clone()),
                FileChange::Create { .. } | FileChange::Rename { .. } => {}
            }
        }
        let (name, then): (_, Then<Result<(), String>>) = (name.to_owned(), Box::new(then));
        if changes.iter().all(|change| matches!(change, FileChange::Edit { .. })) {
            return self.edit_texts(name, asks, TextEdits::of(changes, Vec::new()), known, Done::default(), window, cx, then);
        }
        self.save_under(&going, window, cx, move |this, unsaved, window, cx| {
            if let Some(path) = unsaved {
                return then(this, Err(format!("cannot save {}", path.display())), window, cx);
            }
            let actions = changes.iter().filter_map(|change| Some((0, action_of(change, this)?))).collect();
            this.change_files(actions, true, window, cx, move |this, command, done, window, cx| {
                if let Some(error) = done.iter().find_map(|(_, error)| error.clone()) {
                    return then(this, Err(error), window, cx);
                }
                let steps = done.iter().flat_map(|(steps, _)| steps.clone()).collect();
                let edits = TextEdits::of(changes, done);
                this.edit_texts(name, asks, edits, known, Done { command, steps }, window, cx, then);
            });
        });
    }

    /// Changes texts after files. If that isn't possible, what was done to those is taken back.
    #[allow(clippy::too_many_arguments)]
    fn edit_texts(
        &mut self,
        name: String,
        asks: bool,
        edits: TextEdits,
        known: Vec<(Entity<Editor>, Arc<Document>)>,
        files: Done,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: Then<Result<(), String>>,
    ) {
        let paths = edits.0.iter().map(|(path, _)| path.clone()).collect();
        self.with_documents(paths, window, cx, move |this, editors, window, cx| {
            let had_focus = this.focus_handle.contains_focused(window, cx);
            let edits = match (edits.place(editors, &known, cx), files.command) {
                (Ok(edits), _) => edits,
                (Err(error), None) => return then(this, Err(error), window, cx),
                (Err(error), Some(command)) => {
                    let undone = file_steps::repeat(&this.root, command, false, cx);
                    file_steps::forget(&this.root, vec![command], cx);
                    return this.go_on(undone, window, cx, move |this, (steps, undone), window, cx| {
                        undone.unwrap_or_else(|error| log::error!("cannot take back a change: {error}"));
                        this.follow(&steps, true, cx);
                        this.files_changed(FileEvents::default(), had_focus, window, cx);
                        then(this, Err(error), window, cx);
                    });
                }
            };
            if !files.steps.is_empty() {
                this.files_changed(FileEvents::of(&files.steps), had_focus, window, cx);
            }
            let active = this.active.and_then(|active| this.tabs.get(active)).map(|tab| tab.path.clone());
            let live = edits.iter().filter(|(path, ..)| Some(path) == active.as_ref()).find_map(|(path, _, edits)| {
                let index = edits.iter().position(|(_, edit)| edit.is_snippet)?;
                Some((path.clone(), index, edits[index].1.new_text.clone()))
            });
            let mut plain = Vec::new();
            for (path, editor, edits) in edits {
                let text = |edit: FileEdit| if edit.is_snippet { jolt_editor::plain_text(&edit.new_text) } else { edit.new_text };
                plain.push((path, editor, edits.into_iter().map(|(range, edit)| (range, text(edit))).collect::<Vec<_>>()));
            }
            this.run_command(&name, asks, files, plain, live, cx);
            then(this, Ok(()), window, cx);
        });
    }

    /// Replaces parts of files, each at its place in the text that it is given for, as one step to undo; gives the files that
    /// have another text by now, which stay as they are.
    #[allow(clippy::type_complexity)]
    pub(crate) fn edit_files(
        &mut self,
        name: &str,
        files: Vec<(MachinePathBuf, Arc<Document>, Vec<(std::ops::Range<usize>, String)>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<MachinePathBuf> {
        let (mut edits, mut missed) = (Vec::new(), Vec::new());
        for (path, text, replaced) in files {
            match self.document_editor(&path, super::disk::Read::text(text.clone()), window, cx) {
                Some(editor) if editor.read(cx).document().same_text(&text) => edits.push((path, editor, replaced)),
                _ => missed.push(path),
            }
        }
        if !edits.is_empty() {
            self.run_command(name, false, Done::default(), edits, None, cx);
        }
        missed
    }

    /// Has copied files as one step to undo.
    pub(crate) fn add_copies(&mut self, name: &str, files: Done, window: &mut Window, cx: &mut Context<Self>) {
        if files.steps.is_empty() {
            return;
        }
        let had_focus = self.focus_handle.contains_focused(window, cx);
        let copy = |step: &FileStep| match step {
            FileStep::Copy(path, _) => Some(path.clone()),
            _ => None,
        };
        self.reload_open(files.steps.iter().filter_map(copy).collect(), window, cx);
        self.files_changed(FileEvents::of(&files.steps), had_focus, window, cx);
        self.run_command(name, true, files, Vec::new(), None, cx);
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
        files: Done,
        edits: Vec<(MachinePathBuf, Entity<Editor>, Vec<(std::ops::Range<usize>, String)>)>,
        live: Option<(MachinePathBuf, usize, String)>,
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
            TabContent::Image(_) | TabContent::Loading(_) | TabContent::Notice(_) | TabContent::Log(_) => None,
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

    /// The same for several texts, read for those that have none.
    pub(super) fn with_stored(
        &mut self,
        files: Vec<Stored>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<Option<Entity<Editor>>>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (mut on_disk, mut staged) = (Vec::new(), Vec::new());
        for file in &files {
            match file {
                Stored::Disk(path) => on_disk.push(path.clone()),
                Stored::Index(path) if self.cached_staged(path).is_none() => {
                    let repository = path.parent().and_then(|folder| crate::git::Repository::discover(folder, cx));
                    staged.extend(repository.map(|repository| Staged::read_now(&repository, path)));
                }
                Stored::Index(_) => {}
            }
        }
        let goes_on = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.with_documents(on_disk, window, cx, move |this, _, window, cx| {
                let editors = files.iter().map(|file| this.cached_document(file)).collect();
                then(this, editors, window, cx);
            });
        };
        if staged.is_empty() {
            return goes_on(self, window, cx);
        }
        self.go_on(futures::future::join_all(staged).boxed(), window, cx, move |this, staged, window, cx| {
            for staged in staged.into_iter().filter_map(|staged| staged.ok().flatten()) {
                this.staged_editor(staged, window, cx);
            }
            goes_on(this, window, cx);
        });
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
        self.run_command_in(used, &name.unwrap_or_default(), true, Done::default(), vec![(file, editor.clone(), change)], cx);
    }

    /// Gives the command's number if it is one to undo here, not just in an editor.
    pub(super) fn run_command_in(
        &mut self,
        used: Option<Stored>,
        name: &str,
        asks: bool,
        files: Done,
        edits: Vec<(Stored, Entity<Editor>, TextChange)>,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let Done { command: on_worker, steps: files } = files;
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
            let lost = std::mem::take(&mut self.commands.redo);
            self.forget(lost, cx);
            let staged = used.iter().filter(|used| matches!(used, Stored::Index(_))).cloned();
            for file in self.document_paths().into_iter().map(Stored::Disk).chain(staged) {
                let is_concerned = matches!(&file, Stored::Disk(path) if files.iter().any(|step| step.concerns(path)));
                if !is_concerned && used.as_ref() != Some(&file) || texts.iter().any(|text| text.file == file) {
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
            self.commands.undo.push(Command { id, name: name.to_owned(), asks, on_worker, files, texts });
        }
        cx.notify();
        is_kept.then_some(id)
    }

    /// Tells a file's editor, made after them, of the commands to undo there: those that changed, made or moved the file.
    pub(super) fn recall_commands(&mut self, file: &Stored, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        if self.commands.undo.is_empty() || editor.read(cx).has_history() {
            return;
        }
        let stamp = self.entry(file.path()).and_then(|tab| tab.stamp);
        let text = editor.read(cx).document().clone();
        let mut recalled = Vec::new();
        let mut at = file.clone();
        for command in self.commands.undo.iter_mut().rev() {
            if let Some(step) = command.texts.iter().find(|step| step.file == at) {
                recalled.push((command.id, step.before.clone(), step.after.clone()));
            } else if matches!(&at, Stored::Disk(path) if command.files.iter().rev().any(|step| step.leads_to(path, stamp))) {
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

    /// Makes an empty file or a folder, and the folders missing on the way to it, as one step to undo (`CreateFileAction`,
    /// `CreateDirectoryOrPackageHandler`).
    pub(crate) fn create(
        &mut self,
        name: &str,
        path: &MachinePath,
        is_folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !is_folder {
            return self.create_file(name, path, String::new(), window, cx, then);
        }
        let action = FileAction::CreateFolder(workers::folder(path));
        self.run_actions(name, true, vec![action], window, cx, |this, failed, window, cx| then(this, first_of(failed), window, cx));
    }

    /// The same for a file with a text.
    pub(super) fn create_file(
        &mut self,
        name: &str,
        path: &MachinePath,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let action = self.new_file(path, &text, IfFileExists::Fail);
        self.run_actions(name, true, vec![action], window, cx, |this, failed, window, cx| then(this, first_of(failed), window, cx));
    }

    /// Changes files as one step to undo, up to a change that isn't possible: `then` gets its number, and why.
    fn run_actions(
        &mut self,
        name: &str,
        asks: bool,
        actions: Vec<FileAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<(usize, String)>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let name = name.to_owned();
        let actions = actions.into_iter().map(|action| (0, action)).collect();
        let had_focus = self.focus_handle.contains_focused(window, cx);
        self.change_files(actions, false, window, cx, move |this, command, done, window, cx| {
            let mut failed = None;
            let mut steps = Vec::new();
            for (index, (done, error)) in done.into_iter().enumerate() {
                steps.extend(done);
                failed = failed.or(error.map(|error| (index, error)));
            }
            if !steps.is_empty() {
                this.files_changed(FileEvents::of(&steps), had_focus, window, cx);
                this.run_command(&name, asks, Done { command, steps }, Vec::new(), None, cx);
            }
            then(this, failed, window, cx);
        });
    }

    /// Renames files, in the project or not, as one step to undo without a question, up to one that can't be.
    pub(super) fn rename_files(
        &mut self,
        name: &str,
        files: Vec<(MachinePathBuf, MachinePathBuf)>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let rename = |(old, new): (MachinePathBuf, MachinePathBuf)| rename(&old, &new, false);
        let actions = files.into_iter().map(rename).collect();
        self.run_actions(name, false, actions, window, cx, |this, failed, window, cx| then(this, first_of(failed), window, cx));
    }

    /// Renames or moves files up to one that can't be, with nothing to undo. Those that are to be overwritten have `true`.
    pub(crate) fn relocate_files(
        &mut self,
        files: Vec<(MachinePathBuf, MachinePathBuf, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let had_focus = self.focus_handle.contains_focused(window, cx);
        let actions = files.into_iter().map(|(old, new, overwrite)| (0, rename(&old, &new, overwrite))).collect();
        self.change_files(actions, false, window, cx, move |this, command, done, window, cx| {
            file_steps::forget(&this.root, command.into_iter().collect(), cx);
            let error = done.iter().find_map(|(_, error)| error.clone());
            let steps: Vec<_> = done.into_iter().flat_map(|(steps, _)| steps).collect();
            if !steps.is_empty() {
                this.files_changed(FileEvents::of(&steps), had_focus, window, cx);
            }
            then(this, error.map_or(Ok(()), Err), window, cx);
        });
    }

    /// Deletes files and folders as one step to undo (`DeleteHandler.deleteInCommand`), up to one that can't be, whose path
    /// `then` gets. Their unsaved texts are saved first, to come back with an undo.
    pub(crate) fn delete_files(
        &mut self,
        name: &str,
        paths: &[MachinePathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<(), (MachinePathBuf, String)>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (name, paths) = (name.to_owned(), paths.to_vec());
        self.save_under(&paths.clone(), window, cx, move |this, unsaved, window, cx| {
            if let Some(path) = unsaved {
                let error = format!("cannot save {}", path.display());
                return then(this, Err((path, error)), window, cx);
            }
            let actions = paths.iter().map(|path| FileAction::Delete { path: workers::folder(path), is_recursive: true }).collect();
            this.run_actions(&name, true, actions, window, cx, move |this, failed, window, cx| {
                let failed = failed.and_then(|(index, error)| Some((paths.into_iter().nth(index)?, error)));
                then(this, failed.map_or(Ok(()), Err), window, cx);
            });
        });
    }

    /// The name of the command that undoing or redoing comes to: the last one, or in an editor the last thing done there, if that is
    /// one (`UndoRedoStacksHolder.getLastAction`).
    pub(crate) fn command_to_undo(&self, redo: bool, in_editor: bool, cx: &App) -> Option<String> {
        let stack = if redo { &self.commands.redo } else { &self.commands.undo };
        let content = self.active.filter(|_| in_editor).and_then(|active| self.tabs.get(active)).map(|tab| &tab.content);
        let editor = match content {
            Some(TabContent::Editor(editor)) => Some(editor),
            Some(TabContent::Diff(diff)) => Some(diff.view.read(cx).viewer().read(cx).undo_side()),
            Some(TabContent::Image(_) | TabContent::Loading(_) | TabContent::Notice(_) | TabContent::Log(_)) | None => None,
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
        if self.commands.is_busy {
            return;
        }
        let Some(command) = self.commands.stack(redo).iter().find(|command| command.id == id).cloned() else {
            return log::error!("there is no command {id} to undo or redo");
        };
        let used = editor.and_then(|editor| self.stored_of(editor).or_else(|| self.used_document(cx)));
        let editor = editor.cloned();
        self.find_obstacles(command, redo, used.clone(), window, cx, move |this, (command, obstacles), window, cx| {
            let question = |command: &Command, cx: &mut Context<Self>| jolt_editor::undo_question(&command.name, redo, cx);
            if !obstacles.not_undoable.is_empty() {
                return this.report_obstacles(&command, obstacles, redo, window, cx);
            }
            let last = this.commands.stack(redo).last().filter(|last| last.id != id).cloned();
            let (command, text) = match last {
                // `confirmSwitchTo`: a later change of several files comes first.
                Some(last) => {
                    let conflict = ActionTexts::message(IDE, "undo.conflicting.change.confirmation", &[], cx).unwrap_or_default();
                    let text = format!("{conflict}\n{}", question(&last, cx));
                    (last, text)
                }
                None if !obstacles.changed.is_empty() => return this.report_obstacles(&command, obstacles, redo, window, cx),
                None if !command.asks => {
                    if editor.is_none_or(|editor| !editor.update(cx, |editor, cx| editor.take_carets_back(redo, cx))) {
                        this.execute(command, redo, used, window, cx);
                    }
                    return;
                }
                None => {
                    let text = question(&command, cx);
                    (command, text)
                }
            };
            let (area, handle) = (cx.weak_entity(), window.window_handle());
            let execute = move |cx: &mut App| {
                handle.update(cx, |_, window, cx| area.update(cx, |area, cx| area.execute(command, redo, used, window, cx)).ok()).ok();
            };
            jolt_editor::confirm_undo(text, redo, execute, window, cx);
        });
    }

    /// `UndoRedo.execute`, once the user agreed.
    fn execute(&mut self, command: Command, redo: bool, used: Option<Stored>, window: &mut Window, cx: &mut Context<Self>) {
        self.find_obstacles(command, redo, used, window, cx, move |this, (command, obstacles), window, cx| {
            // Nothing may have changed while the question was open.
            if this.commands.is_busy || this.commands.stack(redo).last().is_none_or(|last| last.id != command.id) {
                return;
            }
            if !obstacles.changed.is_empty() || !obstacles.not_undoable.is_empty() {
                return this.report_obstacles(&command, obstacles, redo, window, cx);
            }
            // `collectReadOnlyAffectedFiles`.
            let on_disk = |text: &TextStep| matches!(text.file, Stored::Disk(_)).then(|| text.file.path().to_owned());
            let paths = command.texts.iter().filter_map(on_disk).collect();
            let execute = move |this: &mut Self, answer: Result<(), String>, window: &mut Window, cx: &mut Context<Self>| {
                if answer.is_ok() {
                    this.execute_writable(command, redo, window, cx);
                }
            };
            this.read_only_handler(cx.weak_entity()).ensure_writable(paths, this, execute, window, cx);
        });
    }

    fn execute_writable(&mut self, command: Command, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        // It may take a while to know whether files can be written.
        if self.commands.is_busy || self.commands.stack(redo).pop_if(|last| last.id == command.id).is_none() {
            return;
        }
        let had_focus = self.focus_handle.contains_focused(window, cx);
        self.commands.is_busy = true;
        self.repeat(command, redo, window, cx, move |this, (command, result, events), window, cx| {
            this.commands.is_busy = false;
            if !command.files.is_empty() {
                this.files_changed(events, had_focus, window, cx);
            }
            this.commands.stack(!redo).push(command.clone());
            for step in &command.files {
                if let FileStep::Encoding(change) = step {
                    this.repeat_encoding_change(change, redo, window, cx);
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
        });
    }

    /// Undoes or redoes the last command without the question.
    #[cfg(test)]
    pub(super) fn repeat_last(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let command = self.commands.stack(redo).last().expect("a command").clone();
        self.execute_writable(command, redo, window, cx);
    }

    /// Takes back all that the last command did, which is as if it had never been then. `then` hears whether that was possible.
    pub(super) fn take_back(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(command) = self.commands.undo.pop_if(|last| last.id == id && !self.commands.is_busy) else {
            return then(self, Err("something else has changed since".into()), window, cx);
        };
        let had_focus = self.focus_handle.contains_focused(window, cx);
        self.commands.is_busy = true;
        self.repeat(command, false, window, cx, move |this, (command, result, _), window, cx| {
            this.commands.is_busy = false;
            let on_disk = |text: &TextStep| matches!(text.file, Stored::Disk(_)).then(|| text.file.path().to_owned());
            let texts = command.texts.iter().filter_map(on_disk).collect();
            this.forget(vec![command], cx);
            this.save_changed(texts, window, cx, move |this, _, window, cx| {
                this.files_changed(FileEvents::default(), had_focus, window, cx);
                cx.notify();
                then(this, result, window, cx);
            });
        });
    }

    /// Does everything again, or takes it back, and tells what that did to files. `then` gets the command as it is to be kept.
    fn repeat(
        &mut self,
        command: Command,
        redo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, (Command, Result<(), String>, FileEvents), &mut Window, &mut Context<Self>) + 'static,
    ) {
        if redo {
            self.repeat_files(command, redo, window, cx, move |this, (command, result, events), window, cx| match result {
                Err(_) => then(this, (command, result, events), window, cx),
                Ok(()) => {
                    this.repeat_texts(command, redo, window, cx, |this, (command, result), window, cx| {
                        then(this, (command, result, events), window, cx);
                    });
                }
            });
        } else {
            self.repeat_texts(command, redo, window, cx, move |this, (command, result), window, cx| match result {
                Err(_) => then(this, (command, result, FileEvents::default()), window, cx),
                Ok(()) => this.repeat_files(command, redo, window, cx, then),
            });
        }
    }

    fn repeat_files(
        &mut self,
        mut command: Command,
        redo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, (Command, Result<(), String>, FileEvents), &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(number) = command.on_worker else { return then(self, (command, Ok(()), FileEvents::default()), window, cx) };
        let repeated = file_steps::repeat(&self.root, number, redo, cx);
        self.go_on(repeated, window, cx, move |this, (steps, result), window, cx| {
            this.follow(&steps, !redo, cx);
            // The documents have the text already, but not how the file has it.
            for (index, step) in command.files.iter().enumerate() {
                let FileStep::Write { path, .. } = step else { continue };
                // It may have been moved before that.
                let moves = if redo { &[][..] } else { &command.files[..index] };
                let place = moves.iter().rev().try_fold(path.clone(), |path, step| step.before(path));
                if let Some(path) = place.filter(|path| this.entry(path).is_some()) {
                    this.replace(&path, window, cx);
                }
            }
            let events = if redo { FileEvents::of(&steps) } else { FileEvents::of_undoing(&steps) };
            if redo && result.is_ok() {
                // The files are others than those made before.
                command.files = steps;
            }
            then(this, (command, result, events), window, cx);
        });
    }

    fn repeat_texts(
        &mut self,
        command: Command,
        redo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, (Command, Result<(), String>), &mut Window, &mut Context<Self>) + 'static,
    ) {
        let files = command.texts.iter().map(|text| text.file.clone()).collect();
        self.with_stored(files, window, cx, move |this, editors, window, cx| {
            let repeated = command.texts.iter().zip(editors).try_for_each(|(text, editor)| {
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
                this.sync_mirrors(&text.file, cx);
                Ok(())
            });
            then(this, (command, repeated), window, cx);
        });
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
    fn find_obstacles(
        &mut self,
        command: Command,
        redo: bool,
        used: Option<Stored>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, (Command, Obstacles), &mut Window, &mut Context<Self>) + 'static,
    ) {
        // Where the files are now; one still to be made has its text to come.
        let place = |text: &TextStep| match redo {
            true => command.files.iter().rev().try_fold(text.file.clone(), |file, step| step.stored_before(file)),
            false => Some(text.file.clone()),
        };
        let places: Vec<_> = command.texts.iter().map(place).collect();
        let on_disk = |text: &TextStep| matches!(text.file, Stored::Disk(_)).then(|| workers::folder(text.file.path()));
        let checked = command.texts.iter().filter_map(on_disk).collect();
        let check = command.on_worker.map(|command| CheckFileCommand { command, is_redo: redo, checked });
        let check = check.map(|check| workers::ask(&self.root, |_| check, cx));
        self.with_stored(places.iter().flatten().cloned().collect(), window, cx, move |this, editors, window, cx| {
            let mut found = Obstacles::default();
            let mut editors = editors.into_iter();
            for (text, file) in command.texts.iter().zip(places) {
                let Some(file) = file else { continue };
                let is_ready = editors.next().flatten().is_some_and(|editor| {
                    let editor = editor.read(cx);
                    let expected = if redo { &text.before } else { &text.after };
                    // Only the file in use has what a save stripped undone first (`UndoClientState.undoOrRedo`).
                    let is_last = redo || used.as_ref() == Some(&file) || !editor.has_transparent_step();
                    is_last && editor.last_command(redo) == Some(command.id)
                        || editor.is_untouched(redo) && editor.document().same_text(expected)
                });
                if !is_ready {
                    found.changed.push(file);
                }
            }
            let Some(check) = check else { return then(this, (command, found), window, cx) };
            this.go_on(check, window, cx, move |this, on_files, window, cx| {
                match on_files.flatten() {
                    Some(FileObstacles { changed, not_undoable }) => {
                        let machine = this.root.machine();
                        let changed = changed.iter().map(|path| Stored::Disk(machine.path(path)));
                        found.changed.extend(changed);
                        found.changed.dedup();
                        found.not_undoable = not_undoable.iter().map(|path| machine.path(path)).collect();
                    }
                    // The worker has nothing any more to undo it with.
                    None => found.not_undoable.push(this.root.clone()),
                }
                then(this, (command, found), window, cx);
            });
        });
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
        let lost = self.commands.redo.drain(..=lost).collect();
        self.forget(lost, cx);
    }

    /// Drops commands that can't be undone or redone any more.
    fn forget(&mut self, commands: Vec<Command>, cx: &mut Context<Self>) {
        file_steps::forget(&self.root, commands.iter().filter_map(|command| command.on_worker).collect(), cx);
        for command in commands {
            for content in self.tabs.iter().chain(&self.documents).flat_map(|tab| std::iter::once(&tab.content).chain(tab.mirrors.values()))
            {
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
}

fn first_of(failed: Option<(usize, String)>) -> Result<(), String> {
    failed.map_or(Ok(()), |(_, error)| Err(error))
}

fn rename(old: &MachinePath, new: &MachinePath, overwrite: bool) -> FileAction {
    let if_exists = if overwrite { IfFileExists::Overwrite } else { IfFileExists::Fail };
    FileAction::Rename { old: workers::folder(old), new: workers::folder(new), if_exists }
}
