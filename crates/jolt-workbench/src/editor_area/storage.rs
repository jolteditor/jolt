// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileDocumentManagerImpl.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/MemoryDiskConflictResolver.java

use jolt_editor::{
    Document,
    charset::{Charset, Detected},
    document::{FileFormat, decode, decode_in},
};
use jolt_protocol::ContentHash;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    cell::{OnceCell, RefCell},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tempfile::NamedTempFile;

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
    pub kept_over: Option<Option<ContentHash>>,
    /// The content saved last, while the worker hasn't said how that went.
    pub sent: Option<ContentHash>,
    /// The number of the last save whose answer is taken in. That of an earlier one can come later.
    pub answered: u64,
    /// The hash of the text that was read or last saved, once it was asked for.
    hash: OnceCell<ContentHash>,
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
            sent: None,
            answered: 0,
            hash: OnceCell::new(),
            failed: false,
        }
    }
    /// The same for a file with this content.
    pub fn of(saved: Arc<Document>, hash: Option<ContentHash>) -> Self {
        Self { hash: hash.map(OnceCell::from).unwrap_or_default(), ..Self::new(saved) }
    }

    /// The content that the file has as far as is known, `None` if it is missing.
    pub fn known(&self) -> Option<ContentHash> {
        self.kept_over.unwrap_or_else(|| Some(*self.hash.get_or_init(|| ContentHash::of(&self.bytes()))))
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

    /// A text was written in `format`, as a content with this hash; `detected` tells the encoding of that.
    pub fn written(&mut self, text: Arc<Document>, format: FileFormat, detected: Option<Detected>, hash: ContentHash) {
        (self.detected, self.misread) = (detected, None);
        self.saved = text;
        self.hash = OnceCell::from(hash);
        self.failed = false;
        self.original = format;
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
    pub fn store(&self, revision: u64, dir: &Path, path: &MachinePath, format: FileFormat, doc: &Document) -> io::Result<()> {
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
    pub fn store(dir: &Path, previous: Option<&Self>, path: &MachinePath, format: FileFormat, text: &[u8]) -> io::Result<Self> {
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
    pub fn load(dir: &Path) -> Vec<(MachinePathBuf, Arc<Document>, Self)> {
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
                let path_in = |value: &Value| Some(MachinePathBuf::from(value.as_str()?)).filter(|path| path.is_absolute());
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
        file.recovery.store(latest, d.path(), MachinePath::new(&path), file.format, &edit).unwrap();
        file.recovery.store(stale, d.path(), MachinePath::new(&path), file.format, &original).unwrap();
        file.changed(&original);
        assert!(!file.dirty);
        file.recovery.store(latest, d.path(), MachinePath::new(&path), file.format, &edit).unwrap();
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
        file.written(edit, file.format, jolt_editor::charset::detected(&written), ContentHash::of(&written));
        assert!(file.misread.is_none() && file.detected == Some(Detected::Bom));
        assert_eq!(&*file.bytes(), written);
    }

    #[test]
    fn recovery_skips_live_editors_and_retains_latest_snapshot() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("doc");
        let format = FileFormat { charset: Charset::ISO_8859_1, ..Default::default() };
        let a = Journal::store(d.path(), None, MachinePath::new(&path), format, b"one").unwrap();
        let b = Journal::store(d.path(), Some(&a), MachinePath::new(&path), format, "tw\u{f6} \u{2603}\r\n".as_bytes()).unwrap();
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
