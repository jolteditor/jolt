// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileDocumentManagerImpl.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/MemoryDiskConflictResolver.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/LineSeparatorPanel.java
// - platform/configuration-store-impl/src/SaveAndSyncHandlerImpl.kt
// - platform/platform-impl/src/com/intellij/ide/actions/SaveAllAction.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/ToggleReadOnlyAttributePanel.kt
// - platform/platform-impl/src/com/intellij/ui/docking/impl/DockWindow.kt

use super::*;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::popup_menu::ActionTexts;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};
use storage::{Failure, FileState, Journal};

use super::file_dialogs;
use super::indents::IndentState;
use crate::read_only_status::ReadonlyStatusHandler;

/// How a save of a document went.
pub(super) enum SaveOutcome {
    Saved,
    /// The save didn't happen: a conflict or the file's deletion stopped it (`SaveVetoException`).
    Vetoed,
    Failed(Stored, std::io::Error),
}

/// Where a document's text is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Stored {
    /// In the file.
    Disk(PathBuf),
    /// In git's index, as the file's staged text.
    Index(PathBuf),
}

impl Stored {
    pub fn path(&self) -> &Path {
        match self {
            Self::Disk(path) | Self::Index(path) => path,
        }
    }

    /// `VirtualFile.getPresentableUrl`.
    pub fn presentable_url(&self, cx: &App) -> String {
        let path = self.path().display().to_string();
        match self {
            Self::Disk(_) => path,
            Self::Index(_) => {
                let text = ActionTexts::message("messages.GitBundle", "stage.vfs.presentable.file.name", &[&path], cx);
                text.map_or(path, String::from)
            }
        }
    }
}

pub(super) fn recovery_dir(root: &Path) -> Option<PathBuf> {
    let mut hash = DefaultHasher::new();
    root.hash(&mut hash);
    Some(jolt_settings::config_dir()?.join("recovery").join(format!("{:016x}", hash.finish())))
}

impl EditorTab {
    pub(super) fn attach(&mut self, access: &ReadonlyStatusHandler, cx: &mut App) {
        self.give_access(access, cx);
        if self.file.is_none()
            && let TabContent::Editor(ed) = &self.content
        {
            self.file = Some(FileState::new(ed.read(cx).document().clone()));
        }
    }
    /// Its editors ask whether the file can be written.
    pub(super) fn give_access(&self, access: &ReadonlyStatusHandler, cx: &mut App) {
        if self.refuse_changes(cx) {
            return;
        }
        for content in std::iter::once(&self.content).chain(self.mirrors.values()) {
            if let TabContent::Editor(editor) = content {
                access.give(&self.path, editor, cx);
            }
        }
    }
    pub(super) fn dirty(&self) -> bool {
        self.file.as_ref().is_some_and(|s| s.dirty)
    }
    pub(super) fn record(&mut self, dir: Option<&Path>, cx: &App) {
        let (Some(state), TabContent::Editor(ed)) = (&mut self.file, &self.content) else { return };
        let doc = ed.read(cx).document();
        state.changed(doc);
        if state.dirty
            && let Some(dir) = dir
        {
            let recovery = state.recovery.clone();
            let revision = recovery.next();
            let (dir, path, format, doc) = (dir.to_owned(), self.path.clone(), state.format, doc.clone());
            cx.background_executor()
                .spawn(async move {
                    if let Err(e) = recovery.store(revision, &dir, &path, format, &doc) {
                        log::warn!("Cannot save recovery snapshot: {e}");
                    }
                })
                .detach();
        }
    }
}

impl EditorArea {
    /// DockWindow creates a child status bar with its own currentFileEditorFlow.
    pub(crate) fn status_widgets(&self, side: Option<usize>, cx: &App) -> Vec<crate::status_bar::Widget> {
        use crate::status_bar::Widget;
        let index = match side {
            Some(n) => self.selected(n),
            None => self.active,
        };
        // A comparison isn't a text editor, whose state the widgets show (`StatusBarUtil.getCurrentTextEditor`).
        let Some(tab) = index.and_then(|i| self.tabs.get(i)).filter(|tab| tab.has_file()) else { return vec![] };
        let content = side.and_then(|side| tab.mirrors.get(&side)).unwrap_or(&tab.content);
        let (position, indent) = match content {
            TabContent::Editor(editor) => {
                let editor = editor.read(cx);
                (editor.position_text(), IndentState::of(&tab.path, editor.document(), !tab.is_read_only(), cx))
            }
            TabContent::Notice(_) | TabContent::Diff(_) | TabContent::Log(_) => Default::default(),
        };
        let endings = tab.file.as_ref().map(|state| state.format.endings).unwrap_or_default();
        let mut widgets = vec![
            Widget::Position(position.into()),
            Widget::Endings(endings.label(), !tab.is_read_only()),
            Widget::Encoding(super::encodings::EncodingState::of(tab, content, cx)),
        ];
        if matches!(content, TabContent::Editor(editor) if editor.read(cx).column_mode()) {
            widgets.push(Widget::ColumnMode);
        }
        widgets.push(Widget::Indent(indent));
        if let Some(stamp) = tab.stamp {
            widgets.push(Widget::ReadOnly(stamp.readonly));
        }
        widgets
    }

    /// Whether the selected tab's text editor selects columns; none without a text editor
    /// (`StatusBarUtil.getCurrentTextEditor`).
    pub(crate) fn column_mode(&self, cx: &App) -> Option<bool> {
        match &self.tabs.get(self.active?)?.content {
            TabContent::Editor(editor) => Some(editor.read(cx).column_mode()),
            TabContent::Notice(_) | TabContent::Diff(_) | TabContent::Log(_) => None,
        }
    }

    pub(crate) fn toggle_read_only(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.window_index(window) else { return };
        // ToggleReadOnlyAttributePanel saves pending edits before locking the file.
        if !self.save_all(SaveReason::Asked, window, cx) {
            return;
        }
        let tab = &mut self.tabs[index];
        if let Err(err) = storage::toggle_read_only(&tab.path) {
            AlertDialog::show(
                AlertOptions {
                    title: "Error".into(),
                    message: err.to_string().into(),
                    default: 0,
                    options: vec!["OK".into()],
                    icon: AlertIcon::Error,
                    help: None,
                    do_not_ask: None,
                },
                window,
                |_, _| {},
                cx,
            );
        }
        tab.stamp = stamp(&tab.path);
        cx.notify();
    }

    pub(crate) fn recover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = &self.recovery_dir else { return };
        for (path, doc, journal) in Journal::load(dir) {
            if storage::read(&path).ok().flatten().is_some_and(|bytes| bytes == doc.format.encode(&doc)) {
                journal.delete();
                continue;
            }
            if self.entry(&path).is_some_and(EditorTab::dirty) {
                continue;
            }
            self.open_at_path(path, OpenMode::Select, window, cx);
            let index = self.active.unwrap();
            let access = self.read_only_handler(cx.weak_entity());
            let tab = &mut self.tabs[index];
            tab.content = Self::build_content(Opened::Text(doc.clone()), window, cx);
            tab.give_access(&access, cx);
            for side in std::mem::take(&mut tab.mirrors).into_keys() {
                tab.mirror(side, window, cx);
            }
            let mut state = FileState::new(doc);
            state.recovered = true;
            state.dirty = true;
            state.recovery = Arc::new(storage::Recovery::resume(journal));
            tab.file = Some(state);
            let path = tab.path.clone();
            cx.emit(EditorAreaEvent::Reloaded(path.clone()));
            cx.emit(EditorAreaEvent::UnsavedChanged);
            if let TabContent::Editor(ed) = &tab.content {
                let document = ed.read(cx).document().clone();
                self.bookmarks.update(cx, |bookmarks, cx| bookmarks.text_replaced(&path, &document, cx));
                ed.update(cx, |ed, cx| ed.information_hint("Recovered unsaved changes. Review before saving.", cx));
            }
            self.show_bookmarks(&path, cx);
            self.activate(index, window, cx);
        }
    }

    /// The files whose editors have unsaved changes.
    /// Saves the unsaved files with a name.
    pub(crate) fn save_files_named(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        for path in self.unsaved_paths().iter().filter(|path| path.file_name().is_some_and(|own| own == name)) {
            self.save_document(path, window, cx);
        }
    }

    pub(crate) fn unsaved_paths(&self) -> Vec<PathBuf> {
        self.tabs.iter().chain(&self.documents).filter(|tab| tab.dirty()).map(|tab| tab.path.clone()).collect()
    }

    /// `FileDocumentManagerImpl.saveAllDocuments`: saves each unsaved document, the errors of
    /// those that fail in one Cannot Save Files dialog. A recovered document waits for an explicit
    /// save. False when any stays unsaved.
    ///
    /// Saving when idle leaves out a file whose last save failed, where IntelliJ shows the dialog
    /// again each time, and one that an input method is still composing.
    pub(crate) fn save_all(&mut self, reason: SaveReason, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut ok = true;
        let (mut failures, mut saved) = (Vec::new(), Vec::new());
        for path in self.document_paths() {
            if reason != SaveReason::Asked && self.entry(&path).and_then(|tab| tab.file.as_ref()).is_some_and(|s| s.recovered) {
                continue;
            }
            if reason == SaveReason::Idle && self.is_not_to_save_when_idle(&path, cx) {
                continue;
            }
            let is_unsaved = self.entry(&path).is_some_and(EditorTab::dirty);
            match self.write_document(&path, window, cx) {
                SaveOutcome::Saved => saved.extend(is_unsaved.then_some(path)),
                SaveOutcome::Vetoed => ok = false,
                SaveOutcome::Failed(path, error) => {
                    ok = false;
                    failures.push((path, error));
                }
            }
        }
        for path in self.staged_document_paths() {
            if reason == SaveReason::Idle && self.is_staged_not_to_save_when_idle(&path, cx) {
                continue;
            }
            match self.save_staged(&path, window, cx) {
                SaveOutcome::Saved => {}
                SaveOutcome::Vetoed => ok = false,
                SaveOutcome::Failed(stored, error) => {
                    ok = false;
                    failures.push((stored, error));
                }
            }
        }
        self.show_save_failures(failures, window, cx);
        if !saved.is_empty() {
            storage::settle(&saved);
            cx.emit(EditorAreaEvent::SavedAll(saved));
        }
        ok
    }

    /// Saves a file that the actions on save changed, which don't run for it once more.
    pub(crate) fn save_again(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let SaveOutcome::Failed(path, error) = self.save_document(path, window, cx) {
            self.show_save_failures(vec![(path, error)], window, cx);
        }
    }

    fn is_not_to_save_when_idle(&self, path: &Path, cx: &App) -> bool {
        let Some(tab) = self.entry(path) else { return true };
        let (Some(state), TabContent::Editor(editor)) = (&tab.file, &tab.content) else { return true };
        state.failed || editor.read(cx).is_composing()
    }

    /// Saves one document (`saveDocument`); false when it stays unsaved.
    pub(super) fn save_one(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(path) = self.tabs.get(i).map(|tab| tab.path.clone()) else { return true };
        match self.save_document(&path, window, cx) {
            SaveOutcome::Saved => true,
            SaveOutcome::Vetoed => false,
            SaveOutcome::Failed(path, error) => {
                self.show_save_failures(vec![(path, error)], window, cx);
                false
            }
        }
    }

    /// Saves a document so that it lasts.
    pub(super) fn save_document(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> SaveOutcome {
        let is_unsaved = self.entry(path).is_some_and(EditorTab::dirty);
        let outcome = self.write_document(path, window, cx);
        if is_unsaved && matches!(outcome, SaveOutcome::Saved) {
            storage::settle(&[path]);
        }
        outcome
    }

    /// `doSaveDocument`: a file changed on disk since it was read is refreshed first
    /// (`needsRefresh`), which closes its editors if it was deleted or queues its conflict; a
    /// queued conflict vetoes the save (`maySaveDocument`). The write replaces only the content
    /// the document was read from, or that Keep Memory Changes kept it over; another content
    /// there is a conflict too.
    fn write_document(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> SaveOutcome {
        let Some(tab) = self.entry(path) else { return SaveOutcome::Saved };
        // Spaces that the caret kept go when it has left them, though nothing else changed.
        let TabContent::Editor(editor) = &tab.content else { return SaveOutcome::Saved };
        if !tab.dirty() && !editor.read(cx).has_spaces_to_strip() {
            return SaveOutcome::Saved;
        }
        let path = tab.path.clone();
        if content_changed(tab.stamp, stamp(&path)) {
            self.refresh_files(std::slice::from_ref(&path), false, window, cx);
        }
        if self.conflicts.contains(&Stored::Disk(path.clone())) {
            return SaveOutcome::Vetoed;
        }
        self.bookmarks.update(cx, |bookmarks, cx| bookmarks.saving(&path, cx));
        // The carets of the editor that has the focus keep the spaces before them.
        let active = self.cached_editor(&path).and_then(|editor| self.focused_editor_of(&editor, window, cx));
        let Some(tab) = self.entry_mut(&path) else { return SaveOutcome::Vetoed };
        let (Some(state), TabContent::Editor(ed)) = (&mut tab.file, &tab.content) else { return SaveOutcome::Vetoed };
        let ed = ed.clone();
        active.as_ref().unwrap_or(&ed).update(cx, |editor, cx| editor.prepare_to_save(active.is_some(), cx));
        let doc = active.as_ref().unwrap_or(&ed).read(cx).document().clone();
        state.changed(&doc);
        if !state.dirty {
            active.as_ref().unwrap_or(&ed).update(cx, |editor, cx| editor.saved(active.is_some(), cx));
            return SaveOutcome::Saved;
        }
        state.format = state.format.for_writing(&doc);
        let bytes = state.bytes_for(&doc);
        let expected = state.kept_over.clone().unwrap_or_else(|| Some(state.bytes().into_owned()));
        match storage::replace(&tab.path, expected.as_deref(), &bytes) {
            Ok(()) => {}
            Err(Failure::Conflict) => {
                tab.stamp = stamp(&tab.path);
                self.queue_conflict(Stored::Disk(path), window, cx);
                return SaveOutcome::Vetoed;
            }
            Err(Failure::Write(error)) => {
                state.failed = true;
                return SaveOutcome::Failed(Stored::Disk(path), error);
            }
        }
        state.written(doc, &bytes);
        active.as_ref().unwrap_or(&ed).update(cx, |editor, cx| editor.saved(active.is_some(), cx));
        tab.stamp = stamp(&tab.path);
        cx.emit(EditorAreaEvent::Saved(path));
        cx.notify();
        SaveOutcome::Saved
    }

    /// The Cannot Save Files dialog for `failures` (`handleErrorsOnSave`, later, out of the save);
    /// Revert Changes reloads each failed document from its file.
    pub(super) fn show_save_failures(&mut self, failures: Vec<(Stored, std::io::Error)>, window: &mut Window, cx: &mut Context<Self>) {
        if failures.is_empty() {
            return;
        }
        // `StringUtil.join(failures.values(), Throwable::getMessage, "\n")`.
        let errors = failures.iter().map(|(stored, error)| format!("{} ({error})", stored.path().display())).collect();
        let failed: Vec<Stored> = failures.into_iter().map(|(stored, _)| stored).collect();
        let weak = cx.weak_entity();
        let handle = window.window_handle();
        cx.defer_in(window, move |_, window, cx| {
            file_dialogs::show_save_failures(
                errors,
                window,
                move |cx| {
                    _ = handle.update(cx, |_, window, cx| {
                        weak.update(cx, |this, cx| {
                            for stored in &failed {
                                match stored {
                                    Stored::Disk(path) => this.replace(path, window, cx),
                                    Stored::Index(path) => this.revert_staged(path, cx),
                                }
                            }
                        })
                    });
                },
                cx,
            );
        });
    }

    /// `scheduleConflictDialog`: queues the file's conflict unless it is queued, and shows the
    /// dialogs once the save or refresh is over.
    pub(super) fn queue_conflict(&mut self, stored: Stored, window: &mut Window, cx: &mut Context<Self>) {
        if !self.conflicts.contains(&stored) {
            self.conflicts.push(stored);
        }
        cx.defer_in(window, |this, window, cx| this.show_queued_conflicts(window, cx));
    }

    /// `showQueuedConflictDialogs`: asks, a file at a time, whether to reload each document whose
    /// file still differs from it.
    fn show_queued_conflicts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompting {
            return;
        }
        while let Some(stored) = self.conflicts.first().cloned() {
            let (disk, staged, editor) = match &stored {
                Stored::Disk(path) => {
                    let Some(tab) = self.entry(path).filter(|tab| tab.dirty()) else {
                        self.conflicts.remove(0);
                        continue;
                    };
                    let editor = match &tab.content {
                        TabContent::Editor(editor) => Some(editor.clone()),
                        TabContent::Notice(_) | TabContent::Diff(_) | TabContent::Log(_) => None,
                    };
                    (storage::read(path).ok().flatten(), None, editor)
                }
                Stored::Index(path) => {
                    let Some((staged, editor)) = self.conflicting_staged(path) else {
                        self.conflicts.remove(0);
                        continue;
                    };
                    (Some(staged.bytes.clone()), Some(staged), Some(editor))
                }
            };
            let read = disk.as_deref().and_then(|bytes| jolt_editor::document::decode(bytes, stored.path()));
            let disk_text = read.map(|document| document.contents()).unwrap_or_default();
            self.prompting = true;
            let weak = cx.weak_entity();
            let handle = window.window_handle();
            file_dialogs::ask_reload_from_disk(
                &stored.path().display().to_string(),
                disk_text,
                editor,
                window,
                move |choice, cx| {
                    _ = handle.update(cx, |_, window, cx| {
                        weak.update(cx, |this, cx| {
                            this.prompting = false;
                            this.conflicts.retain(|other| other != &stored);
                            let loads = matches!(choice, file_dialogs::ConflictChoice::LoadFileSystemChanges);
                            match (staged, loads) {
                                (Some(staged), true) => this.load_staged(staged, cx),
                                (Some(staged), false) => this.keep_over_staged(staged),
                                (None, true) => this.replace(stored.path(), window, cx),
                                // The document stays unsaved; its next save replaces what is
                                // on disk now.
                                (None, false) => {
                                    this.reloading.remove(stored.path());
                                    if let Some(tab) = this.entry_mut(stored.path()) {
                                        tab.stamp = stamp(&tab.path);
                                        if let Some(state) = &mut tab.file {
                                            state.kept_over = Some(disk);
                                        }
                                    }
                                }
                            }
                            this.show_queued_conflicts(window, cx);
                        })
                    });
                },
                cx,
            );
            return;
        }
    }

    /// Reads the file's document again (`reloadFromDisk`).
    pub(super) fn replace(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let reloading = self.before_reload(path, cx);
        self.reload_find(path, cx);
        let access = self.read_only_handler(cx.weak_entity());
        let bookmarks = self.bookmarks.clone();
        let Some(tab) = self.entry_mut(path) else { return };
        // The editor stays, with its history, folds and place, unless the file can't have one any more.
        if let TabContent::Editor(editor) = &tab.content
            && let jolt_editor::document::Opened::Text(document) = jolt_editor::document::open(path)
        {
            tab.stamp = stamp(path);
            if let Some(state) = tab.file.as_mut() {
                state.clear();
            }
            tab.file = Some(FileState::new(document.clone()));
            bookmarks.update(cx, |bookmarks, cx| bookmarks.reloading(path, &document, cx));
            editor.update(cx, |editor, cx| editor.reload(&document, cx));
            cx.emit(EditorAreaEvent::Refreshed(path.to_path_buf()));
            self.after_reload(reloading, cx);
            return cx.notify();
        }
        // Without a tab, it is read again when next asked for.
        self.documents.retain(|document| document.path != path);
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path == path) else { return };
        let (focused, offset) = match &tab.content {
            TabContent::Editor(ed) => (ed.focus_handle(cx).is_focused(window), ed.read(cx).caret_offset()),
            _ => (false, 0),
        };
        tab.stamp = stamp(&tab.path);
        tab.content = Self::load(&tab.path, window, cx);
        tab.file = None;
        tab.attach(&access, cx);
        for side in std::mem::take(&mut tab.mirrors).into_keys() {
            tab.mirror(side, window, cx);
        }
        if let TabContent::Editor(ed) = &tab.content {
            let document = ed.read(cx).document().clone();
            self.bookmarks.update(cx, |bookmarks, cx| bookmarks.text_replaced(path, &document, cx));
            if offset > 0 {
                ed.update(cx, |ed, cx| {
                    let pos = offset.min(ed.document().len_chars());
                    ed.select_range(pos, pos, cx);
                });
            }
            if focused {
                window.focus(&ed.focus_handle(cx), cx);
            }
        }
        cx.emit(EditorAreaEvent::Reloaded(path.to_path_buf()));
        self.after_reload(reloading, cx);
        cx.notify();
    }

    pub(crate) fn synchronize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_files(&[], true, window, cx);
    }

    pub(crate) fn reload(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_files(paths, false, window, cx);
    }

    /// Reads the files again that other programs changed, if they are open.
    pub(crate) fn changed_on_disk(&mut self, changes: &crate::file_watcher::Changes, window: &mut Window, cx: &mut Context<Self>) {
        if changes.files.iter().any(|file| file.path.file_name().is_some_and(|name| name == crate::editor_config::FILE_NAME)) {
            crate::editor_config::refresh(cx);
        }
        self.bookmarks.update(cx, |bookmarks, cx| bookmarks.files_changed(|path| changes.concern(path), cx));
        let changed: Vec<PathBuf> = self.document_paths().into_iter().filter(|path| changes.concern(path)).collect();
        if !changed.is_empty() {
            self.refresh_files(&changed, false, window, cx);
        }
    }

    /// A refresh of the open files (`VirtualFileManager` refreshing them, and
    /// `FileDocumentManagerImpl`'s content changes): a file whose stamp changed reloads its
    /// document, or, when the document has unsaved changes, queues their conflict; a deleted
    /// file's editors close (`FileEditorManagerImpl`'s `beforeFileDeletion`). `force` (Synchronize)
    /// also reads the files whose stamp stayed, which a change within the stamp's resolution
    /// leaves the same.
    fn refresh_files(&mut self, paths: &[PathBuf], force: bool, window: &mut Window, cx: &mut Context<Self>) {
        if paths.is_empty() {
            crate::editor_config::refresh(cx);
        }
        let mut deleted = Vec::new();
        for path in self.document_paths() {
            if !paths.is_empty() && !paths.iter().any(|p| path.starts_with(p)) {
                continue;
            }
            let Some(tab) = self.entry_mut(&path) else { continue };
            let current = stamp(&tab.path);
            if current.map(|s| s.readonly) != tab.stamp.map(|s| s.readonly) {
                cx.notify();
            }
            if current.is_none() {
                deleted.push(tab.path.clone());
                continue;
            }
            if !content_changed(tab.stamp, current) {
                tab.stamp = current;
                // Synchronize: a change the stamp missed shows in the content.
                let changed = force
                    && tab
                        .file
                        .as_ref()
                        .is_some_and(|state| storage::read(&tab.path).ok().flatten().is_some_and(|bytes| bytes != *state.bytes()));
                if !changed {
                    continue;
                }
            }
            tab.stamp = current;
            if tab.dirty() {
                self.queue_conflict(Stored::Disk(path), window, cx);
            } else {
                self.replace(&path, window, cx);
            }
        }
        self.documents.retain(|document| !deleted.contains(&document.path));
        for path in deleted {
            while let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
                self.close(index, cx);
            }
        }
    }
}

impl EditorArea {
    /// The format of an open file.
    pub(crate) fn format_of(&self, path: &Path) -> Option<jolt_editor::document::FileFormat> {
        self.entry(path)?.file.as_ref().map(|state| state.format)
    }

    /// Makes this project's files writable (`ReadonlyStatusHandler.getInstance`); `area` is this one.
    pub(crate) fn read_only_handler(&self, area: gpui::WeakEntity<Self>) -> ReadonlyStatusHandler {
        ReadonlyStatusHandler::new(&self.root, area)
    }

    /// Files have become writable, or not, by Jolt itself.
    pub(crate) fn writability_changed(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        for path in paths {
            if let Some(tab) = self.entry_mut(path) {
                tab.stamp = stamp(path);
            }
        }
        cx.notify();
    }

    /// Whether an open file is read-only.
    pub(crate) fn is_read_only(&self, path: &Path) -> Option<bool> {
        self.entry(path)?.stamp.map(|stamp| stamp.readonly)
    }

    /// Gives a file another line separator or encoding (`LoadTextUtil.changeLineSeparators`, `VirtualFile.setBinaryContent`):
    /// an open one is saved with it. Gives the file's format, or none for a file that isn't text or can't be written.
    pub(crate) fn change_format(
        &mut self,
        path: &Path,
        change: impl Fn(jolt_editor::document::FileFormat) -> jolt_editor::document::FileFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<jolt_editor::document::FileFormat> {
        let dir = self.recovery_dir.clone();
        if let Some(tab) = self.entry_mut(path) {
            let state = tab.file.as_mut()?;
            let format = change(state.format);
            if format == state.format {
                return Some(format);
            }
            state.format = format;
            tab.preview = false;
            tab.record(dir.as_deref(), cx);
            if let SaveOutcome::Failed(path, error) = self.save_document(path, window, cx) {
                self.show_save_failures(vec![(path, error)], window, cx);
            }
            cx.notify();
            return Some(format);
        }
        if std::fs::metadata(path).ok()?.permissions().readonly() {
            return None;
        }
        let bytes = storage::read(path).ok().flatten()?;
        let mut state = FileState::new(Arc::new(jolt_editor::document::decode(&bytes, path)?));
        let format = change(state.original);
        state.format = format;
        if format != state.original
            && let Err(error) = storage::write(path, Some(&bytes), &state.bytes_for(&state.saved))
        {
            log::error!("cannot write {}: {error:?}", path.display());
            return None;
        }
        Some(format)
    }

    /// `ToggleReadOnlyAttributeAction`: after saving everything, each file writable or read-only, the other way round. Gives
    /// the error of the first that can't be, at which it stops.
    pub(crate) fn toggle_read_only_files(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        if !self.save_all(SaveReason::Asked, window, cx) {
            return None;
        }
        for path in paths {
            let result = storage::toggle_read_only(path);
            if let Some(tab) = self.entry_mut(path) {
                tab.stamp = stamp(path);
            }
            if let Err(error) = result {
                return Some(error.to_string());
            }
        }
        cx.notify();
        None
    }

    /// The popup of the status bar's line separators.
    pub(crate) fn show_line_separators(&mut self, origin: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_editor::document::{Endings, FileFormat};
        use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
        let Some(index) = self.window_index(window) else { return };
        let tab = &self.tabs[index];
        // `EditorBasedStatusBarPopup.isEnabledForFile`.
        let Some(file) = tab.file.as_ref().filter(|_| !tab.is_read_only()) else { return };
        let path = tab.path.clone();
        // ChangeLineSeparators in PlatformActions.xml, with ApplicationBundle's combobox.crlf labels.
        let options = [
            (Endings::Crlf, r"CRLF - Windows (\r\n)"),
            (Endings::Lf, r"LF - Unix and macOS (\n)"),
            (Endings::Cr, r"CR - Classic Mac OS (\r)"),
        ];
        let entries = options.iter().filter(|(endings, _)| *endings != file.format.endings);
        let entries = entries.map(|(_, label)| ListEntry::Item(ListItem::new(*label, *label))).collect();
        let style = ListStyle { rises: true, ..ListStyle::actions() };
        ContextMenu::show_list_with(
            self,
            |this| &mut this.context_menu,
            Some("Line Separator".into()),
            entries,
            origin,
            style,
            move |this, id, window, cx| {
                let Some((endings, _)) = options.iter().find(|(_, label)| *label == id.as_ref()) else { return };
                this.change_format(&path, |format| FileFormat { endings: *endings, ..format }, window, cx);
            },
            window,
            cx,
        );
    }

    /// The encodings for the file shown in the window, above the status bar's widget or at the caret.
    pub(crate) fn show_encodings_of_window(&mut self, widget: Option<gpui::Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        use super::encodings::EncodingsPlace;
        let Some(tab) = self.window_index(window).map(|index| &self.tabs[index]) else { return };
        // Jolt changes the encoding of files on the disk only.
        let TabContent::Editor(editor) = &tab.content else { return };
        if tab.revision.is_some() {
            return;
        }
        let at_caret = || EncodingsPlace::At(crate::file_path_popup::PopupPlace::at_caret(editor.read(cx), cx));
        let place = widget.map_or_else(at_caret, EncodingsPlace::Widget);
        let path = tab.path.clone();
        self.show_encodings(&path, place, window, cx);
    }
}
