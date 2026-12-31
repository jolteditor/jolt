// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lvcs-impl/src/com/intellij/openapi/command/impl/FileUndoProvider.java
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedo.java

//! What commands do to files. The project's worker does it, and here the editors follow.

use std::collections::HashMap;
use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::BoxFuture;
use jolt_editor::Document;
use jolt_git::Progress;
use jolt_protocol::{
    ChangeFiles, FileAction, FileCommandRepeated, FileOperation, FileOperationDone, FileStamp, FilesChanged, ForgetFileCommands,
    IfFileExists, PathKind, PathType, ReadPathKinds, RepeatFileCommand, WorkerPath,
};
use jolt_util::machine_path::Machine;

use super::disk;
use super::files::Stored;
use super::*;
use crate::workers;

/// What was done to a file.
#[derive(Clone)]
pub(crate) enum FileStep {
    /// A file or link, and what it was like when it was made.
    Create(MachinePathBuf, FileStamp),
    CreateFolder,
    Rename {
        old: MachinePathBuf,
        new: MachinePathBuf,
    },
    /// With the files that undoing brings back.
    Delete(MachinePathBuf, Vec<MachinePathBuf>),
    /// A file's copy, and what it was like when it was made.
    Copy(MachinePathBuf, FileStamp),
    Encoding(super::encodings::EncodingChange),
    /// Other contents for a file, and those it had, if they weren't too much to keep.
    Write {
        path: MachinePathBuf,
        stamp: FileStamp,
        before: Option<Arc<[u8]>>,
    },
    /// Whether a file can be run.
    Executable,
}

/// `path` after `from` became `to`, if it was in it.
pub(super) fn moved(path: &MachinePath, from: &MachinePath, to: &MachinePath) -> Option<MachinePathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    Some(if rest.as_os_str().is_empty() { to.to_owned() } else { to.join(rest) })
}

impl FileStep {
    fn of(machine: &Machine, step: jolt_protocol::FileStep) -> Self {
        use jolt_protocol::FileStep as Done;
        let path = |path: WorkerPath| machine.path(&path);
        match step {
            Done::Create { path: new, stamp } => Self::Create(path(new), stamp),
            Done::CreateFolder(_) => Self::CreateFolder,
            Done::Rename { old, new } => Self::Rename { old: path(old), new: path(new) },
            Done::Delete { path: old, files } => Self::Delete(path(old), files.into_iter().map(path).collect()),
            Done::Copy { new, stamp, .. } => Self::Copy(path(new), stamp),
            Done::Write { path: written, stamp, before } => Self::Write { path: path(written), stamp, before: before.map(Arc::from) },
            Done::SetExecutable(_) => Self::Executable,
        }
    }

    pub fn all_of(machine: &Machine, steps: Vec<jolt_protocol::FileStep>) -> Vec<Self> {
        steps.into_iter().map(|step| Self::of(machine, step)).collect()
    }

    /// Whether the step made the file at `path`, as it is with that stamp, or moved it there.
    pub fn leads_to(&self, path: &MachinePath, stamp: Option<FileStamp>) -> bool {
        match self {
            Self::Create(new, made) | Self::Copy(new, made) | Self::Write { path: new, stamp: made, .. } => {
                new == path && stamp.is_some_and(|stamp| (stamp.modified, stamp.size) == (made.modified, made.size))
            }
            Self::Rename { new, .. } => path.starts_with(new),
            Self::CreateFolder | Self::Delete(..) | Self::Encoding(_) | Self::Executable => false,
        }
    }

    /// Whether the step made the file at `path`, or something in it, or moved it there, or changed its encoding.
    pub fn concerns(&self, path: &MachinePath) -> bool {
        match self {
            Self::Create(new, _) | Self::Copy(new, _) | Self::Rename { new, .. } => path.starts_with(new),
            Self::Encoding(change) => *path == change.path,
            Self::CreateFolder | Self::Delete(..) | Self::Write { .. } | Self::Executable => false,
        }
    }

    /// The text that the file at `path` had before the step wrote another into it.
    pub fn text_before(&self, path: &MachinePath) -> Option<Arc<Document>> {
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
    pub fn before(&self, path: MachinePathBuf) -> Option<MachinePathBuf> {
        match self {
            Self::Create(new, _) | Self::Copy(new, _) if *new == path => None,
            Self::Rename { old, new } => Some(moved(&path, new, old).unwrap_or(path)),
            _ => Some(path),
        }
    }

    /// The same for a file's text, of which git's index has another.
    pub(super) fn stored_before(&self, file: Stored) -> Option<Stored> {
        match file {
            Stored::Disk(path) => self.before(path).map(Stored::Disk),
            Stored::Index(_) => Some(file),
        }
    }
}

/// What the worker did.
#[derive(Default)]
pub(crate) struct Done {
    /// By what the worker undoes it. None if nothing was done.
    pub command: Option<u64>,
    pub steps: Vec<FileStep>,
}

/// An operation's steps, and what the system said to it.
pub(super) type Operation = (Vec<FileStep>, Option<String>);

/// What is at paths.
#[derive(Default)]
pub(crate) struct Kinds(HashMap<MachinePathBuf, PathKind>);

impl Kinds {
    /// Asks the worker of the project at `root`. Nothing is there without an answer.
    pub fn read(root: &MachinePath, paths: Vec<MachinePathBuf>, cx: &mut App) -> BoxFuture<'static, Self> {
        let worker = workers::of_project(root, cx);
        async move { Self::ask(&worker, paths).await }.boxed()
    }

    pub async fn ask(worker: &workers::ProjectWorker, paths: Vec<MachinePathBuf>) -> Self {
        let kinds = worker.ask(ReadPathKinds { paths: workers::folders(&paths) }).await;
        Self(paths.into_iter().zip(kinds.unwrap_or_default()).collect())
    }

    pub fn is_file(&self, path: &MachinePath) -> bool {
        self.0.get(path).is_some_and(PathKind::is_file)
    }

    pub fn is_folder(&self, path: &MachinePath) -> bool {
        self.0.get(path).is_some_and(PathKind::is_folder)
    }

    /// `Path::exists`
    pub fn exists(&self, path: &MachinePath) -> bool {
        self.0.get(path).is_some_and(|kind| kind.r#type != PathType::Missing)
    }

    /// Whether there is something, a broken link too.
    pub fn is_there(&self, path: &MachinePath) -> bool {
        self.0.get(path).is_some_and(PathKind::is_there)
    }

    pub fn is_executable(&self, path: &MachinePath) -> bool {
        self.0.get(path).is_some_and(|kind| kind.is_executable)
    }

    /// Those of the files that can't be written, each once.
    pub fn protected(&self, paths: &[MachinePathBuf]) -> Vec<MachinePathBuf> {
        let mut found: Vec<MachinePathBuf> = Vec::new();
        for path in paths {
            if self.0.get(path).is_some_and(|kind| kind.is_file() && kind.is_read_only) && !found.contains(path) {
                found.push(path.clone());
            }
        }
        found
    }

    /// Whether the worker said that there is nothing.
    pub fn is_gone(&self, path: &MachinePath) -> bool {
        self.0.get(path).is_some_and(|kind| kind.r#type == PathType::Missing)
    }

    pub fn is_link(&self, path: &MachinePath) -> bool {
        self.0.get(path).is_some_and(|kind| kind.is_link)
    }

    /// Whether two paths name one file, as a change of case does on a case-insensitive file system.
    pub fn is_same_file(&self, a: &MachinePath, b: &MachinePath) -> bool {
        matches!((self.0.get(a), self.0.get(b)), (Some(a), Some(b)) if a.is_same_file(b))
    }
}

/// Has the one that asks for something go on with the answer, once it isn't in use any more.
pub(crate) fn back_in<T: 'static, E: 'static, A: 'static>(
    window: &Window,
    cx: &Context<T>,
    then: impl FnOnce(&mut T, A, &mut Window, &mut Context<T>) + 'static,
) -> impl FnOnce(&mut E, A, &mut Window, &mut Context<E>) + 'static {
    let (this, handle) = (cx.weak_entity(), window.window_handle());
    move |_, answer, _, cx| {
        cx.defer(move |cx| {
            handle.update(cx, |_, window, cx| this.update(cx, |this, cx| then(this, answer, window, cx)).ok()).ok();
        });
    }
}

/// Undoes or redoes what the worker did.
pub(super) fn repeat(
    root: &MachinePath,
    command: u64,
    is_redo: bool,
    cx: &mut App,
) -> BoxFuture<'static, (Vec<FileStep>, Result<(), String>)> {
    let answer = workers::change(root, |_| RepeatFileCommand { command, is_redo }, &Progress::default(), cx);
    let machine = root.machine();
    async move {
        let FileCommandRepeated { steps, error } =
            answer.await.unwrap_or_else(|error| FileCommandRepeated { steps: Vec::new(), error: Some(error.0) });
        (FileStep::all_of(&machine, steps), error.map_or(Ok(()), Err))
    }
    .boxed()
}

/// Has the worker drop what it keeps to undo commands.
pub(super) fn forget(root: &MachinePath, commands: Vec<u64>, cx: &mut App) {
    if !commands.is_empty() {
        // It is sent already.
        drop(workers::change(root, |_| ForgetFileCommands { commands }, &Progress::default(), cx));
    }
}

impl EditorArea {
    /// A new file with a text, in the encoding that it is to have.
    pub(super) fn new_file(&self, path: &MachinePath, text: &str, if_exists: IfFileExists) -> FileAction {
        crate::encodings::creating(&self.root, path);
        FileAction::Create { path: workers::folder(path), content: crate::encodings::of_new_file(path, text), if_exists }
    }

    /// Changes files, each action with the number of its group ([`FileOperation`]), and has the editors follow.
    pub(super) fn change_files(
        &mut self,
        actions: Vec<(u32, FileAction)>,
        is_all_or_nothing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<u64>, Vec<Operation>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if actions.is_empty() {
            return then(self, None, Vec::new(), window, cx);
        }
        let count = actions.len();
        let operations = actions.into_iter().map(|(group, action)| FileOperation { group, action }).collect();
        let answer = workers::change(&self.root, |_| ChangeFiles { operations, is_all_or_nothing }, &Progress::default(), cx);
        let answer = async move {
            answer.await.unwrap_or_else(|error| {
                let failed = FileOperationDone { steps: Vec::new(), error: Some(error.0) };
                FilesChanged { command: None, operations: vec![failed; count] }
            })
        };
        self.go_on(answer.boxed(), window, cx, move |this, FilesChanged { command, operations }, window, cx| {
            let machine = this.root.machine();
            let done = |FileOperationDone { steps, error }| (FileStep::all_of(&machine, steps), error);
            let operations: Vec<Operation> = operations.into_iter().map(done).collect();
            operations.iter().for_each(|(steps, _)| this.follow(steps, false, cx));
            then(this, command, operations, window, cx);
        });
    }

    /// The editors of files follow what was done to them, or undone.
    pub(super) fn follow(&mut self, steps: &[FileStep], undone: bool, cx: &mut Context<Self>) {
        let mut follow = |step: &FileStep| match (step, undone) {
            (FileStep::Rename { old, new }, false) | (FileStep::Rename { old: new, new: old }, true) => self.renamed(old, new, cx),
            (FileStep::Delete(path, _), false) | (FileStep::Create(path, _) | FileStep::Copy(path, _), true) => self.close_under(path, cx),
            _ => {}
        };
        match undone {
            false => steps.iter().for_each(&mut follow),
            true => steps.iter().rev().for_each(follow),
        }
    }

    /// Closes the editors of a file, or of those in a folder, that is there no more.
    fn close_under(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        self.documents.retain(|document| !document.path.starts_with(path));
        while let Some(index) = self.tabs.iter().position(|tab| tab.is_file() && tab.path.starts_with(path)) {
            self.close(index, cx);
        }
    }

    /// Saves the texts of files that are to go, or those in folders, so that undoing brings them back. `then` gets one that can't
    /// be saved.
    pub(super) fn save_under(
        &mut self,
        paths: &[MachinePathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<MachinePathBuf>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let is_under = |open: &MachinePathBuf| paths.iter().any(|path| open.starts_with(path));
        let texts: Vec<MachinePathBuf> = self.document_paths().into_iter().filter(is_under).collect();
        self.save_changed(texts, window, cx, |this, unsaved, window, cx| then(this, unsaved.into_iter().next(), window, cx));
    }

    /// Saves documents whose changes they may not have told of yet. `then` gets those that stay unsaved.
    pub(super) fn save_changed(
        &mut self,
        paths: Vec<MachinePathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<MachinePathBuf>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        for path in &paths {
            if let Some(tab) = self.entry_mut(path) {
                tab.record(None, cx);
            }
        }
        let stored = paths.iter().cloned().map(Stored::Disk).collect();
        self.save_then(stored, window, cx, move |this, saved, window, cx| {
            let is_unsaved = |path: &MachinePathBuf| this.entry(path).and_then(|tab| tab.file.as_ref()).is_some_and(|state| state.dirty);
            let unsaved = if saved.is_complete() { Vec::new() } else { paths.into_iter().filter(is_unsaved).collect() };
            then(this, unsaved, window, cx);
        });
    }

    /// Reads those files again that are open.
    pub(super) fn reload_open(&mut self, paths: Vec<MachinePathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let open: Vec<_> = paths.into_iter().filter(|path| self.entry(path).is_some()).collect();
        if !open.is_empty() {
            self.reload(&open, window, cx);
        }
    }

    /// What files have, as far as it isn't as `known`.
    pub(super) fn read_unlike(&self, known: Vec<disk::Known>, cx: &mut Context<Self>) -> BoxFuture<'static, Vec<disk::Now>> {
        disk::read_changed(&self.root, &known, true, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_follow_the_steps() {
        let path = |text: &str| MachinePathBuf::from(text);
        let stamp = FileStamp { modified: 1, size: 0, is_read_only: false };
        let steps = [FileStep::Rename { old: path("/a"), new: path("/b") }, FileStep::Create(path("/b/new"), stamp)];
        let before = |of: &str| steps.iter().rev().try_fold(path(of), |path, step| step.before(path));
        assert_eq!(before("/b/x"), Some(path("/a/x")));
        assert_eq!(before("/b"), Some(path("/a")));
        assert_eq!(before("/bc"), Some(path("/bc")));
        assert_eq!(before("/b/new"), None);
        assert!(steps[1].leads_to(&path("/b/new"), Some(FileStamp { is_read_only: true, ..stamp })));
        assert!(!steps[1].leads_to(&path("/b/new"), Some(FileStamp { modified: 2, ..stamp })) && !steps[1].leads_to(&path("/b/new"), None));
    }
}
