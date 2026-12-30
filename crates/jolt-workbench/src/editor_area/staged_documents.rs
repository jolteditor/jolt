// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/index/vfs/GitIndexVirtualFile.kt
// - plugins/git4idea/backend/src/index/vfs/GitIndexFileSystemRefresher.kt
// - plugins/git4idea/backend/src/index/GitStageDiffUtil.kt
// - plugins/git4idea/backend/src/index/GitStageTracker.kt

//! The documents of staged files (`GitIndexVirtualFile`): the text git's index has of a file, which a comparison of the
//! staging area shows and changes. A save, or leaving the comparison, writes it into the index and leaves the file on disk
//! alone.

use super::files::{SaveOutcome, Stored};
use super::storage::FileState;
use super::*;
use crate::change_diff::ChangeRequest;
use crate::git::Repository;
use jolt_editor::document::{Document, Opened, decode};
use jolt_git::StagedFile;
use std::sync::Arc;

/// A file's text in the index, as read from there.
#[derive(Clone)]
pub(super) struct Staged {
    pub repository: Repository,
    pub path: PathBuf,
    pub file: StagedFile,
    pub bytes: Vec<u8>,
}

impl Staged {
    /// None for a file that the index doesn't have.
    pub async fn read(repository: &Repository, path: &Path) -> Result<Option<Self>, String> {
        let Some(file) = repository.staged_file(path).await.map_err(|error| error.0)? else { return Ok(None) };
        let bytes = repository.file_content("", path).await.map_err(|error| error.0)?;
        Ok(Some(Self { repository: repository.clone(), path: path.to_path_buf(), file, bytes }))
    }

    /// The same at once, for saving and for what the user is asked then, which don't go through the worker yet.
    pub fn read_here(repository: &Repository, path: &Path) -> Result<Option<Self>, String> {
        let here = repository.here();
        let Some(file) = here.staged_file(path).map_err(|error| error.0)? else { return Ok(None) };
        let bytes = here.file_content("", path).map_err(|error| error.0)?;
        Ok(Some(Self { repository: repository.clone(), path: path.to_path_buf(), file, bytes }))
    }

    /// None for a file that isn't text.
    pub fn document(&self) -> Option<Arc<Document>> {
        decode(&self.bytes, &self.path).map(Arc::new)
    }
}

pub(super) struct StagedDocument {
    repository: Repository,
    path: PathBuf,
    /// What the index held when the text was read or written (`GitIndexVirtualFile.CachedData`).
    file: StagedFile,
    editor: Entity<Editor>,
    state: FileState,
    _changes: gpui::Subscription,
}

impl EditorArea {
    fn staged_document(&mut self, path: &Path) -> Option<&mut StagedDocument> {
        self.staged_documents.iter_mut().find(|document| document.path == path)
    }

    pub(super) fn staged_format(&self, path: &Path) -> Option<jolt_editor::document::FileFormat> {
        self.staged_documents.iter().find(|document| document.path == path).map(|document| document.state.format)
    }

    /// The editor with the document of a staged file, whose text was read just now; none if it isn't text.
    pub(super) fn staged_editor(&mut self, staged: Staged, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<Editor>> {
        let path = staged.path.clone();
        if self.staged_document(&path).is_some() {
            self.take_staged(staged, window, cx);
            return self.staged_document(&path).map(|document| document.editor.clone());
        }
        let text = staged.document()?;
        let TabContent::Editor(editor) = Self::build_content(Opened::Text(text.clone()), window, cx) else { return None };
        editor.update(cx, |editor, _| editor.set_unseen());
        let changes = cx.subscribe(&editor, move |this, _, event, cx| {
            if matches!(event, EditorEvent::DocumentChanged(_)) {
                this.staged_text_changed(&path, cx);
            }
        });
        let Staged { repository, path, file, .. } = staged;
        self.recall_commands(&Stored::Index(path.clone()), &editor, cx);
        self.staged_documents.push(StagedDocument {
            repository,
            path,
            file,
            editor: editor.clone(),
            state: FileState::new(text),
            _changes: changes,
        });
        Some(editor)
    }

    pub(super) fn staged_text_changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(document) = self.staged_document(path) else { return };
        let was_unsaved = document.state.dirty;
        document.state.changed(document.editor.read(cx).document());
        if document.state.dirty != was_unsaved {
            cx.emit(EditorAreaEvent::UnsavedChanged);
        }
        self.refresh_line_status(path, cx);
        self.drop_lost_redos(&Stored::Index(path.to_path_buf()), cx);
        crate::autosave::user_activity(cx);
        cx.notify();
    }

    /// The editor with the staged document, if the file has one.
    pub(super) fn cached_staged(&self, path: &Path) -> Option<Entity<Editor>> {
        self.staged_documents.iter().find(|document| document.path == path).map(|document| document.editor.clone())
    }

    /// The staged file that `editor` has the document of.
    pub(super) fn staged_path_of(&self, editor: &Entity<Editor>) -> Option<PathBuf> {
        self.staged_documents.iter().find(|document| document.editor == *editor).map(|document| document.path.clone())
    }

    /// The staged document's text, if the file has one.
    pub(super) fn staged_text(&self, path: &Path, cx: &App) -> Option<String> {
        let document = self.staged_documents.iter().find(|document| document.path == path)?;
        Some(document.editor.read(cx).text())
    }

    /// The staged files whose text here isn't in the index yet.
    pub(crate) fn unsaved_staged_paths(&self) -> Vec<PathBuf> {
        self.staged_documents.iter().filter(|document| document.state.dirty).map(|document| document.path.clone()).collect()
    }

    /// The index holds `staged` now (`applyRefresh`, `reloadDocuments`): the document takes that text, but asks first when it has
    /// unsaved changes.
    fn take_staged(&mut self, staged: Staged, window: &mut Window, cx: &mut Context<Self>) {
        let Some(document) = self.staged_document(&staged.path).filter(|document| document.file != staged.file) else { return };
        if document.state.dirty {
            self.queue_conflict(Stored::Index(staged.path), window, cx);
        } else {
            self.load_staged(staged, cx);
        }
    }

    /// The document takes the text that the index holds (`reloadFromDisk`).
    pub(super) fn load_staged(&mut self, staged: Staged, cx: &mut Context<Self>) {
        let Some(at) = self.staged_documents.iter().position(|document| document.path == staged.path) else { return };
        let Some(text) = staged.document() else {
            self.staged_documents.remove(at);
            return;
        };
        let document = &mut self.staged_documents[at];
        document.file = staged.file;
        let was_unsaved = std::mem::replace(&mut document.state, FileState::new(text.clone())).dirty;
        document.editor.clone().update(cx, |editor, cx| editor.reload(&text, cx));
        if was_unsaved {
            cx.emit(EditorAreaEvent::UnsavedChanged);
        }
    }

    /// The document stays unsaved; its next save replaces what the index holds now.
    pub(super) fn keep_over_staged(&mut self, staged: Staged) {
        if let Some(document) = self.staged_document(&staged.path) {
            document.file = staged.file;
        }
    }

    /// What the index holds of a file whose document has unsaved changes, and that document's editor.
    pub(super) fn conflicting_staged(&mut self, path: &Path) -> Option<(Staged, Entity<Editor>)> {
        let document = self.staged_document(path).filter(|document| document.state.dirty)?;
        let editor = document.editor.clone();
        Some((Staged::read_here(&document.repository, path).ok().flatten()?, editor))
    }

    /// Reads what the index holds of a staged document's file again, over its unsaved changes.
    pub(super) fn revert_staged(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(document) = self.staged_document(path) else { return };
        match Staged::read_here(&document.repository, path) {
            Ok(Some(staged)) => self.load_staged(staged, cx),
            Ok(None) => self.staged_documents.retain(|document| document.path != path),
            Err(error) => log::error!("cannot read the staged file: {error}"),
        }
    }

    /// The repository may have changed: reads the staged files again that differ (`GitIndexFileSystemRefresher.refresh`).
    pub(crate) fn refresh_staged_documents(&mut self, cx: &mut Context<Self>) {
        if self.staged_documents.is_empty() {
            return;
        }
        let known: Vec<_> = self
            .staged_documents
            .iter()
            .map(|document| (document.repository.clone(), document.path.clone(), document.file.clone()))
            .collect();
        let task = cx.background_spawn(async move {
            let mut read = Vec::new();
            for (repository, path, file) in known {
                let Ok(now) = repository.staged_file(&path).await else { continue };
                if now.as_ref() != Some(&file)
                    && let Ok(staged) = Staged::read(&repository, &path).await
                {
                    read.push((path, file, staged));
                }
            }
            read
        });
        cx.spawn(async move |this, cx| {
            let read = task.await;
            let Some(this) = this.upgrade() else { return };
            if read.is_empty() {
                return;
            }
            cx.update(|cx| {
                let take = |window: &mut Window, cx: &mut App| this.update(cx, |this, cx| this.apply_refresh(read, window, cx));
                cx.with_window(this.entity_id(), take);
            });
        })
        .detach();
    }

    /// Takes what was read from the index, for documents that were as they were then: the path, what the document had read, and
    /// what there is now.
    fn apply_refresh(&mut self, read: Vec<(PathBuf, StagedFile, Option<Staged>)>, window: &mut Window, cx: &mut Context<Self>) {
        for (path, file, staged) in read {
            // `isOutdated`.
            if self.staged_document(&path).is_none_or(|document| document.file != file) {
                continue;
            }
            match staged {
                Some(staged) => self.take_staged(staged, window, cx),
                // The index doesn't have it any more (`GitIndexVirtualFile.isValid`).
                None => self.staged_documents.retain(|document| document.path != path),
            }
        }
    }

    /// Writes the unsaved text of a staged file into the index (`GitIndexFileSystemRefresher.write`). If the index has another
    /// text by now, it isn't written: the user is asked which one to keep.
    pub(super) fn save_staged(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> SaveOutcome {
        let stored = Stored::Index(path.to_path_buf());
        if self.conflicts.contains(&stored) {
            return SaveOutcome::Vetoed;
        }
        let Some(own) = self.staged_document(path).map(|document| document.editor.clone()) else { return SaveOutcome::Saved };
        let active = self.focused_editor_of(&own, window, cx);
        let is_active = active.is_some();
        let editor = active.unwrap_or(own);
        let Some(document) = self.staged_document(path) else { return SaveOutcome::Saved };
        if !document.state.dirty && !editor.read(cx).has_spaces_to_strip() {
            return SaveOutcome::Saved;
        }
        editor.update(cx, |editor, cx| editor.prepare_to_save(is_active, cx));
        let text = editor.read(cx).document().clone();
        document.state.changed(&text);
        if document.state.dirty {
            let failed = |error: jolt_git::Error| SaveOutcome::Failed(stored.clone(), std::io::Error::other(error.0));
            match document.repository.here().staged_file(path) {
                Ok(Some(now)) if now == document.file => {}
                Ok(Some(_)) => {
                    self.queue_conflict(stored, window, cx);
                    return SaveOutcome::Vetoed;
                }
                Ok(None) => {
                    self.staged_documents.retain(|document| document.path != path);
                    return SaveOutcome::Saved;
                }
                Err(error) => {
                    document.state.failed = true;
                    return failed(error);
                }
            }
            document.state.format = document.state.format.for_writing(&text);
            let bytes = document.state.bytes_for(&text);
            match document.repository.here().write_staged(path, &document.file, &bytes) {
                Ok(file) => document.file = file,
                Err(error) => {
                    document.state.failed = true;
                    return failed(error);
                }
            }
            document.state.written(text, &bytes);
            cx.emit(EditorAreaEvent::VcsChanged);
        }
        editor.update(cx, |editor, cx| editor.saved(is_active, cx));
        cx.notify();
        SaveOutcome::Saved
    }

    /// Whether saving when idle leaves a staged document out, as it does files.
    pub(super) fn is_staged_not_to_save_when_idle(&self, path: &Path, cx: &App) -> bool {
        let document = self.staged_documents.iter().find(|document| document.path == path);
        document.is_none_or(|document| document.state.failed || document.editor.read(cx).is_composing())
    }

    pub(super) fn staged_document_paths(&self) -> Vec<PathBuf> {
        self.staged_documents.iter().map(|document| document.path.clone()).collect()
    }

    /// Saves the staged documents that no comparison shows any more (`StagedDiffRequest`'s `SaveIndexFilesAssignmentTracker`) and
    /// lets go of those without a history. `shown` is a comparison outside the tabs.
    pub(super) fn release_staged(&mut self, shown: Option<&ChangeRequest>, window: &mut Window, cx: &mut Context<Self>) {
        let is_shown = |this: &Self, path: &Path| {
            let in_tab = this.tabs.iter().any(|tab| match &tab.content {
                TabContent::Diff(diff) => diff.staged.as_deref() == Some(path),
                _ => false,
            });
            in_tab || shown.and_then(ChangeRequest::staged_path) == Some(path)
        };
        let mut failures = Vec::new();
        for path in self.staged_document_paths() {
            if is_shown(self, &path) {
                continue;
            }
            if let SaveOutcome::Failed(stored, error) = self.save_staged(&path, window, cx) {
                failures.push((stored, error));
            }
            let is_kept = |document: &StagedDocument| document.state.dirty || document.editor.read(cx).has_history();
            self.staged_documents.retain(|document| document.path != path || is_kept(document));
        }
        self.show_save_failures(failures, window, cx);
    }
}
