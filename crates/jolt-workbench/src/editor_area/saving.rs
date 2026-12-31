// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileDocumentManagerImpl.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/MemoryDiskConflictResolver.java

//! Saves documents. The project's worker writes them, so how it went is known later: a document stays unsaved until then, and may
//! have been changed again by that time.

use std::sync::Arc;

use futures::FutureExt as _;
use jolt_editor::charset::{Detected, detected};
use jolt_editor::document::{CONTENT_LOAD_LIMIT, Document, FileFormat};
use jolt_protocol::{ContentHash, FileOnDisk, FileSaved, GitStagedSaved};

use super::disk::{self, ToSave};
use super::files::Stored;
use super::storage::FileState;
use super::*;
use crate::workers;

/// What became of texts that were to be saved.
#[derive(Default)]
pub(super) struct Saved {
    /// The files that were written.
    pub files: Vec<MachinePathBuf>,
    /// Whether one stays unsaved because of a conflict or the file's deletion (`SaveVetoException`).
    pub is_vetoed: bool,
    pub failures: Vec<(Stored, String)>,
}

impl Saved {
    pub fn is_complete(&self) -> bool {
        !self.is_vetoed && self.failures.is_empty()
    }
}

/// A text on its way to where it is stored.
struct Sent {
    number: u64,
    stored: Stored,
    text: Arc<Document>,
    format: FileFormat,
    detected: Option<Detected>,
    hash: ContentHash,
    editor: Entity<Editor>,
    /// Whether the editor had the focus.
    is_active: bool,
}

enum Answer {
    File(FileSaved),
    Staged(Result<GitStagedSaved, jolt_git::Error>),
}

/// The texts that were sent, and an answer for each.
type Sending = (Vec<Sent>, BoxFuture<'static, Vec<Answer>>);

impl EditorArea {
    fn state_of(&mut self, stored: &Stored) -> Option<&mut FileState> {
        match stored {
            Stored::Disk(path) => self.entry_mut(path)?.file.as_mut(),
            Stored::Index(path) => self.staged_document(path).map(|document| &mut document.state),
        }
    }

    fn editor_of(&self, stored: &Stored) -> Option<Entity<Editor>> {
        match stored {
            Stored::Disk(path) => self.cached_editor(path),
            Stored::Index(path) => self.cached_staged(path),
        }
    }

    /// Goes on with an answer: at once if that comes in time for what is drawn next, or else when it comes. `window` may be closed
    /// by then, and another one that shows the editors is taken.
    pub(super) fn go_on<A: 'static>(
        &mut self,
        answer: BoxFuture<'static, A>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, A, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let later = match workers::in_time(answer, cx) {
            Ok(answer) => return then(self, answer, window, cx),
            Err(later) => later,
        };
        self.go_on_later(later, window, cx, then);
    }

    /// The same without waiting.
    pub(super) fn go_on_later<A: 'static>(
        &mut self,
        answer: impl Future<Output = A> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, A, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let window = window.window_handle();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let Some(this) = this.upgrade() else { return };
            cx.update(|cx| {
                let id = this.entity_id();
                let go_on = |window: &mut Window, cx: &mut App| this.update(cx, |this, cx| then(this, answer, window, cx));
                match cx.windows().contains(&window) {
                    true => _ = window.update(cx, |_, window, cx| go_on(window, cx)),
                    false => _ = cx.with_window(id, go_on),
                }
            });
        })
        .detach();
    }

    /// `doSaveDocument`: sends the texts that aren't saved. A queued conflict vetoes the save (`maySaveDocument`). A text replaces only
    /// the content that its document was read from, or that Keep Memory Changes kept it over.
    fn send(&mut self, stored: Vec<Stored>, window: &mut Window, cx: &mut Context<Self>) -> (Saved, Option<Sending>) {
        let (mut saved, mut files, mut staged) = (Saved::default(), Vec::new(), Vec::new());
        let (mut texts, mut staged_texts) = (Vec::new(), Vec::new());
        for stored in stored {
            if !self.is_unsaved(&stored, cx) {
                continue;
            }
            if self.conflicts.contains(&stored) {
                saved.is_vetoed = true;
                continue;
            }
            let Some((sent, content)) = self.prepare(stored, window, cx) else { continue };
            let Some(state) = self.state_of(&sent.stored) else { continue };
            if content.len() as u64 > CONTENT_LOAD_LIMIT {
                state.failed = true;
                saved.failures.push((sent.stored, "File exceeds the editor size limit".into()));
                continue;
            }
            // What is still on its way is there before this.
            let expected = state.sent.or_else(|| state.known());
            match &sent.stored {
                Stored::Disk(path) => {
                    state.sent = Some(sent.hash);
                    files.push(ToSave { path: path.clone(), expected, content });
                    texts.push(sent);
                }
                // Which text the index has is known by its answer only. This one stays unsaved until the next save.
                Stored::Index(_) if state.sent.is_some_and(|before| before != sent.hash) => saved.is_vetoed = true,
                Stored::Index(path) => {
                    state.sent = Some(sent.hash);
                    let Some(document) = self.staged_document(path) else { continue };
                    let (repository, file) = (document.repository.clone(), document.file.clone());
                    staged.push(repository.save_staged(path, file, content, cx).map(Answer::Staged));
                    staged_texts.push(sent);
                }
            }
        }
        if texts.is_empty() && staged_texts.is_empty() {
            return (saved, None);
        }
        let files = (!files.is_empty()).then(|| disk::save(&self.root, files, cx));
        let answers = async move {
            let mut answers: Vec<_> = match files {
                Some(files) => files.await.into_iter().map(Answer::File).collect(),
                None => Vec::new(),
            };
            answers.extend(futures::future::join_all(staged).await);
            answers
        };
        texts.extend(staged_texts);
        (saved, Some((texts, answers.boxed())))
    }

    pub(crate) fn has_unsaved(&mut self, cx: &App) -> bool {
        self.stored().iter().any(|stored| self.is_unsaved(stored, cx))
    }

    /// Where the documents are stored.
    fn stored(&self) -> Vec<Stored> {
        let files = self.document_paths().into_iter().map(Stored::Disk);
        files.chain(self.staged_document_paths().into_iter().map(Stored::Index)).collect()
    }

    /// Whether a save has something to do: spaces that the caret kept go when it has left them, though nothing else changed.
    fn is_unsaved(&mut self, stored: &Stored, cx: &App) -> bool {
        let has_spaces = self.editor_of(stored).is_some_and(|editor| editor.read(cx).has_spaces_to_strip());
        has_spaces || self.state_of(stored).is_some_and(|state| state.dirty)
    }

    /// Changes a text as the options say before it is saved, and gives it with its content for the file. None if it is the same as
    /// what is saved after that.
    fn prepare(&mut self, stored: Stored, window: &mut Window, cx: &mut Context<Self>) -> Option<(Sent, Vec<u8>)> {
        if let Stored::Disk(path) = &stored {
            self.bookmarks.update(cx, |bookmarks, cx| bookmarks.saving(path, cx));
        }
        // The carets of the editor that has the focus keep the spaces before them.
        let own = self.editor_of(&stored)?;
        let active = self.focused_editor_of(&own, window, cx);
        let is_active = active.is_some();
        let editor = active.unwrap_or(own);
        editor.update(cx, |editor, cx| editor.prepare_to_save(is_active, cx));
        let text = editor.read(cx).document().clone();
        let state = self.state_of(&stored)?;
        state.changed(&text);
        if !state.dirty {
            editor.update(cx, |editor, cx| editor.saved(is_active, cx));
            return None;
        }
        state.format = state.format.for_writing(&text);
        let content = state.bytes_for(&text);
        let (detected, hash, format) = (detected(&content), ContentHash::of(&content), state.format);
        self.saves += 1;
        let number = self.saves;
        Some((Sent { number, stored, text, format, detected, hash, editor, is_active }, content))
    }

    /// Takes in what the worker says about the texts that were sent.
    fn take_answers(&mut self, texts: Vec<Sent>, answers: Vec<Answer>, saved: &mut Saved, window: &mut Window, cx: &mut Context<Self>) {
        for (sent, answer) in texts.into_iter().zip(answers) {
            // It may have been closed.
            let Some(state) = self.state_of(&sent.stored) else { continue };
            state.sent = state.sent.filter(|sent_last| *sent_last != sent.hash);
            if sent.number < state.answered {
                continue;
            }
            state.answered = sent.number;
            let known = state.known();
            let path = sent.stored.path().to_owned();
            match answer {
                Answer::File(FileSaved::Saved(stamp)) => {
                    if let Some(entry) = self.entry_mut(&path) {
                        entry.stamp = Some(stamp);
                    }
                    self.written(sent, cx);
                    cx.emit(EditorAreaEvent::Saved(path.clone()));
                    saved.files.push(path);
                }
                Answer::Staged(Ok(GitStagedSaved::Saved(file))) => {
                    if let Some(document) = self.staged_document(&path) {
                        document.file = file;
                    }
                    self.written(sent, cx);
                    cx.emit(EditorAreaEvent::VcsChanged);
                }
                Answer::File(FileSaved::Failed(error)) | Answer::Staged(Err(jolt_git::Error(error))) => {
                    state.failed = true;
                    saved.failures.push((sent.stored, error));
                }
                // The content that was to be there before wasn't saved, which was told already.
                Answer::File(FileSaved::Changed(FileOnDisk::Content { content, .. })) if Some(ContentHash::of(&content)) == known => {
                    saved.is_vetoed = true;
                }
                Answer::File(FileSaved::Changed(FileOnDisk::Missing)) => {
                    saved.is_vetoed = true;
                    self.deleted(&path, cx);
                }
                Answer::File(FileSaved::Changed(file)) => {
                    saved.is_vetoed = true;
                    if let (Some(entry), FileOnDisk::Content { stamp, .. } | FileOnDisk::TooLarge(stamp)) = (self.entry_mut(&path), file) {
                        entry.stamp = Some(stamp);
                    }
                    self.queue_conflict(sent.stored, window, cx);
                }
                Answer::Staged(Ok(GitStagedSaved::Changed)) => {
                    saved.is_vetoed = true;
                    self.queue_conflict(sent.stored, window, cx);
                }
                // The index doesn't have it any more (`GitIndexVirtualFile.isValid`).
                Answer::Staged(Ok(GitStagedSaved::Missing)) => self.staged_documents.retain(|document| document.path != path),
            }
        }
        cx.notify();
    }

    /// A text is stored. The document has that text, unless it was changed again since.
    fn written(&mut self, sent: Sent, cx: &mut Context<Self>) {
        let Sent { stored, text, format, detected, hash, editor, is_active, .. } = sent;
        let now = self.editor_of(&stored).map(|editor| editor.read(cx).document().clone());
        let is_same = now.as_ref().is_some_and(|now| now.same_text(&text));
        let Some(state) = self.state_of(&stored) else { return };
        state.written(text, format, detected, hash);
        if is_same && state.format == format {
            return editor.update(cx, |editor, cx| editor.saved(is_active, cx));
        }
        let dir = self.recovery_dir.clone();
        match (stored, now) {
            (Stored::Disk(path), _) => {
                if let Some(entry) = self.entry_mut(&path) {
                    entry.record(dir.as_deref(), cx);
                }
            }
            (stored, Some(now)) => {
                if let Some(state) = self.state_of(&stored) {
                    state.changed(&now);
                }
            }
            _ => {}
        }
    }

    /// Saves texts so that they last. `then` hears how it went.
    pub(super) fn save_then(
        &mut self,
        stored: Vec<Stored>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Saved, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (mut saved, sending) = self.send(stored, window, cx);
        let Some((texts, answers)) = sending else { return then(self, saved, window, cx) };
        self.go_on(answers, window, cx, move |this, answers, window, cx| {
            this.take_answers(texts, answers, &mut saved, window, cx);
            then(this, saved, window, cx);
        });
    }

    /// The same, with the dialog for what can't be saved. `then` hears whether all is saved, unless it was changed again since.
    pub(super) fn save_or_tell(
        &mut self,
        stored: Vec<Stored>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.save_then(stored, window, cx, |this, saved, window, cx| {
            let is_complete = saved.is_complete();
            this.show_save_failures(saved.failures, window, cx);
            then(this, is_complete, window, cx);
        });
    }

    /// Saves the unsaved files with a name.
    pub(crate) fn save_files_named(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let is_named = |path: &MachinePathBuf| path.file_name().is_some_and(|own| own == name);
        let files = self.unsaved_paths().into_iter().filter(is_named).map(Stored::Disk).collect();
        self.save_then(files, window, cx, |_, _, _, _| {});
    }

    /// Saves all, before something that the worker is asked for: it does that once the files are saved.
    pub(crate) fn save_all(&mut self, reason: SaveReason, window: &mut Window, cx: &mut Context<Self>) {
        self.save_all_then(reason, window, cx, |_, _, _, _| {});
    }

    /// `FileDocumentManagerImpl.saveAllDocuments`: saves each unsaved document, the errors of
    /// those that fail in one Cannot Save Files dialog. A recovered document waits for an explicit
    /// save. `then` hears whether all is saved.
    ///
    /// Saving when idle leaves out a file whose last save failed, where IntelliJ shows the dialog
    /// again each time, and one that an input method is still composing.
    pub(crate) fn save_all_then(
        &mut self,
        reason: SaveReason,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let mut stored = self.stored();
        stored.retain(|stored| self.is_to_save(stored, reason, cx));
        self.save_then(stored, window, cx, |this, saved, window, cx| {
            let is_complete = saved.is_complete();
            this.show_save_failures(saved.failures, window, cx);
            if !saved.files.is_empty() {
                cx.emit(EditorAreaEvent::SavedAll(saved.files));
            }
            then(this, is_complete, window, cx);
        });
    }

    fn is_to_save(&mut self, stored: &Stored, reason: SaveReason, cx: &App) -> bool {
        let is_composing = self.editor_of(stored).is_some_and(|editor| editor.read(cx).is_composing());
        let Some(state) = self.state_of(stored) else { return false };
        (reason == SaveReason::Asked || !state.recovered) && (reason != SaveReason::Idle || !state.failed && !is_composing)
    }

    /// Saves a file that the actions on save changed, which don't run for it once more.
    pub(crate) fn save_again(&mut self, path: &MachinePath, window: &mut Window, cx: &mut Context<Self>) {
        self.save_or_tell(vec![Stored::Disk(path.to_owned())], window, cx, |_, _, _, _| {});
    }

    /// Goes on once a file is saved with all that was typed until then, not if it can't be.
    pub(super) fn once_saved(
        &mut self,
        path: MachinePathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.save_or_tell(vec![Stored::Disk(path.clone())], window, cx, move |this, is_saved, window, cx| {
            match is_saved && this.entry(&path).is_some_and(EditorTab::dirty) {
                true => this.once_saved(path, window, cx, then),
                false => then(this, is_saved, window, cx),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Takes longer than what is drawn next waits for.
    const SLOW: u64 = 2_000;

    struct Project {
        folder: tempfile::TempDir,
        area: gpui::WindowHandle<EditorArea>,
        file: MachinePathBuf,
    }

    impl Project {
        /// A project with a file, whose worker takes `delay` turns for a message.
        fn new(delay: u64, cx: &mut gpui::TestAppContext) -> Self {
            workers::delay_in_test(delay);
            let folder = tempfile::tempdir().unwrap();
            let root = dunce::canonicalize(folder.path()).unwrap();
            jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
            let file = root.join("file.txt");
            std::fs::write(&file, "one\ntwo\n").unwrap();
            cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
            let area = cx.add_window(|_, cx| EditorArea::new(root.into(), cx));
            Self { folder, area, file: file.into() }
        }

        fn update<R>(
            &self,
            cx: &mut gpui::TestAppContext,
            update: impl FnOnce(&mut EditorArea, &mut Window, &mut Context<EditorArea>) -> R,
        ) -> R {
            self.area.update(cx, update).unwrap()
        }

        fn open(&self, cx: &mut gpui::TestAppContext) {
            self.update(cx, |area, window, cx| area.open(self.file.clone(), window, cx));
            cx.run_until_parked();
        }

        /// Puts a text before the others.
        fn type_text(&self, text: &str, cx: &mut gpui::TestAppContext) {
            self.update(cx, |area, _, cx| {
                area.cached_editor(&self.file).expect("a text").update(cx, |editor, cx| editor.replace_text(0, 0, text, cx));
            });
        }

        fn save(&self, cx: &mut gpui::TestAppContext) {
            self.update(cx, |area, window, cx| area.save_all(SaveReason::Asked, window, cx));
        }

        /// The document's text, and whether it has changes that aren't saved.
        fn text(&self, cx: &mut gpui::TestAppContext) -> (String, bool) {
            let text = |area: &mut EditorArea, _: &mut Window, cx: &mut Context<EditorArea>| {
                let text = area.cached_editor(&self.file).expect("a text").read(cx).text().to_string();
                (text, area.entry(&self.file).unwrap().dirty())
            };
            self.update(cx, text)
        }

        fn content(&self) -> String {
            std::fs::read_to_string(&self.file.as_local().unwrap()).unwrap()
        }

        fn conflicts(&self, cx: &mut gpui::TestAppContext) -> usize {
            self.update(cx, |area, _, _| area.conflicts.len())
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            workers::delay_in_test(0);
            _ = &self.folder;
        }
    }

    #[gpui::test]
    fn a_file_that_takes_a_while_to_come(cx: &mut gpui::TestAppContext) {
        let project = Project::new(SLOW, cx);
        let missing = project.file.with_file_name("missing.txt");
        project.update(cx, |area, window, cx| {
            area.navigate_to(project.file.clone(), 5, true, window, cx);
            assert!(area.entry(&project.file).unwrap().is_loading());
            assert!(area.cached_editor(&project.file).is_none() && area.unsaved_paths().is_empty());
        });
        // It has changed by the time that it comes.
        std::fs::write(&project.file.as_local().unwrap(), "one\nTWO\n").unwrap();
        project.update(cx, |area, window, cx| area.reload(std::slice::from_ref(&project.file), window, cx));
        cx.run_until_parked();
        assert_eq!(project.text(cx), ("one\nTWO\n".into(), false));
        project.update(cx, |area, window, cx| {
            let editor = area.cached_editor(&project.file).unwrap();
            assert_eq!(editor.read(cx).caret_offset(), 5);
            assert_eq!(area.tabs.len(), 1);
            // One that isn't there has no text, and closing a tab that is loading leaves nothing behind.
            area.open(missing.clone(), window, cx);
            let index = area.tabs.iter().position(|tab| tab.path == missing).unwrap();
            area.close(index, cx);
        });
        cx.run_until_parked();
        project.update(cx, |area, _, _| assert!(area.entry(&missing).is_none() && area.active_path().is_some()));
    }

    #[gpui::test]
    fn typing_while_a_text_is_on_its_way(cx: &mut gpui::TestAppContext) {
        // With some, an answer comes in time while an earlier one still waits for its turn.
        for delay in [0, 150, 200, 240, 300, SLOW] {
            let project = Project::new(delay, cx);
            project.open(cx);
            project.type_text("a", cx);
            project.save(cx);
            project.type_text("b", cx);
            // Its own text isn't a change by others.
            project.update(cx, |area, window, cx| area.synchronize(window, cx));
            cx.run_until_parked();
            assert_eq!((project.text(cx), project.content()), (("baone\ntwo\n".into(), true), "aone\ntwo\n".into()));
            project.save(cx);
            project.type_text("c", cx);
            project.save(cx);
            cx.run_until_parked();
            assert_eq!((project.text(cx), project.content()), (("cbaone\ntwo\n".into(), false), "cbaone\ntwo\n".into()));
            assert_eq!(project.conflicts(cx), 0);
        }
    }

    #[gpui::test]
    fn a_closed_file_has_all_that_was_typed(cx: &mut gpui::TestAppContext) {
        let project = Project::new(SLOW, cx);
        project.open(cx);
        project.type_text("a", cx);
        project.update(cx, |area, window, cx| area.close_tab(0, window, cx));
        project.type_text("b", cx);
        cx.run_until_parked();
        assert_eq!(project.content(), "baone\ntwo\n");
        project.update(cx, |area, _, _| assert!(area.tabs.is_empty()));
    }

    #[gpui::test]
    fn a_change_by_others_stays(cx: &mut gpui::TestAppContext) {
        for delay in [0, SLOW] {
            let project = Project::new(delay, cx);
            project.open(cx);
            project.type_text("a", cx);
            std::fs::write(&project.file.as_local().unwrap(), "theirs\n").unwrap();
            project.save(cx);
            cx.run_until_parked();
            assert_eq!((project.text(cx), project.content()), (("aone\ntwo\n".into(), true), "theirs\n".into()));
        }
    }
    #[gpui::test]
    fn a_staged_text(cx: &mut gpui::TestAppContext) {
        use crate::test_support::{git, on_worker, repository, wait};
        let project = Project::new(0, cx);
        let (folder, repository) = repository(&[("a", "one\n")]);
        let (path, repository) = (repository.root().join("a"), on_worker(&repository, cx));
        let staged = wait(super::staged_documents::Staged::read_now(&repository, MachinePath::new(&path)), cx).unwrap().unwrap();
        let editor = project.update(cx, |area, window, cx| area.staged_editor(staged, window, cx)).unwrap();
        let mut save = |text: &str| {
            editor.update(cx, |editor, cx| editor.replace_text(0, 0, text, cx));
            project.save(cx);
            cx.run_until_parked();
            project.update(cx, |area, _, _| area.is_staged_unsaved(MachinePath::new(&path)))
        };
        let index = || git(MachinePath::new(folder.path()), &["show", ":a"]);
        assert!(!save("b") && !save("a"));
        assert_eq!((index(), std::fs::read_to_string(folder.path().join("a")).unwrap()), ("abone".into(), "one\n".into()));
        // What others stage stays.
        std::fs::write(folder.path().join("a"), "theirs\n").unwrap();
        git(MachinePath::new(folder.path()), &["add", "a"]);
        assert!(save("c"));
        assert_eq!(index(), "theirs");
    }
}
