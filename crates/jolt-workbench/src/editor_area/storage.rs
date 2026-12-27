// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileDocumentManagerImpl.java
// - platform/util/src/com/intellij/util/io/SafeFileOutputStream.java
// - platform/ide-core/src/com/intellij/util/io/ReadOnlyAttributeUtil.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/MemoryDiskConflictResolver.java

use jolt_editor::{
    Document,
    charset::{Charset, Detected, detected},
    document::{CONTENT_LOAD_LIMIT, FileFormat, decode, decode_in},
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::BTreeSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tempfile::NamedTempFile;

#[derive(Debug)]
pub(super) enum Failure {
    /// The file doesn't hold the content the write was to replace.
    Conflict,
    Write(io::Error),
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::Write(e)
    }
}

/// `ReadOnlyAttributeUtil.setReadOnlyAttribute` for local files and folders.
pub(crate) fn toggle_read_only(path: &Path) -> io::Result<()> {
    let meta = fs::metadata(path)?;
    let mut permissions = meta.permissions();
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

/// Check the actual file even when a process preserved timestamps or byte length.
pub(super) fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::metadata(path) {
        Ok(m) if !m.is_file() => Err(io::Error::other("Not a regular file")),
        Ok(m) if m.len() > CONTENT_LOAD_LIMIT => Err(io::Error::other("File exceeds the editor size limit")),
        Ok(_) => fs::read(path).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => Ok(None),
        Err(e) => Err(e),
    }
}

/// Replaces a file's content, which lasts when this returns.
pub(super) fn write(path: &Path, expected: Option<&[u8]>, data: &[u8]) -> Result<(), Failure> {
    replace(path, expected, data)?;
    settle(&[path]);
    Ok(())
}

/// Stage beside the target, flush, then replace. Resolve symlinks rather than
/// replacing the link. Never silently split hard links or elevate permissions.
/// [`settle`] makes it last.
pub(super) fn replace(path: &Path, expected: Option<&[u8]>, data: &[u8]) -> Result<(), Failure> {
    if data.len() as u64 > CONTENT_LOAD_LIMIT {
        return Err(io::Error::other("File exceeds the editor size limit").into());
    }
    let current = read(path)?;
    if current.as_deref() == Some(data) {
        return Ok(());
    }
    if current.as_deref() != expected {
        return Err(Failure::Conflict);
    }
    let target = if expected.is_some() { path.canonicalize()? } else { path.to_owned() };
    let parent = target.parent().ok_or_else(|| io::Error::other("Missing parent directory"))?;
    let mut staged = NamedTempFile::new_in(parent)?;
    staged.write_all(data)?;
    if expected.is_some() {
        let meta = target.metadata()?;
        if meta.permissions().readonly() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "File is read-only").into());
        }
        #[cfg(unix)]
        if std::os::unix::fs::MetadataExt::nlink(&meta) > 1 {
            return Err(io::Error::other("Cannot safely replace a file with multiple hard links").into());
        }
        fs::OpenOptions::new().write(true).open(&target)?;
        staged.as_file().set_permissions(meta.permissions())?;
    }
    hand_over(staged.as_file())?;
    if expected.is_some() {
        let current = read(&target)?;
        if current.as_deref() != expected || path.canonicalize()? != target {
            return Err(Failure::Conflict);
        }
        staged.persist(&target).map_err(|e| e.error)?;
    } else {
        staged.persist_noclobber(&target).map_err(|e| e.error)?;
    }
    Ok(())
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
pub(super) fn settle(paths: &[impl AsRef<Path>]) {
    // Windows can't open folders so.
    if cfg!(unix) {
        let targets = paths.iter().filter_map(|path| path.as_ref().canonicalize().ok());
        let folders: BTreeSet<_> = targets.filter_map(|target| target.parent().map(Path::to_owned)).collect();
        let folders: Vec<_> = folders.iter().filter_map(|folder| fs::File::open(folder).ok()).collect();
        if let Some((last, others)) = folders.split_last() {
            others.iter().for_each(|folder| _ = hand_over(folder));
            // Empties the drive's memory, whatever it is of.
            _ = last.sync_all();
        }
    }
}

pub(super) struct FileState {
    pub saved: Arc<Document>,
    pub original: FileFormat,
    pub format: FileFormat,
    /// What in the file told its encoding (`LoadTextUtil.AutoDetectionReason`).
    pub detected: Option<Detected>,
    /// The file's bytes, if the text doesn't give them again: it was read in a wrong encoding.
    pub misread: Option<Arc<[u8]>>,
    /// Whether a file that was read in a wrong encoding is in the system's.
    pub fits_system: bool,
    /// The encoding that a text says it is in, for the last text asked about.
    declared: RefCell<Option<(Arc<Document>, Option<Charset>)>>,
    /// The text and the encoding whose characters were compared last, and the comparison if it goes on.
    pub checked: Option<(Arc<Document>, Charset, gpui::Task<()>)>,
    pub dirty: bool,
    pub recovered: bool,
    pub recovery: Arc<Recovery>,
    /// The file's content when Keep Memory Changes kept the document over it, which the next save
    /// replaces; none when the file holds what was last saved.
    pub kept_over: Option<Option<Vec<u8>>>,
    /// Whether the last save could not write it.
    pub failed: bool,
}

impl FileState {
    pub fn new(saved: Arc<Document>) -> Self {
        let fits = |bytes: &Arc<[u8]>| decode_in(bytes, jolt_settings::encodings::system()).misread.is_none();
        Self {
            fits_system: saved.misread.as_ref().is_some_and(fits),
            declared: Default::default(),
            checked: None,
            original: saved.format,
            format: crate::encodings::wanted_format(&saved, saved.format),
            detected: saved.detected,
            misread: saved.misread.clone(),
            saved,
            dirty: false,
            recovered: false,
            recovery: Arc::default(),
            kept_over: None,
            failed: false,
        }
    }
    pub fn changed(&mut self, doc: &Document) {
        // What a new file is to be isn't a change.
        let is_usual = [self.original, crate::encodings::wanted_format(&self.saved, self.original)].contains(&self.format);
        self.dirty = self.recovered || !is_usual || !self.saved.same_text(doc);
        if !self.dirty {
            self.clear();
        }
    }
    pub fn clear(&mut self) {
        self.recovery.clear();
    }

    /// The encoding that `text`, the file's, says it is in.
    pub fn declared(&self, text: &Arc<Document>) -> Option<Charset> {
        let mut last = self.declared.borrow_mut();
        if let Some((_, declared)) = last.as_ref().filter(|(of, _)| Arc::ptr_eq(of, text)) {
            return *declared;
        }
        let declared = text.declared_charset();
        *last = Some((text.clone(), declared));
        declared
    }

    /// The bytes that the text was read from, or last saved as.
    pub fn bytes(&self) -> Cow<'_, [u8]> {
        self.misread.as_deref().map_or_else(|| self.original.encode(&self.saved).into(), Cow::Borrowed)
    }

    /// What to write for `doc`. The bytes of a text in a wrong encoding stay while only their byte order mark changes, as adding or
    /// removing that doesn't come with the text in IntelliJ either.
    pub fn bytes_for(&self, doc: &Document) -> Vec<u8> {
        let (from, to) = (self.original, self.format);
        match &self.misread {
            Some(bytes) if (from.charset, from.endings) == (to.charset, to.endings) && self.saved.same_text(doc) => {
                let bom = |format: FileFormat| format.charset.possible_bom().filter(|_| format.bom).unwrap_or_default();
                [bom(to), bytes.strip_prefix(bom(from)).unwrap_or(bytes)].concat()
            }
            _ => to.encode(doc),
        }
    }

    /// `doc` was written as `bytes`.
    pub fn written(&mut self, doc: Arc<Document>, bytes: &[u8]) {
        (self.detected, self.misread) = (detected(bytes), None);
        self.saved = doc;
        self.failed = false;
        self.original = self.format;
        self.recovered = false;
        self.kept_over = None;
        self.dirty = false;
        self.clear();
    }
}

// Keep disk I/O and encoding off the typing path. Each task owns an immutable
// rope snapshot. An intervening edit, undo or save invalidates queued work.
#[derive(Default)]
pub(super) struct Recovery {
    revision: AtomicU64,
    journal: Mutex<Option<Journal>>,
}

impl Recovery {
    pub fn resume(journal: Journal) -> Self {
        Self { journal: Mutex::new(Some(journal)), ..Default::default() }
    }
    pub fn next(&self) -> u64 {
        self.revision.fetch_add(1, Ordering::SeqCst) + 1
    }
    pub fn store(&self, revision: u64, dir: &Path, path: &Path, format: FileFormat, doc: &Document) -> io::Result<()> {
        if self.revision.load(Ordering::SeqCst) != revision {
            return Ok(());
        }
        // In UTF-8, as the file's own encoding may lack characters of the text.
        let text = FileFormat { charset: Charset::UTF_8, bom: false, ..format }.encode(doc);
        let mut slot = self.journal.lock().unwrap();
        if self.revision.load(Ordering::SeqCst) == revision {
            *slot = Some(Journal::store(dir, slot.as_ref(), path, format, &text)?);
        }
        Ok(())
    }
    fn clear(&self) {
        self.next();
        if let Some(journal) = self.journal.lock().unwrap().take() {
            journal.delete();
        }
    }
}

/// A private unsaved snapshot, never written back to the original during
/// recovery. Keep the inode locked so concurrent instances skip live sessions.
pub(super) struct Journal {
    path: PathBuf,
    _lock: fs::File,
}

impl Journal {
    pub fn store(dir: &Path, previous: Option<&Self>, path: &Path, format: FileFormat, text: &[u8]) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let mut temp = NamedTempFile::new_in(dir)?;
        temp.as_file().try_lock()?;
        serde_json::to_writer(&mut temp, &json!({ "path": path, "charset": format.charset.name(), "bom": format.bom }))?;
        temp.write_all(b"\n")?;
        temp.write_all(text)?;
        let target = previous.map(|j| j.path.clone()).unwrap_or_else(|| temp.path().with_extension("recovery"));
        // Not `persist`: on Windows it can't replace the previous snapshot, which is still open for its lock.
        let (file, temp) = temp.keep()?;
        if let Err(e) = fs::rename(&temp, &target) {
            _ = fs::remove_file(&temp);
            return Err(e);
        }
        Ok(Self { path: target, _lock: file })
    }
    pub fn load(dir: &Path) -> Vec<(PathBuf, Arc<Document>, Self)> {
        use std::io::Read;
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if !entry.file_type().ok()?.is_file() || path.extension()? != "recovery" {
                    return None;
                }
                let mut file = fs::OpenOptions::new().read(true).write(true).open(&path).ok()?;
                file.try_lock().ok()?;
                let mut bytes = vec![];
                file.read_to_end(&mut bytes).ok()?;
                let n = bytes.iter().position(|b| *b == b'\n')?;
                let header: Value = serde_json::from_slice(&bytes[..n]).ok()?;
                let bytes = &bytes[n + 1..];
                let path_in = |value: &Value| Some(PathBuf::from(value.as_str()?)).filter(|path| path.is_absolute());
                let (target, doc) = match &header {
                    // As it was before there were other encodings than Unicode's.
                    Value::String(_) => {
                        let target = path_in(&header)?;
                        let doc = decode(bytes, &target)?;
                        (target, doc)
                    }
                    _ => {
                        let target = path_in(&header["path"])?;
                        let mut doc = decode_in(bytes, Charset::UTF_8);
                        doc.format.charset = Charset::named(header["charset"].as_str()?)?;
                        doc.format.bom = header["bom"].as_bool()?;
                        doc.set_language(&target);
                        (target, doc)
                    }
                };
                let doc = Arc::new(doc);
                Some((target, doc, Self { path, _lock: file }))
            })
            .collect()
    }
    pub fn delete(self) {
        if let Err(e) = fs::remove_file(&self.path) {
            log::warn!("Cannot remove recovery record: {e}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_recovery_tasks_cannot_restore_undone_or_saved_edits() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("doc");
        let original = Arc::new(Document::from_text("saved"));
        let mut file = FileState::new(original.clone());
        let edit = Document::from_text("new");
        file.changed(&edit);
        assert!(file.dirty);
        let stale = file.recovery.next();
        let latest = file.recovery.next();
        file.recovery.store(latest, d.path(), &path, file.format, &edit).unwrap();
        file.recovery.store(stale, d.path(), &path, file.format, &original).unwrap();
        file.changed(&original);
        assert!(!file.dirty);
        file.recovery.store(latest, d.path(), &path, file.format, &edit).unwrap();
        drop(file);
        assert!(Journal::load(d.path()).is_empty());
    }

    #[test]
    fn going_back_to_the_first_line_separator_is_a_change() {
        let text = Document::from_text("one\ntwo\n");
        let mut file = FileState::new(Arc::new(text.clone()));
        file.format.endings = jolt_editor::document::Endings::Crlf;
        file.changed(&text);
        assert!(file.dirty);
        // Saved so.
        (file.original, file.dirty) = (file.format, false);
        file.format.endings = jolt_editor::document::Endings::Lf;
        file.changed(&text);
        assert!(file.dirty);
    }

    #[test]
    fn a_text_in_a_wrong_encoding() {
        let bytes = b"caf\xe9\n";
        let read = Arc::new(decode_in(bytes, Charset::UTF_8));
        let mut file = FileState::new(read.clone());
        assert_eq!(&*file.bytes(), bytes);
        file.format.bom = true;
        assert_eq!(file.bytes_for(&read), b"\xef\xbb\xbfcaf\xe9\n");
        // What couldn't be read is lost once the text is saved, as in IntelliJ.
        let edit = Arc::new(Document::from_text("a caf\u{fffd}\n"));
        let written = file.bytes_for(&edit);
        assert_eq!(written, "\u{feff}a caf\u{fffd}\n".as_bytes());
        file.written(edit, &written);
        assert!(file.misread.is_none() && file.detected == Some(Detected::Bom));
        assert_eq!(&*file.bytes(), written);
    }

    #[test]
    fn detects_same_size_and_deleted_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("text");
        fs::write(&path, b"two").unwrap();
        assert!(matches!(write(&path, Some(b"one"), b"new"), Err(Failure::Conflict)));
        assert_eq!(fs::read(&path).unwrap(), b"two");
        write(&path, Some(b"two"), b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        fs::remove_file(&path).unwrap();
        assert!(matches!(write(&path, Some(b"new"), b"more"), Err(Failure::Conflict)));
        assert!(!path.exists());
        write(&path, None, b"restore").unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn unlocking_grants_only_owner_write_and_preserves_execute_bits() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("script");
        fs::write(&file, "test").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o775)).unwrap();
        toggle_read_only(&file).unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o555);
        toggle_read_only(&file).unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o755);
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
        write(&link, Some(b"a"), b"b").unwrap();
        assert!(link.is_symlink());
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o750);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        assert!(write(&link, Some(b"b"), b"c").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"b");
    }
    #[test]
    fn recovery_skips_live_editors_and_retains_latest_snapshot() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("doc");
        let format = FileFormat { charset: Charset::ISO_8859_1, ..Default::default() };
        let a = Journal::store(d.path(), None, &path, format, b"one").unwrap();
        let b = Journal::store(d.path(), Some(&a), &path, format, "tw\u{f6} \u{2603}\r\n".as_bytes()).unwrap();
        assert!(Journal::load(d.path()).is_empty());
        drop(b);
        // A process another test is starting shares the lock for a moment, from its fork to its exec.
        let recovered = (0..100).find_map(|_| {
            Journal::load(d.path()).pop().or_else(|| {
                std::thread::sleep(std::time::Duration::from_millis(20));
                None
            })
        });
        let (file, doc, journal) = recovered.unwrap();
        assert_eq!(file, path);
        assert_eq!(doc.contents(), "tw\u{f6} \u{2603}\n");
        assert_eq!(doc.format, FileFormat { endings: jolt_editor::document::Endings::Crlf, ..format });
        assert!(!path.exists());
        journal.delete();
        assert!(Journal::load(d.path()).is_empty());
    }
}
