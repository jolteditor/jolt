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
use jolt_editor::document::{CONTENT_LOAD_LIMIT, Document, FileFormat};
use jolt_protocol::{ContentHash, FileOnDisk, FileSaved, FileStamp, FileToSave, ReadFile, SaveFiles};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::popup_menu::ActionTexts;
use std::path::Path;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};
use storage::{FileState, Journal};

use super::disk::{self, Known, Now, Read};
use super::file_dialogs;
use super::indents::IndentState;
use crate::read_only_status::ReadonlyStatusHandler;

/// Where a document's text is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Stored {
    /// In the file.
    Disk(MachinePathBuf),
    /// In git's index, as the file's staged text.
    Index(MachinePathBuf),
}

impl Stored {
    pub fn path(&self) -> &MachinePath {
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

pub(super) fn recovery_dir(root: &MachinePath) -> Option<std::path::PathBuf> {
    let mut hash = DefaultHasher::new();
    root.hash(&mut hash);
    Some(jolt_settings::config_dir()?.join("recovery").join(format!("{:016x}", hash.finish())))
}

impl EditorTab {
    /// Its text was read with this hash, if that is known.
    pub(super) fn attach(&mut self, hash: Option<ContentHash>, access: &ReadonlyStatusHandler, cx: &mut App) {
        self.give_access(access, cx);
        if self.file.is_none()
            && let TabContent::Editor(ed) = &self.content
        {
            self.file = Some(FileState::of(ed.read(cx).document().clone(), hash));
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
        if matches!(content, TabContent::Image(_)) {
            return tab.stamp.map(|s| Widget::ReadOnly(s.is_read_only || self.is_cut_off(&tab.path))).into_iter().collect();
        }
        let (position, indent) = match content {
            TabContent::Editor(editor) => {
                let editor = editor.read(cx);
                (editor.position_text(), IndentState::of(&tab.path, editor.document(), !tab.is_read_only(), cx))
            }
            TabContent::Image(_) | TabContent::Loading(_) | TabContent::Notice(_) | TabContent::Diff(_) | TabContent::Log(_) => {
                Default::default()
            }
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
            widgets.push(Widget::ReadOnly(stamp.is_read_only || self.is_cut_off(&tab.path)));
        }
        widgets
    }

    /// Whether the selected tab's text editor selects columns; none without a text editor
    /// (`StatusBarUtil.getCurrentTextEditor`).
    pub(crate) fn column_mode(&self, cx: &App) -> Option<bool> {
        match &self.tabs.get(self.active?)?.content {
            TabContent::Editor(editor) => Some(editor.read(cx).column_mode()),
            TabContent::Image(_) | TabContent::Loading(_) | TabContent::Notice(_) | TabContent::Diff(_) | TabContent::Log(_) => None,
        }
    }

    pub(crate) fn toggle_read_only(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.window_index(window).map(|index| self.tabs[index].path.clone()) else { return };
        self.toggle_read_only_files(vec![path], window, cx, |error, window, cx| {
            let Some(error) = error else { return };
            AlertDialog::show(
                AlertOptions {
                    title: "Error".into(),
                    message: error.into(),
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
        });
    }

    pub(crate) fn recover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = &self.recovery_dir else { return };
        for (path, doc, journal) in Journal::load(dir) {
            let read = disk::read(&self.root, &path, cx);
            self.go_on(read, window, cx, move |this, read, window, cx| this.recover_file(path, doc, journal, read, window, cx));
        }
    }

    fn recover_file(
        &mut self,
        path: MachinePathBuf,
        doc: Arc<Document>,
        journal: Journal,
        read: Option<Read>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if read.and_then(|read| read.hash) == Some(ContentHash::of(&doc.format.encode(&doc))) {
            return journal.delete();
        }
        if self.entry(&path).is_some_and(EditorTab::dirty) {
            return;
        }
        self.open_at_path(path.clone(), OpenMode::Select, window, cx);
        self.with_document(&path.clone(), window, cx, move |this, _, window, cx| {
            let Some(index) = this.tabs.iter().position(|tab| tab.path == path) else { return };
            let access = this.read_only_handler(cx.weak_entity());
            let tab = &mut this.tabs[index];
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
            cx.emit(EditorAreaEvent::Reloaded(path.clone()));
            cx.emit(EditorAreaEvent::UnsavedChanged);
            if let TabContent::Editor(ed) = &tab.content {
                let document = ed.read(cx).document().clone();
                this.bookmarks.update(cx, |bookmarks, cx| bookmarks.text_replaced(&path, &document, cx));
                ed.update(cx, |ed, cx| ed.information_hint("Recovered unsaved changes. Review before saving.", cx));
            }
            this.show_bookmarks(&path, cx);
            this.activate(index, window, cx);
        });
    }

    /// The files whose editors have unsaved changes.
    pub(crate) fn unsaved_paths(&self) -> Vec<MachinePathBuf> {
        self.tabs.iter().chain(&self.documents).filter(|tab| tab.dirty()).map(|tab| tab.path.clone()).collect()
    }

    /// The Cannot Save Files dialog for `failures` (`handleErrorsOnSave`, later, out of the save);
    /// Revert Changes reloads each failed document from its file.
    pub(super) fn show_save_failures(&mut self, failures: Vec<(Stored, String)>, window: &mut Window, cx: &mut Context<Self>) {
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
                                    Stored::Index(path) => this.revert_staged(path, window, cx),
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
        let Some(stored) = self.conflicts.first().cloned() else { return };
        self.prompting = true;
        match &stored {
            Stored::Disk(path) => {
                let read = disk::read(&self.root, path, cx);
                self.go_on(read, window, cx, move |this, read, window, cx| {
                    let read = read.filter(|_| this.entry(stored.path()).is_some_and(EditorTab::dirty));
                    let editor = this.cached_editor(stored.path());
                    let text =
                        read.as_ref().and_then(|read| read.document()).map(|document| document.contents().to_string()).unwrap_or_default();
                    let answered = move |this: &mut Self, read: Read, loads: bool, window: &mut Window, cx: &mut Context<Self>| {
                        let path = stored.path();
                        if loads {
                            return this.replace(path, window, cx);
                        }
                        // The document stays unsaved; its next save replaces what is on disk now.
                        this.reloading.remove(path);
                        if let Some(tab) = this.entry_mut(path) {
                            tab.stamp = read.stamp;
                            if let Some(state) = &mut tab.file {
                                state.kept_over = Some(read.hash);
                            }
                        }
                    };
                    this.ask_about_conflict(read, text, editor, answered, window, cx);
                });
            }
            Stored::Index(path) => {
                let read = self.read_staged(path);
                self.go_on(read, window, cx, move |this, staged, window, cx| {
                    let staged = staged.ok().flatten().filter(|_| this.is_staged_unsaved(stored.path()));
                    let editor = this.cached_staged(stored.path());
                    let text = staged.as_ref().and_then(|staged| staged.document()).map(|document| document.contents().to_string());
                    let answered = |this: &mut Self, staged, loads: bool, _: &mut Window, cx: &mut Context<Self>| match loads {
                        true => this.load_staged(staged, cx),
                        false => this.keep_over_staged(staged),
                    };
                    this.ask_about_conflict(staged, text.unwrap_or_default(), editor, answered, window, cx);
                });
            }
        }
    }

    /// Asks about the first conflict, for which `read` was read, and goes on with the next one. Without it there is none any more.
    fn ask_about_conflict<R: 'static>(
        &mut self,
        read: Option<R>,
        text: String,
        editor: Option<Entity<Editor>>,
        answered: impl FnOnce(&mut Self, R, bool, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(stored) = self.conflicts.first().cloned() else { return self.prompting = false };
        let Some(read) = read else {
            self.prompting = false;
            self.conflicts.retain(|other| *other != stored);
            return self.show_queued_conflicts(window, cx);
        };
        let (weak, handle) = (cx.weak_entity(), window.window_handle());
        let path = stored.path().display().to_string();
        let choose = move |choice, cx: &mut App| {
            let choose = |window: &mut Window, cx: &mut App| {
                weak.update(cx, |this, cx| {
                    this.prompting = false;
                    this.conflicts.retain(|other| other != &stored);
                    let loads = matches!(choice, file_dialogs::ConflictChoice::LoadFileSystemChanges);
                    answered(this, read, loads, window, cx);
                    this.show_queued_conflicts(window, cx);
                })
            };
            _ = handle.update(cx, |_, window, cx| choose(window, cx));
        };
        file_dialogs::ask_reload_from_disk(&path, text, editor, window, choose, cx);
    }

    /// Reads the file's document again (`reloadFromDisk`).
    pub(super) fn replace(&mut self, path: &MachinePath, window: &mut Window, cx: &mut Context<Self>) {
        // The encoding it is read in is told by the settings, which this may change.
        let reloading = self.before_reload(path, cx);
        let read = disk::read(&self.root, path, cx);
        let path = path.to_owned();
        self.go_on(read, window, cx, move |this, read, window, cx| {
            if let Some(read) = read {
                this.replace_with(&path, read, reloading, window, cx);
            }
        });
    }

    fn replace_with(
        &mut self,
        path: &MachinePath,
        read: Read,
        reloading: Option<encodings::Reloading>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reload_find(path, cx);
        let access = self.read_only_handler(cx.weak_entity());
        let bookmarks = self.bookmarks.clone();
        let Some(tab) = self.entry_mut(path) else { return };
        // The editor stays, with its history, folds and place, unless the file can't have one any more.
        if let (TabContent::Editor(editor), Opened::Text(document)) = (&tab.content, &read.opened) {
            tab.stamp = read.stamp;
            if let Some(state) = tab.file.as_mut() {
                state.clear();
            }
            tab.file = Some(FileState::of(document.clone(), read.hash));
            bookmarks.update(cx, |bookmarks, cx| bookmarks.reloading(path, document, cx));
            editor.update(cx, |editor, cx| editor.reload(document, cx));
            cx.emit(EditorAreaEvent::Refreshed(path.to_path_buf()));
            self.after_reload(reloading, cx);
            return cx.notify();
        }
        if let (TabContent::Image(_), Opened::Image(bytes)) = (&tab.content, &read.opened) {
            tab.stamp = read.stamp;
            for content in std::iter::once(&tab.content).chain(tab.mirrors.values()) {
                if let TabContent::Image(viewer) = content {
                    viewer.update(cx, |viewer, cx| viewer.reload(bytes.clone(), cx));
                }
            }
            cx.emit(EditorAreaEvent::Reloaded(path.to_path_buf()));
            return cx.notify();
        }
        // Without a tab, it is read again when next asked for.
        self.documents.retain(|document| document.path != path);
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path == path) else { return };
        let (focused, offset) = match &tab.content {
            TabContent::Editor(ed) => (ed.focus_handle(cx).is_focused(window), ed.read(cx).caret_offset()),
            _ => (false, 0),
        };
        tab.stamp = read.stamp;
        tab.content = Self::build_content(read.opened, window, cx);
        tab.file = None;
        tab.attach(read.hash, &access, cx);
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

    pub(crate) fn reload(&mut self, paths: &[MachinePathBuf], window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_files(paths, false, window, cx);
    }

    /// Reads the files again that other programs changed, if they are open.
    pub(crate) fn changed_on_disk(&mut self, changes: &crate::file_watcher::Changes, window: &mut Window, cx: &mut Context<Self>) {
        if changes.files.iter().any(|file| file.path.file_name().is_some_and(|name| name == crate::editor_config::FILE_NAME)) {
            crate::editor_config::refresh(cx);
        }
        crate::file_type::forget_detected(|path| changes.concern(path));
        self.bookmarks.update(cx, |bookmarks, cx| bookmarks.files_changed(|path| changes.concern(path), cx));
        let changed: Vec<MachinePathBuf> = self.document_paths().into_iter().filter(|path| changes.concern(path)).collect();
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
    fn refresh_files(&mut self, paths: &[MachinePathBuf], force: bool, window: &mut Window, cx: &mut Context<Self>) {
        if paths.is_empty() {
            crate::file_type::forget_detected(|_| true);
            crate::editor_config::refresh(cx);
        }
        let mut known = Vec::new();
        for path in self.document_paths() {
            if !paths.is_empty() && !paths.iter().any(|p| path.starts_with(p)) {
                continue;
            }
            let Some(tab) = self.entry(&path) else { continue };
            if tab.is_loading() {
                // What is read may be older.
                self.loading.changed.insert(path);
                continue;
            }
            known.push(Known { path, stamp: tab.stamp, hash: tab.file.as_ref().and_then(FileState::known) });
        }
        if known.is_empty() {
            return;
        }
        let read = disk::read_changed(&self.root, &known, force, cx);
        self.go_on(read, window, cx, |this, now, window, cx| this.refreshed(known, now, window, cx));
    }

    /// Takes in what the files are like now that were as `known`.
    fn refreshed(&mut self, known: Vec<Known>, now: Vec<Now>, window: &mut Window, cx: &mut Context<Self>) {
        let mut again = Vec::new();
        for (Known { path, stamp, .. }, now) in known.into_iter().zip(now) {
            let Some(tab) = self.entry_mut(&path) else { continue };
            // It may have been saved or read since.
            let is_as_known = tab.stamp == stamp;
            let was_read_only = tab.stamp.map(|stamp| stamp.is_read_only);
            match now {
                Now::Same => {}
                Now::Touched(stamp) => {
                    if is_as_known {
                        tab.stamp = Some(stamp);
                    }
                }
                Now::Other(read) if read.is_missing => {
                    self.deleted(&path, cx);
                    continue;
                }
                Now::Other(read) => {
                    let is_own = |state: &FileState| read.hash.is_some() && [state.sent, state.known()].contains(&read.hash);
                    if tab.file.as_ref().is_some_and(is_own) {
                        if is_as_known {
                            tab.stamp = read.stamp;
                        }
                    } else if !is_as_known {
                        again.push(path);
                        continue;
                    } else {
                        tab.stamp = read.stamp;
                        match tab.dirty() {
                            true => self.queue_conflict(Stored::Disk(path.clone()), window, cx),
                            false => self.replace_with(&path, read, None, window, cx),
                        }
                    }
                }
            }
            if self.entry(&path).is_some_and(|tab| tab.stamp.map(|stamp| stamp.is_read_only) != was_read_only) {
                cx.notify();
            }
        }
        if !again.is_empty() {
            self.refresh_files(&again, false, window, cx);
        }
    }

    /// Closes the editors of a file that is gone.
    pub(super) fn deleted(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        self.documents.retain(|document| document.path != path);
        while let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
            self.close(index, cx);
        }
    }
}

/// Gives a file that isn't open another format. None if it isn't text or can't be written.
async fn change_format_of(
    worker: &crate::workers::ProjectWorker,
    path: &MachinePath,
    change: &impl Fn(FileFormat) -> FileFormat,
) -> Option<FileFormat> {
    let read = ReadFile { path: crate::workers::folder(path), most: CONTENT_LOAD_LIMIT };
    let FileOnDisk::Content { stamp, content } = worker.ask(read).await? else { return None };
    if stamp.is_read_only {
        return None;
    }
    let mut state = FileState::new(Arc::new(jolt_editor::document::decode(&content, path)?));
    let format = change(state.original);
    state.format = format;
    if format != state.original {
        let content = state.bytes_for(&state.saved);
        let file = FileToSave { path: crate::workers::folder(path), expected: state.known(), content };
        let saved = worker.ask(SaveFiles { files: vec![file], most: 0 }).await?.pop()?;
        let FileSaved::Saved(_) = saved else {
            log::error!("cannot write {}: {saved:?}", path.display());
            return None;
        };
    }
    Some(format)
}

impl EditorArea {
    /// The format of an open file.
    pub(crate) fn format_of(&self, path: &MachinePath) -> Option<FileFormat> {
        self.entry(path)?.file.as_ref().map(|state| state.format)
    }

    /// Makes this project's files writable (`ReadonlyStatusHandler.getInstance`); `area` is this one.
    pub(crate) fn read_only_handler(&self, area: gpui::WeakEntity<Self>) -> ReadonlyStatusHandler {
        ReadonlyStatusHandler::new(&self.root, area, self.protected.clone(), self.cut_off.clone())
    }

    /// Whether a file is one of the server that there is no connection to.
    pub(crate) fn is_cut_off(&self, path: &MachinePath) -> bool {
        self.cut_off.get() && path.machine() == self.root.machine()
    }

    /// Notes which of the open files can't be written.
    pub(super) fn note_protected(&self) {
        let is_protected = |tab: &&EditorTab| tab.stamp.is_some_and(|stamp| stamp.is_read_only);
        let protected = self.tabs.iter().chain(&self.documents).filter(is_protected).map(|tab| tab.path.clone()).collect();
        self.protected.replace(protected);
    }

    /// Files have become writable, or not, by Jolt itself.
    pub(crate) fn writability_changed(&mut self, files: &[(MachinePathBuf, FileStamp)], cx: &mut Context<Self>) {
        for (path, stamp) in files {
            if let Some(tab) = self.entry_mut(path) {
                tab.stamp = Some(*stamp);
            }
        }
        self.note_protected();
        cx.notify();
    }

    /// Whether an open file is read-only.
    pub(crate) fn is_read_only(&self, path: &MachinePath) -> Option<bool> {
        self.entry(path)?.stamp.map(|stamp| stamp.is_read_only)
    }

    /// Gives files another line separator or encoding (`LoadTextUtil.changeLineSeparators`, `VirtualFile.setBinaryContent`):
    /// open ones are saved with it. `then` hears of the format that each file has now, but for those that aren't text or can't be
    /// written.
    pub(crate) fn change_formats(
        &mut self,
        paths: Vec<MachinePathBuf>,
        change: impl Fn(FileFormat) -> FileFormat + Send + Sync + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<(MachinePathBuf, FileFormat)>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let dir = self.recovery_dir.clone();
        let (mut formats, mut changed, mut others) = (Vec::new(), Vec::new(), Vec::new());
        for path in paths {
            let Some(tab) = self.entry_mut(&path).filter(|tab| !tab.is_loading()) else {
                others.push(path);
                continue;
            };
            let Some(state) = tab.file.as_mut() else { continue };
            let format = change(state.format);
            if format != state.format {
                state.format = format;
                tab.preview = false;
                tab.record(dir.as_deref(), cx);
                changed.push(Stored::Disk(path.clone()));
            }
            formats.push((path, format));
        }
        self.save_or_tell(changed, window, cx, |_, _, _, _| {});
        if others.is_empty() {
            return then(self, formats, window, cx);
        }
        let worker = crate::workers::of_project(&self.root, cx);
        let work = cx.background_spawn(async move {
            for path in others {
                if let Some(format) = change_format_of(&worker, &path, &change).await {
                    formats.push((path, format));
                }
            }
            formats
        });
        self.go_on(Box::pin(work), window, cx, then);
    }

    /// `ToggleReadOnlyAttributeAction`: after saving everything, each file writable or read-only, the other way round. `then` hears
    /// what is wrong with the first that can't be.
    pub(crate) fn toggle_read_only_files(
        &mut self,
        paths: Vec<MachinePathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(Option<String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.cut_off.get() {
            return then(None, window, cx);
        }
        // ToggleReadOnlyAttributePanel saves pending edits before locking the file.
        self.save_all_then(SaveReason::Asked, window, cx, |this, is_saved, window, cx| {
            if !is_saved {
                return then(None, window, cx);
            }
            let toggled = disk::toggle_read_only(&this.root, &paths, cx);
            this.go_on(toggled, window, cx, |this, toggled, window, cx| {
                let mut error = None;
                for (path, toggled) in paths.into_iter().zip(toggled) {
                    match toggled {
                        Ok(stamp) => this.writability_changed(&[(path, stamp)], cx),
                        Err(reason) => error = error.or(Some(reason)),
                    }
                }
                then(error, window, cx);
            });
        });
    }

    /// The popup of the status bar's line separators.
    pub(crate) fn show_line_separators(&mut self, origin: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_editor::document::Endings;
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
                let endings = *endings;
                this.change_formats(vec![path.clone()], move |format| FileFormat { endings, ..format }, window, cx, |_, _, _, _| {});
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
