// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedo.java
// - platform/lvcs-impl/src/com/intellij/openapi/command/impl/FileUndoProvider.java
// - platform/lsp/src/api/customization/LspIntentionAction.kt
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/formove/PathsVerifier.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/history/actions/GetVersionAction.java

//! Carries out commands on files, and has what undoing them needs.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use jolt_protocol::{
    ChangeFiles, CheckFileCommand, ContentHash, FileAction, FileCommandRepeated, FileContents, FileObstacles, FileOperationDone, FileStamp,
    FileStep, FilesChanged, ForgetFileCommands, IfFileExists, PathKind, PathType, RepeatFileCommand, WorkerPath,
};

use crate::{files, path_buf, trash};

/// The most that is kept of what a step deletes or replaces.
const MOST_KEPT: u64 = 20 << 20;

/// The commands that Jolt can still undo or redo.
pub struct FileCommands {
    /// The number of the last one.
    last: AtomicU64,
    done: Mutex<HashMap<u64, Arc<Mutex<Vec<Step>>>>>,
}

impl Default for FileCommands {
    fn default() -> Self {
        Self { last: AtomicU64::new(crate::first_number()), done: Mutex::default() }
    }
}

/// What was done to a file.
pub enum Step {
    /// A file or link where there was nothing.
    Create {
        path: PathBuf,
        contents: Contents,
        made: Option<FileStamp>,
    },
    CreateFolder(PathBuf),
    Rename {
        old: PathBuf,
        new: PathBuf,
    },
    /// With all that was there, unless that was too much.
    Delete(PathBuf, Option<Vec<Kept>>),
    Copy {
        old: PathBuf,
        new: PathBuf,
        made: Option<FileStamp>,
    },
    /// What the file had is there unless that was too much.
    Write {
        path: PathBuf,
        before: Option<Arc<[u8]>>,
        after: Arc<[u8]>,
        made: Option<FileStamp>,
    },
    /// Whether a file can be run, which was the other way round.
    SetExecutable(PathBuf, bool),
}

/// What a file or link has.
pub enum Contents {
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
            Self::File(bytes) => write_new(path, bytes),
            Self::Link(target) => make_link(target, path),
        }
    }
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::File::create_new(path).and_then(|mut file| io::Write::write_all(&mut file, bytes))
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

/// Whether two metadata are of one file, as when only the case of its name differs on a file system that ignores that.
pub fn is_same_file(a: &Path, b: &Path) -> bool {
    identity(a).is_some_and(|a| Some(a) == identity(b))
}

fn identity(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let metadata = fs::metadata(path).ok()?;
        Some(format!("{}:{}", metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    Some(dunce::canonicalize(path).ok()?.to_string_lossy().to_lowercase())
}

/// `ReadPathKinds`
pub fn kind(path: &WorkerPath) -> PathKind {
    let path = path_buf(path);
    let metadata = fs::metadata(&path).ok();
    let r#type = match &metadata {
        None => PathType::Missing,
        Some(metadata) if metadata.is_file() => PathType::File,
        Some(metadata) if metadata.is_dir() => PathType::Folder,
        Some(_) => PathType::Other,
    };
    PathKind {
        r#type,
        is_link: path.is_symlink(),
        is_read_only: metadata.as_ref().is_some_and(|metadata| metadata.permissions().readonly()),
        is_executable: is_executable(&path),
        identity: identity(&path),
    }
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        path.metadata().is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

fn stamp(path: &Path) -> Option<FileStamp> {
    fs::metadata(path).ok().map(|metadata| files::stamp(&metadata))
}

/// Whether nothing was written since; that it may be written to doesn't count.
fn is_as_made(path: &Path, made: Option<FileStamp>) -> bool {
    let times = |stamp: FileStamp| (stamp.modified, stamp.size);
    stamp(path).map(times) == made.map(times)
}

/// A deleted file or folder.
pub struct Kept {
    path: PathBuf,
    content: Content,
    permissions: Option<fs::Permissions>,
}

enum Content {
    Folder,
    File(Vec<u8>),
    Link(PathBuf),
}

fn told(path: &Path) -> WorkerPath {
    WorkerPath::of_this_computer(path)
}

fn at<E: std::fmt::Display>(path: &Path) -> impl FnOnce(E) -> String {
    move |error| format!("{}: {error}", path.display())
}

/// Whether there is something at the path, a broken link too.
pub fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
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

fn kept(path: &Path) -> Result<Option<Vec<Kept>>, String> {
    let mut kept = Vec::new();
    Ok(keep(path, &mut MOST_KEPT.clone(), &mut kept).map_err(at(path))?.map(|()| kept))
}

fn put_back(kept: &[Kept]) -> Result<(), String> {
    for Kept { path, content, .. } in kept {
        match content {
            Content::Folder => fs::create_dir(path),
            Content::File(bytes) => write_new(path, bytes),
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

fn move_to_trash(path: &Path) -> Result<(), String> {
    trash::delete(path);
    if is_there(path) { Err(format!("cannot delete {}", path.display())) } else { Ok(()) }
}

/// Replaces what a file has, unless it has changed.
fn write_over(path: &Path, known: &[u8], bytes: &[u8]) -> Result<(), String> {
    match files::replace(path, Some(ContentHash::of(known)), bytes) {
        Ok(true) => files::settle(&[path.to_owned()]),
        Ok(false) => {}
        Err(files::Failure::Conflict) => return Err(format!("{} has changed", path.display())),
        Err(files::Failure::Write(error)) => return Err(at(path)(error)),
    }
    Ok(())
}

impl Step {
    pub fn create_folder(path: &Path) -> Result<Self, String> {
        fs::create_dir(path).map_err(at(path))?;
        Ok(Self::CreateFolder(path.to_owned()))
    }

    fn create(path: &Path, contents: Contents) -> Result<Self, String> {
        contents.make(path).map_err(at(path))?;
        Ok(Self::Create { path: path.to_owned(), contents, made: stamp(path) })
    }

    /// Copies a file to where there is none.
    pub fn copy(old: &Path, new: &Path) -> Result<Self, String> {
        let mut step = Self::Copy { old: old.to_owned(), new: new.to_owned(), made: None };
        step.redo()?;
        Ok(step)
    }

    fn delete(path: &Path) -> Result<Self, String> {
        let kept = kept(path)?;
        move_to_trash(path)?;
        Ok(Self::Delete(path.to_owned(), kept))
    }

    /// Takes a file away for another in its place. It goes to the trash only if undoing couldn't bring it back.
    pub fn make_room(path: &Path) -> Result<Self, String> {
        let Some(kept) = kept(path)? else { return Self::delete(path) };
        fs::remove_file(path).map_err(at(path))?;
        Ok(Self::Delete(path.to_owned(), Some(kept)))
    }

    fn redo(&mut self) -> Result<(), String> {
        match self {
            Self::Create { path, contents, made } => {
                contents.make(path).map_err(at(path))?;
                *made = stamp(path);
            }
            Self::CreateFolder(path) => fs::create_dir(&path).map_err(at(path))?,
            Self::Rename { old, new } => fs::rename(&old, new).map_err(at(old))?,
            Self::Delete(path, _) => move_to_trash(path)?,
            Self::Copy { old, new, made } => {
                if is_there(new) {
                    return Err(already_exists(new));
                }
                fs::copy(&old, &new).map_err(at(old))?;
                *made = stamp(new);
            }
            Self::Write { path, before, after, made } => {
                match before {
                    Some(before) => write_over(path, before, after)?,
                    None => fs::write(&path, after).map_err(at(path))?,
                }
                *made = stamp(path);
            }
            Self::SetExecutable(path, executable) => set_executable(path, *executable).map_err(at(path))?,
        }
        Ok(())
    }

    fn undo(&self) -> Result<(), String> {
        match self {
            Self::Create { path, .. } | Self::Copy { new: path, .. } => fs::remove_file(path).map_err(at(path)),
            // Only if nothing else came into it.
            Self::CreateFolder(path) => {
                fs::remove_dir(path).unwrap_or_else(|error| log::info!("{} stays: {error}", path.display()));
                Ok(())
            }
            Self::Rename { old, new } => fs::rename(new, old).map_err(at(new)),
            Self::Delete(_, kept) => put_back(kept.as_deref().unwrap_or_default()),
            Self::Write { path, before: Some(before), after, .. } => write_over(path, after, before),
            Self::Write { before: None, .. } => Ok(()),
            Self::SetExecutable(path, executable) => set_executable(path, !executable).map_err(at(path)),
        }
    }

    pub fn told(&self) -> FileStep {
        let made = |made: &Option<FileStamp>| made.unwrap_or(FileStamp { modified: 0, size: 0, is_read_only: false });
        match self {
            Self::Create { path, made: stamp, .. } => FileStep::Create { path: told(path), stamp: made(stamp) },
            Self::CreateFolder(path) => FileStep::CreateFolder(told(path)),
            Self::Rename { old, new } => FileStep::Rename { old: told(old), new: told(new) },
            Self::Delete(path, kept) => {
                let files = kept.iter().flatten().filter(|kept| !matches!(kept.content, Content::Folder));
                FileStep::Delete { path: told(path), files: files.map(|kept| told(&kept.path)).collect() }
            }
            Self::Copy { old, new, made: stamp } => FileStep::Copy { old: told(old), new: told(new), stamp: made(stamp) },
            Self::Write { path, before, made: stamp, .. } => {
                FileStep::Write { path: told(path), stamp: made(stamp), before: before.as_ref().map(|before| before.to_vec()) }
            }
            Self::SetExecutable(path, _) => FileStep::SetExecutable(told(path)),
        }
    }
}

/// IdeCoreBundle `vfs.target.already.exists.error`.
fn already_exists(path: &Path) -> String {
    format!("Target \"{}\" already exists", path.display())
}

/// `findOrCreateParentDir`.
fn create_folders(path: &Path, done: &mut Vec<Step>) -> Result<(), String> {
    let missing: Vec<_> = path.ancestors().skip(1).take_while(|folder| !folder.exists()).collect();
    for folder in missing.into_iter().rev() {
        done.push(Step::create_folder(folder)?);
    }
    Ok(())
}

/// Takes away what is in the way at `path`. False if the operation is to be left out.
fn clear(path: &Path, if_exists: IfFileExists, done: &mut Vec<Step>) -> Result<bool, String> {
    match if_exists {
        IfFileExists::Skip => return Ok(false),
        IfFileExists::Overwrite if !path.is_dir() => done.push(Step::delete(path)?),
        IfFileExists::Overwrite | IfFileExists::Fail => return Err(already_exists(path)),
    }
    Ok(true)
}

fn carry_out(action: &FileAction, done: &mut Vec<Step>) -> Result<(), String> {
    match action {
        FileAction::Create { path, content, if_exists } => {
            let path = path_buf(path);
            if is_there(&path) && !clear(&path, *if_exists, done)? {
                return Ok(());
            }
            create_folders(&path, done)?;
            done.push(Step::create(&path, Contents::File(content[..].into()))?);
        }
        FileAction::CreateFolder(path) => {
            let path = path_buf(path);
            create_folders(&path, done)?;
            done.push(Step::create_folder(&path)?);
        }
        FileAction::Rename { old, new, if_exists } => {
            let (old, new) = (path_buf(old), path_buf(new));
            let is_taken = is_there(&new) && !is_same_file(&old, &new);
            if is_taken && *if_exists == IfFileExists::Fail {
                return Err(already_exists(&new));
            }
            if !is_there(&old) {
                return Err(format!("{} doesn't exist", old.display()));
            }
            if is_taken && !clear(&new, *if_exists, done)? {
                return Ok(());
            }
            create_folders(&new, done)?;
            let mut step = Step::Rename { old, new };
            step.redo()?;
            done.push(step);
        }
        FileAction::Delete { path, is_recursive } => {
            let path = path_buf(path);
            if !is_there(&path) {
                return Ok(());
            }
            let is_folder = path.is_dir() && !path.is_symlink();
            if is_folder && !is_recursive && fs::read_dir(&path).map_err(at(&path))?.next().is_some() {
                return Err(format!("{} is not empty", path.display()));
            }
            done.push(Step::delete(&path)?);
        }
        FileAction::Remove(path) => done.push(Step::make_room(&path_buf(path))?),
        FileAction::Write { path, contents } => write(&path_buf(path), contents, done)?,
        FileAction::SetExecutable { path, is_executable: executable } => {
            let path = path_buf(path);
            if cfg!(unix) && is_executable(&path) != *executable {
                let mut step = Step::SetExecutable(path, *executable);
                step.redo()?;
                done.push(step);
            }
        }
    }
    Ok(())
}

/// Gives a file these contents, or makes it (`GetVersionAction.write`).
fn write(path: &Path, contents: &FileContents, done: &mut Vec<Step>) -> Result<(), String> {
    let contents = match contents {
        FileContents::File(bytes) => Contents::File(bytes[..].into()),
        FileContents::Link(target) => Contents::Link(target.into()),
    };
    let after = match contents {
        Contents::File(bytes) if is_there(path) && !path.is_symlink() => bytes,
        // A link has nothing to write to.
        contents => {
            if is_there(path) {
                done.push(Step::make_room(path)?);
            }
            create_folders(path, done)?;
            done.push(Step::create(path, contents)?);
            return Ok(());
        }
    };
    let before = fs::read(path).map_err(at(path))?;
    if before[..] != after[..] {
        let before = (before.len() as u64 <= MOST_KEPT).then(|| before.into());
        let mut step = Step::Write { path: path.to_owned(), before, after, made: None };
        step.redo()?;
        done.push(step);
    }
    Ok(())
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

impl FileCommands {
    pub fn change(&self, request: &ChangeFiles) -> FilesChanged {
        let mut steps = Vec::new();
        let mut operations = Vec::new();
        let mut failed = HashSet::new();
        for operation in &request.operations {
            if failed.contains(&operation.group) {
                operations.push(FileOperationDone::default());
                continue;
            }
            let mut done = Vec::new();
            let error = carry_out(&operation.action, &mut done).err();
            operations.push(FileOperationDone { steps: done.iter().map(Step::told).collect(), error: error.clone() });
            steps.extend(done);
            if error.is_some() {
                failed.insert(operation.group);
                if request.is_all_or_nothing {
                    for step in steps.drain(..).rev() {
                        step.undo().unwrap_or_else(|error| log::error!("cannot take back a change: {error}"));
                    }
                    operations.iter_mut().for_each(|operation| operation.steps.clear());
                    break;
                }
            }
        }
        FilesChanged { command: self.add(steps), operations }
    }

    /// A number for what was done, unless that is nothing.
    pub fn add(&self, steps: Vec<Step>) -> Option<u64> {
        if steps.is_empty() {
            return None;
        }
        let number = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        lock(&self.done).insert(number, Arc::new(Mutex::new(steps)));
        Some(number)
    }

    fn get(&self, command: u64) -> Option<Arc<Mutex<Vec<Step>>>> {
        lock(&self.done).get(&command).cloned()
    }

    pub fn repeat(&self, request: &RepeatFileCommand) -> FileCommandRepeated {
        let Some(steps) = self.get(request.command) else {
            return FileCommandRepeated { steps: Vec::new(), error: Some("It is not known any more".into()) };
        };
        let (mut steps, mut done) = (lock(&steps), 0);
        let count = steps.len();
        let result = if request.is_redo {
            steps.iter_mut().try_for_each(|step| step.redo().inspect(|()| done += 1))
        } else {
            steps.iter().rev().try_for_each(|step| step.undo().inspect(|()| done += 1))
        };
        let repeated = if request.is_redo { &steps[..done] } else { &steps[count - done..] };
        FileCommandRepeated { steps: repeated.iter().map(Step::told).collect(), error: result.err() }
    }

    pub fn forget(&self, request: &ForgetFileCommands) {
        let mut done = lock(&self.done);
        request.commands.iter().for_each(|command| _ = done.remove(command));
    }

    pub fn check(&self, request: &CheckFileCommand) -> Option<FileObstacles> {
        let steps = self.get(request.command)?;
        let steps = lock(&steps);
        let checked: HashSet<PathBuf> = request.checked.iter().map(path_buf).collect();
        Some(obstacles(&steps, request.is_redo, &checked))
    }
}

/// What the steps find on disk, those before them having been made. Changed files are `collectClashingActions`, those of which
/// too little is known `isUndoable`.
fn obstacles(steps: &[Step], redo: bool, checked: &HashSet<PathBuf>) -> FileObstacles {
    let (mut changed, mut not_undoable) = (Vec::new(), Vec::new());
    let (mut made, mut gone) = (Vec::new(), Vec::new());
    let steps: Vec<&Step> = if redo { steps.iter().collect() } else { steps.iter().rev().collect() };
    let is_unchecked = |path: &PathBuf| !checked.contains(path);
    for step in steps {
        let (needed, free) = match step {
            Step::SetExecutable(path, _) => (Some(path), None),
            Step::Write { path, before, after, .. } => {
                match (before, redo) {
                    (None, false) => not_undoable.push(path.clone()),
                    (Some(before), _) if is_unchecked(path) => {
                        let expected = if redo { before } else { after };
                        // One that isn't there is told of below.
                        if fs::read(path).is_ok_and(|now| now[..] != expected[..]) {
                            changed.push(path.clone());
                        }
                    }
                    _ => {}
                }
                (Some(path), None)
            }
            Step::Create { path, contents, .. } => {
                if !redo && is_unchecked(path) && is_there(path) && !contents.are_at(path) {
                    changed.push(path.clone());
                }
                if redo { (None, Some(path)) } else { (Some(path), None) }
            }
            Step::CreateFolder(path) => (None, Some(path).filter(|_| redo)),
            Step::Copy { old, new, made } => {
                if !redo && is_unchecked(new) && is_there(new) && !is_as_made(new, *made) {
                    changed.push(new.clone());
                }
                // The one it is copied from stays.
                if redo && !is_there(old) {
                    changed.push(old.clone());
                }
                if redo { (None, Some(new)) } else { (Some(new), None) }
            }
            Step::Rename { old, new } => {
                let (from, to) = if redo { (old, new) } else { (new, old) };
                (Some(from), Some(to).filter(|to| !is_same_file(from, to)))
            }
            Step::Delete(path, kept) => {
                if !redo && kept.is_none() {
                    not_undoable.push(path.clone());
                }
                if redo { (Some(path), None) } else { (None, Some(path)) }
            }
        };
        if let Some(path) = needed.filter(|path| !is_there(path) && !made.iter().any(|made| path.starts_with(made))) {
            changed.push(path.clone());
        }
        if let Some(path) = free.filter(|path| is_there(path) && !gone.iter().any(|gone| path.starts_with(gone))) {
            changed.push(path.clone());
        }
        gone.extend(needed);
        made.extend(free);
    }
    changed.dedup();
    let all = |paths: Vec<PathBuf>| paths.iter().map(|path| told(path)).collect();
    FileObstacles { changed: all(changed), not_undoable: all(not_undoable) }
}

#[cfg(test)]
mod tests {
    use jolt_protocol::FileOperation;

    use super::*;

    fn operations(actions: Vec<FileAction>) -> Vec<FileOperation> {
        actions.into_iter().map(|action| FileOperation { group: 0, action }).collect()
    }

    fn create(path: &Path, content: &str, if_exists: IfFileExists) -> FileAction {
        FileAction::Create { path: told(path), content: content.into(), if_exists }
    }

    #[test]
    fn what_is_deleted_comes_back() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("a");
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
    }

    #[test]
    fn a_command_is_undone_and_redone() {
        let root = tempfile::tempdir().unwrap();
        let path = |name: &str| root.path().join(name);
        fs::write(path("one"), "1").unwrap();
        fs::write(path("other"), "2").unwrap();
        let commands = FileCommands::default();
        let changed = commands.change(&ChangeFiles {
            operations: operations(vec![
                create(&path("new/folder/file"), "text", IfFileExists::Fail),
                create(&path("one"), "", IfFileExists::Skip),
                FileAction::Rename { old: told(&path("one")), new: told(&path("new/one")), if_exists: IfFileExists::Fail },
                FileAction::Write { path: told(&path("other")), contents: FileContents::File(b"3".to_vec()) },
            ]),
            is_all_or_nothing: true,
        });
        assert_eq!(changed.operations.iter().map(|operation| operation.steps.len()).collect::<Vec<_>>(), [3, 0, 1, 1]);
        let command = changed.command.unwrap();
        let check = |is_redo| commands.check(&CheckFileCommand { command, is_redo, checked: Vec::new() }).unwrap();
        assert_eq!(check(false), FileObstacles::default());
        // What changed since is in the way of undoing it, and what is there again of redoing it.
        fs::write(path("other"), "4").unwrap();
        assert_eq!(check(false).changed, [told(&path("other"))]);
        fs::write(path("other"), "3").unwrap();
        let undone = commands.repeat(&RepeatFileCommand { command, is_redo: false });
        assert_eq!((undone.steps.len(), undone.error), (5, None));
        assert!(!path("new").exists() && fs::read(path("one")).unwrap() == b"1" && fs::read(path("other")).unwrap() == b"2");
        assert_eq!(check(true), FileObstacles::default());
        fs::create_dir(path("new")).unwrap();
        assert_eq!(check(true).changed, [told(&path("new"))]);
        fs::remove_dir(path("new")).unwrap();
        assert_eq!(commands.repeat(&RepeatFileCommand { command, is_redo: true }).error, None);
        assert_eq!(fs::read(path("new/folder/file")).unwrap(), b"text");
        commands.forget(&ForgetFileCommands { commands: vec![command] });
        assert!(commands.check(&CheckFileCommand { command, is_redo: false, checked: Vec::new() }).is_none());
    }

    #[test]
    fn a_failure_takes_everything_back_or_ends_its_group() {
        let root = tempfile::tempdir().unwrap();
        let path = |name: &str| root.path().join(name);
        fs::write(path("one"), "1").unwrap();
        let commands = FileCommands::default();
        let mut request = ChangeFiles {
            operations: operations(vec![
                create(&path("a/new"), "", IfFileExists::Fail),
                create(&path("one"), "", IfFileExists::Fail),
                create(&path("b"), "", IfFileExists::Fail),
            ]),
            is_all_or_nothing: true,
        };
        let changed = commands.change(&request);
        assert!(changed.command.is_none() && !path("a").exists() && !path("b").exists());
        assert!(changed.operations.len() == 2 && changed.operations[1].error.as_ref().unwrap().contains("already exists"));
        request.is_all_or_nothing = false;
        request.operations[2].group = 1;
        request.operations.insert(2, FileOperation { group: 0, action: create(&path("c"), "", IfFileExists::Fail) });
        let changed = commands.change(&request);
        assert!(changed.command.is_some() && path("a/new").exists() && path("b").exists() && !path("c").exists());
        assert_eq!(changed.operations.iter().map(|operation| operation.steps.len()).collect::<Vec<_>>(), [2, 0, 0, 1]);
    }
}
