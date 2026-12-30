// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileDocumentManagerImpl.java
// - platform/util/src/com/intellij/util/io/SafeFileOutputStream.java
// - platform/ide-core/src/com/intellij/util/io/ReadOnlyAttributeUtil.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/MemoryDiskConflictResolver.java

//! Reads and writes the files that Jolt has open.

use std::collections::BTreeSet;
use std::fs::{self, Metadata};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use jolt_protocol::{
    ContentHash, FileChange, FileOnDisk, FileSaved, FileStamp, FileToSave, FileToggled, KnownFile, OverwriteFile, ReadChangedFiles,
    ReadFile, SaveFiles, ToggleFilesReadOnly, WorkerPath,
};
use tempfile::NamedTempFile;

const OTHER_SYSTEM: &str = "The path is not valid on this system";

pub fn stamp(metadata: &Metadata) -> FileStamp {
    let modified = metadata.modified().ok().and_then(|modified| modified.duration_since(UNIX_EPOCH).ok());
    FileStamp {
        modified: modified.map_or(0, |modified| modified.as_nanos() as u64),
        size: metadata.len(),
        is_read_only: metadata.permissions().readonly(),
    }
}

pub fn read(request: &ReadFile) -> FileOnDisk {
    request.path.to_path_buf().map_or_else(|| FileOnDisk::Failed(OTHER_SYSTEM.into()), |path| on_disk(&path, request.most))
}

fn on_disk(path: &Path, most: u64) -> FileOnDisk {
    // The stamp comes first, so that a change while the file is read is noticed later.
    let stamp = match metadata(path) {
        Ok(Some(metadata)) => stamp(&metadata),
        Ok(None) => return FileOnDisk::Missing,
        Err(error) => return FileOnDisk::Failed(error.to_string()),
    };
    if stamp.size > most {
        return FileOnDisk::TooLarge(stamp);
    }
    match fs::read(path) {
        Ok(content) => FileOnDisk::Content { stamp, content },
        Err(error) if error.kind() == io::ErrorKind::NotFound => FileOnDisk::Missing,
        Err(error) => FileOnDisk::Failed(error.to_string()),
    }
}

/// `None` for a file that is missing.
fn metadata(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::metadata(path) {
        Ok(metadata) if !metadata.is_file() => Err(io::Error::other("Not a regular file")),
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn read_changed(request: &ReadChangedFiles) -> Vec<FileChange> {
    request.files.iter().map(|file| change(file, request)).collect()
}

fn change(file: &KnownFile, request: &ReadChangedFiles) -> FileChange {
    let Some(path) = file.path.to_path_buf() else { return FileChange::File(FileOnDisk::Failed(OTHER_SYSTEM.into())) };
    if !request.is_thorough && metadata(&path).is_ok_and(|metadata| metadata.as_ref().map(stamp) == file.stamp) {
        return FileChange::None;
    }
    match on_disk(&path, request.most) {
        FileOnDisk::Missing if file.stamp.is_none() => FileChange::None,
        FileOnDisk::Content { stamp, content } if file.hash == Some(ContentHash::of(&content)) => match file.stamp == Some(stamp) {
            true => FileChange::None,
            false => FileChange::Stamp(stamp),
        },
        FileOnDisk::TooLarge(stamp) if file.stamp == Some(stamp) => FileChange::None,
        FileOnDisk::TooLarge(stamp) if file.stamp.is_none() && file.hash.is_some() && hash(&path).ok() == Some(file.hash) => {
            FileChange::Stamp(stamp)
        }
        other => FileChange::File(other),
    }
}

pub fn save(request: &SaveFiles) -> Vec<FileSaved> {
    let mut written = Vec::new();
    let saved = request.files.iter().map(|file| save_one(file, request.most, &mut written)).collect();
    settle(&written);
    saved
}

fn save_one(file: &FileToSave, most: u64, written: &mut Vec<PathBuf>) -> FileSaved {
    let Some(path) = file.path.to_path_buf() else { return FileSaved::Failed(OTHER_SYSTEM.into()) };
    match replace(&path, file.expected, &file.content) {
        Ok(is_written) => {
            let metadata = fs::metadata(&path);
            if is_written {
                written.push(path);
            }
            metadata.map_or_else(|error| FileSaved::Failed(error.to_string()), |metadata| FileSaved::Saved(stamp(&metadata)))
        }
        Err(Failure::Conflict) => FileSaved::Changed(on_disk(&path, most)),
        Err(Failure::Write(error)) => FileSaved::Failed(error.to_string()),
    }
}

pub fn toggle_read_only(request: &ToggleFilesReadOnly) -> Vec<FileToggled> {
    let toggled = |path: &WorkerPath| {
        let path = path.to_path_buf().ok_or_else(|| io::Error::other(OTHER_SYSTEM))?;
        toggle(&path)?;
        fs::metadata(&path)
    };
    let answer = |path| match toggled(path) {
        Ok(metadata) => FileToggled::Toggled(stamp(&metadata)),
        Err(error) => FileToggled::Failed(error.to_string()),
    };
    request.paths.iter().map(answer).collect()
}

/// `ReadOnlyAttributeUtil.setReadOnlyAttribute` for local files and folders.
fn toggle(path: &Path) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // set_readonly(false) on Unix grants write access to everyone.
        let mode = permissions.mode();
        permissions.set_mode(if permissions.readonly() { mode | 0o200 } else { mode & !0o222 });
    }
    #[cfg(not(unix))]
    permissions.set_readonly(!permissions.readonly());
    fs::set_permissions(path, permissions)
}

#[derive(Debug)]
pub enum Failure {
    /// The file doesn't have the content that was to be replaced.
    Conflict,
    Write(io::Error),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Write(error)
    }
}

/// The hash of what a file has, even when a process preserved its times or its length. `None` if it is missing.
fn hash(path: &Path) -> io::Result<Option<ContentHash>> {
    metadata(path)?.map(|_| fs::read(path).map(|content| ContentHash::of(&content))).transpose()
}

/// Stages the content beside the target, flushes it, then replaces the file. A link is resolved, not replaced. It never splits
/// hard links silently, nor does it raise permissions. [`settle`] makes it last. Whether the file had other content.
pub fn replace(path: &Path, expected: Option<ContentHash>, content: &[u8]) -> Result<bool, Failure> {
    let current = hash(path)?;
    if current == Some(ContentHash::of(content)) {
        return Ok(false);
    }
    if current != expected {
        return Err(Failure::Conflict);
    }
    let target = if expected.is_some() { path.canonicalize()? } else { path.to_owned() };
    let parent = target.parent().ok_or_else(|| io::Error::other("Missing parent directory"))?;
    let mut staged = NamedTempFile::new_in(parent)?;
    staged.write_all(content)?;
    if expected.is_some() {
        let metadata = target.metadata()?;
        if metadata.permissions().readonly() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "File is read-only").into());
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&metadata) > 1 {
            return Err(io::Error::other("Cannot safely replace a file with multiple hard links").into());
        }
        fs::OpenOptions::new().write(true).open(&target)?;
        staged.as_file().set_permissions(metadata.permissions())?;
    }
    hand_over(staged.as_file())?;
    if expected.is_some() {
        if hash(&target)? != expected || path.canonicalize()? != target {
            return Err(Failure::Conflict);
        }
        staged.persist(&target).map_err(|error| error.error)?;
    } else {
        staged.persist_noclobber(&target).map_err(|error| error.error)?;
    }
    Ok(true)
}

/// `OverwriteFile`
pub fn write(request: &OverwriteFile) -> io::Result<()> {
    let path = request.path.to_path_buf().ok_or_else(|| io::Error::other(OTHER_SYSTEM))?;
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, &request.content)
}

/// Gives what was written to the drive. On macOS it may stay in the drive's own memory, as emptying that takes some
/// milliseconds.
fn hand_over(file: &fs::File) -> io::Result<()> {
    #[cfg(unix)]
    return Ok(rustix::fs::fsync(file)?);
    #[cfg(not(unix))]
    file.sync_all()
}

/// Makes what [`replace`] did to files last through a loss of power.
pub fn settle(paths: &[PathBuf]) {
    // Windows can't open folders so.
    if cfg!(unix) {
        let targets = paths.iter().filter_map(|path| path.canonicalize().ok());
        let folders: BTreeSet<_> = targets.filter_map(|target| target.parent().map(Path::to_owned)).collect();
        let folders: Vec<_> = folders.iter().filter_map(|folder| fs::File::open(folder).ok()).collect();
        if let Some((last, others)) = folders.split_last() {
            others.iter().for_each(|folder| _ = hand_over(folder));
            // Empties the drive's memory, whatever it is of.
            _ = last.sync_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::on_worker;

    fn write(path: &Path, expected: Option<&[u8]>, content: &[u8]) -> FileSaved {
        let file = FileToSave { path: on_worker(path), expected: expected.map(ContentHash::of), content: content.to_vec() };
        save(&SaveFiles { files: vec![file], most: 100 }).remove(0)
    }

    #[test]
    fn detects_same_size_and_deleted_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("text");
        fs::write(&path, b"two").unwrap();
        let FileSaved::Changed(FileOnDisk::Content { content, .. }) = write(&path, Some(b"one"), b"new") else { panic!("written") };
        assert_eq!((&*content, &*fs::read(&path).unwrap()), (&b"two"[..], &b"two"[..]));
        // Saving the same once more does no harm.
        for _ in 0..2 {
            assert!(matches!(write(&path, Some(b"two"), b"new"), FileSaved::Saved(_)));
            assert_eq!(fs::read(&path).unwrap(), b"new");
        }
        fs::remove_file(&path).unwrap();
        assert_eq!(write(&path, Some(b"new"), b"more"), FileSaved::Changed(FileOnDisk::Missing));
        assert!(!path.exists());
        assert!(matches!(write(&path, None, b"restore"), FileSaved::Saved(_)));
        assert!(matches!(write(&path, None, b"other"), FileSaved::Changed(_)));
    }

    #[test]
    fn reads_only_what_has_changed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("text");
        let ask = |known: Option<(FileStamp, &[u8])>, is_thorough| {
            let (stamp, hash) = known.map(|(stamp, content)| (stamp, ContentHash::of(content))).unzip();
            let files = vec![KnownFile { path: on_worker(&path), stamp, hash }];
            read_changed(&ReadChangedFiles { files, most: 4, is_thorough }).remove(0)
        };
        assert_eq!(ask(None, true), FileChange::None);
        fs::write(&path, "one").unwrap();
        let FileChange::File(FileOnDisk::Content { stamp, content }) = ask(None, false) else { panic!("not read") };
        assert_eq!(content, b"one");
        assert_eq!((ask(Some((stamp, b"one")), false), ask(Some((stamp, b"one")), true)), (FileChange::None, FileChange::None));
        // The same stamp hides other content unless all is read.
        assert_eq!(ask(Some((stamp, b"two")), false), FileChange::None);
        assert!(matches!(ask(Some((stamp, b"two")), true), FileChange::File(FileOnDisk::Content { .. })));
        let older = FileStamp { modified: 1, ..stamp };
        assert_eq!(ask(Some((older, b"one")), false), FileChange::Stamp(stamp));
        fs::write(&path, "large").unwrap();
        assert!(matches!(ask(Some((older, b"one")), false), FileChange::File(FileOnDisk::TooLarge(FileStamp { size: 5, .. }))));
        fs::remove_file(&path).unwrap();
        assert_eq!(ask(Some((stamp, b"one")), false), FileChange::File(FileOnDisk::Missing));
        let folder = read(&ReadFile { path: on_worker(dir.path()), most: 4 });
        assert!(matches!(folder, FileOnDisk::Failed(_)));
    }

    #[cfg(unix)]
    #[test]
    fn unlocking_grants_only_owner_write_and_preserves_execute_bits() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("script");
        fs::write(&file, "test").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o775)).unwrap();
        for (is_read_only, mode) in [(true, 0o555), (false, 0o755)] {
            let toggled = toggle_read_only(&ToggleFilesReadOnly { paths: vec![on_worker(&file)] }).remove(0);
            assert!(matches!(toggled, FileToggled::Toggled(stamp) if stamp.is_read_only == is_read_only));
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, mode);
        }
    }

    #[cfg(unix)]
    #[test]
    fn preserves_symlinks_and_modes_and_rejects_readonly() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("script");
        let link = dir.path().join("link");
        fs::write(&path, b"a").unwrap();
        symlink(&path, &link).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
        assert!(matches!(write(&link, Some(b"a"), b"b"), FileSaved::Saved(_)));
        assert!(link.is_symlink());
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o750);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        assert!(matches!(write(&link, Some(b"b"), b"c"), FileSaved::Failed(_)));
        assert_eq!(fs::read(&path).unwrap(), b"b");
    }
}
