// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileDocumentManagerImpl.java.

//! The documents of files (`FileDocumentManager`): a file's document is its tab's, or, for a file
//! changed without one (Replace in Files, a usage preview), one of its own, which is saved,
//! reloaded and asked about as a tab's is, and which a tab opened later shows.

use super::disk::{self, Read};
use super::files::Stored;
use super::staged_documents::Staged;
use super::*;
use crate::change_diff::{ChangeRequest, Revision};
use crate::clipboard_diff::{ClipboardDiff, SideContent};
use crate::find_files::Buffers;
use crate::project_files::ProjectFiles;
use jolt_editor::document::{CONTENT_LOAD_LIMIT, FileFormat};
use jolt_editor::{Document, DocumentChange};
use jolt_protocol::{ContentHash, FileOnDisk, FileSaved, FileToSave, ReadFile, SaveFiles};
use std::sync::Arc;

impl EditorArea {
    /// The file's document and its state on disk, of its tab or its own.
    pub(super) fn entry(&self, path: &MachinePath) -> Option<&EditorTab> {
        self.tabs.iter().chain(&self.documents).find(|tab| tab.path == path)
    }

    pub(super) fn entry_mut(&mut self, path: &MachinePath) -> Option<&mut EditorTab> {
        self.tabs.iter_mut().chain(&mut self.documents).find(|tab| tab.path == path)
    }

    /// The files with a document (comparisons have none of their own).
    pub(crate) fn document_paths(&self) -> Vec<MachinePathBuf> {
        self.tabs.iter().chain(&self.documents).filter(|tab| tab.is_file()).map(|tab| tab.path.clone()).collect()
    }

    /// The editor whose document and history are the file's (`getCachedDocument`), if it has any.
    pub(crate) fn cached_editor(&self, path: &MachinePath) -> Option<Entity<Editor>> {
        match &self.entry(path)?.content {
            TabContent::Editor(editor) => Some(editor.clone()),
            _ => None,
        }
    }

    /// The editor with the focus that shows the document of `source`: itself, another of its tab or a comparison's side
    /// (`TrailingSpacesStripper.getActiveEditor`).
    pub(super) fn focused_editor_of(&self, source: &Entity<Editor>, window: &Window, cx: &App) -> Option<Entity<Editor>> {
        let is_source = |content: &TabContent| matches!(content, TabContent::Editor(editor) if editor == source);
        let own = self.tabs.iter().find(|tab| is_source(&tab.content));
        let own =
            own.into_iter().flat_map(|tab| std::iter::once(&tab.content).chain(tab.mirrors.values())).find_map(|content| match content {
                TabContent::Editor(editor) if editor.focus_handle(cx).contains_focused(window, cx) => Some(editor.clone()),
                _ => None,
            });
        own.or_else(|| {
            self.tabs.iter().find_map(|tab| match &tab.content {
                TabContent::Diff(diff) => diff.view.read(cx).viewer().read(cx).focused_side_of(source, window, cx),
                _ => None,
            })
        })
    }

    /// The texts of all files with a document.
    pub(crate) fn buffers(&self, cx: &App) -> Arc<Buffers> {
        let mut buffers = Buffers::new(self.root.clone());
        for tab in self.tabs.iter().chain(&self.documents).filter(|tab| tab.is_file()) {
            if let TabContent::Editor(editor) = &tab.content {
                buffers.add(tab.path.clone(), editor.read(cx).document().clone(), tab.dirty());
            }
        }
        Arc::new(buffers)
    }

    /// Whether the project is in a Git repository that Git may look at.
    pub(crate) fn has_repository(&self, cx: &App) -> bool {
        let repository = ProjectFiles::find(cx, |folders| folders.repository(&self.root));
        repository.flatten().is_some() && crate::git::is_trusted(&self.root)
    }

    /// The text files open in tabs, in the tabs' order, which a search goes through first.
    pub(crate) fn open_text_files(&self, _: &App) -> Vec<MachinePathBuf> {
        self.tabs.iter().filter(|tab| tab.is_file() && matches!(tab.content, TabContent::Editor(_))).map(|tab| tab.path.clone()).collect()
    }

    /// The files whose tabs are selected, in every split and window.
    pub(crate) fn shown_paths(&self) -> Vec<MachinePathBuf> {
        let active = self.active_tab().map(MachinePath::to_path_buf);
        active.into_iter().chain(self.groups.selected.values().cloned()).collect()
    }

    /// Opens the file at `path` with the caret at `offset` (`OpenFileDescriptor.navigate`); without
    /// `focus` its editor doesn't take the focus.
    pub(crate) fn navigate_to(&mut self, path: MachinePathBuf, offset: usize, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.remember(cx);
        self.open_at_path(path.clone(), if focus { OpenMode::Focus } else { OpenMode::Select }, window, cx);
        self.once_open(&path, window, cx, move |editor, cx| editor.move_caret_and_center(offset, cx));
    }

    /// Does something to the editor of a file that was just opened, once its text is there.
    fn once_open(
        &mut self,
        path: &MachinePath,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Editor, &mut Context<Editor>) + 'static,
    ) {
        self.with_document(path, window, cx, |_, editor, _, cx| {
            if let Some(editor) = editor {
                editor.update(cx, then);
            }
        });
    }

    /// Shows a place of a file as a selection in a tree does (`requestNavigate` without the focus and
    /// `recordAsBackHistory`), in the preview tab when asked.
    pub(crate) fn show_place(
        &mut self,
        path: MachinePathBuf,
        offset: Option<usize>,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_at_path(path.clone(), if preview { OpenMode::Preview } else { OpenMode::Select }, window, cx);
        if let Some(offset) = offset {
            self.once_open(&path, window, cx, move |editor, cx| editor.move_caret_and_center(offset, cx));
        }
    }

    /// The same for a line, whose start the caret goes to.
    pub(crate) fn show_line(
        &mut self,
        path: MachinePathBuf,
        line: Option<usize>,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_place(path.clone(), None, preview, window, cx);
        if let Some(line) = line {
            self.go_to_line(&path, line, 0, window, cx);
        }
    }

    /// Puts the caret of the open file at `path` at a line and a column, or as near to them as the text goes.
    pub(crate) fn go_to_line(&mut self, path: &MachinePath, line: usize, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.once_open(path, window, cx, move |editor, cx| {
            let document = editor.document();
            let offset = document.char_index(line.min(document.line_count() - 1), column);
            editor.move_caret_and_center(offset, cx)
        });
    }

    /// Goes to a place that a language server tells (`LspDefinitionNavigationTarget.navigationRequest`).
    pub(crate) fn navigate_to_target(&mut self, target: &jolt_lsp::Target, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate_to_place(target, true, window, cx);
    }

    /// The same, with the focus or without.
    pub(crate) fn navigate_to_place(&mut self, target: &jolt_lsp::Target, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.remember(cx);
        self.open_at_path(target.path.clone(), if focus { OpenMode::Focus } else { OpenMode::Select }, window, cx);
        let start = target.range.start;
        self.once_open(&target.path, window, cx, move |editor, cx| {
            let offset = jolt_lsp::to_offset(editor.document().rope(), start).unwrap_or(0);
            editor.move_caret_and_center(offset, cx);
        });
    }

    /// Opens a file as a language server asks, with what it asks for selected (`LspServerNotificationsHandlerImpl.openFile`).
    /// Whether an editor has it then.
    pub(crate) fn show_document(
        &mut self,
        path: MachinePathBuf,
        selection: Option<jolt_lsp::types::Range>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(range) = selection else {
            self.remember(cx);
            self.open_at_path(path.clone(), if focus { OpenMode::Focus } else { OpenMode::Select }, window, cx);
            return self.has_text(&path);
        };
        let target = jolt_lsp::Target { path, range };
        self.navigate_to_place(&target, focus, window, cx);
        self.once_open(&target.path, window, cx, move |editor, cx| {
            let rope = editor.document().rope();
            let place = |position| jolt_lsp::to_offset(rope, position);
            if let (Some(start), Some(end)) = (place(range.start), place(range.end))
                && start != end
            {
                editor.select_range(start, end, cx);
            }
        });
        self.has_text(&target.path)
    }

    /// Opens a file that was searched for, at a place in it if there is one.
    pub(crate) fn open_found(
        &mut self,
        path: MachinePathBuf,
        offset: Option<usize>,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match offset {
            _ if split => self.open_in_right_split(path, offset, window, cx),
            Some(offset) => self.navigate_to(path, offset, true, window, cx),
            None => self.open(path, window, cx),
        }
    }

    /// Whether a file is open with a text, or is being read.
    fn has_text(&self, path: &MachinePath) -> bool {
        self.entry(path).is_some_and(|tab| matches!(tab.content, TabContent::Editor(_) | TabContent::Loading(_)))
    }

    /// `FileDocumentManager.getDocument`: the file's editor, made without a tab when it has none.
    /// `read` is the file as the caller has read it: a save then takes a later change on
    /// disk for the conflict it is.
    pub(crate) fn document_editor(
        &mut self,
        path: &MachinePath,
        read: Read,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Editor>> {
        if let Some(editor) = self.cached_editor(path) {
            return Some(editor);
        }
        if let Some(entry) = self.entry(path) {
            if entry.is_loading() {
                self.loaded(path, read, window, cx);
            }
            return self.cached_editor(path);
        }
        // A background request for a text document must not start an image decoder.
        if !matches!(read.opened, Opened::Text(_)) {
            return None;
        }
        let content = Self::build_content(read.opened, window, cx);
        let TabContent::Editor(editor) = &content else { return None };
        let editor = editor.clone();
        editor.update(cx, |editor, _| editor.set_unseen());
        let mut tab = EditorTab::new(path.to_path_buf(), 0, false, content);
        tab.stamp = read.stamp;
        tab.attach(read.hash, &self.read_only_handler(cx.weak_entity()), cx);
        self.documents.push(tab);
        self.recall_commands(&Stored::Disk(path.to_path_buf()), &editor, cx);
        self.show_bookmarks(path, cx);
        Some(editor)
    }

    /// What each side of a comparison of `request` shows: a revision's text, or, for the file in the work tree and the staged one,
    /// the editor with its document (`DiffContentFactory.create(project, file)`), which can be changed there.
    pub(crate) fn load_change(
        &mut self,
        request: ChangeRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Task<Result<[SideContent; 2], String>> {
        let path = request.local_path().map(MachinePath::to_path_buf);
        let repository = crate::git::Repository::discover(&request.root, cx);
        let cached = path.as_ref().and_then(|path| self.cached_editor(path));
        let text = cached.as_ref().map(|editor| editor.read(cx).text());
        let read = path.as_ref().filter(|_| text.is_none()).map(|path| disk::read(&self.root, path, cx));
        let task = cx.background_spawn({
            let request = request.clone();
            async move {
                let read = match read {
                    Some(read) => read.await.filter(|read| read.document().is_some()),
                    None => None,
                };
                let text = text.or_else(|| Some(read.as_ref()?.document()?.contents().to_string()));
                let repository = repository.ok_or_else(|| "Not a Git repository".to_owned())?;
                let staged = match request.staged_path() {
                    Some(path) => Staged::read(&repository, path).await?,
                    None => None,
                };
                let staged_text = match &staged {
                    Some(staged) => Some(crate::encodings::text_of_revision(&repository, &staged.bytes, &staged.path).await),
                    None => None,
                };
                let texts = request.load(&repository, |revision| match revision {
                    Revision::Local => text.clone(),
                    Revision::Staged => staged_text.clone(),
                    Revision::Commit(_) => None,
                });
                let texts = texts.await?;
                Ok::<_, String>((texts, read, staged))
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (texts, read, staged) = task.await?;
            let made = super::floating::update_here(&this, cx, |this, window, cx| {
                let staged = staged.and_then(|staged| this.staged_editor(staged, window, cx));
                let made = path.zip(read).and_then(|(path, read)| {
                    let had_document = this.entry(&path).is_some();
                    let editor = this.document_editor(&path, read, window, cx);
                    if let Some(entry) = this.documents.iter_mut().find(|entry| !had_document && entry.path == path) {
                        entry.compared = true;
                    }
                    this.refresh_line_status(&path, cx);
                    editor
                });
                (made, staged)
            });
            let (made, staged) = made.unwrap_or_default();
            let local = cached.or(made);
            let content = |side: &Option<(Revision, MachinePathBuf)>, text: Option<(String, Option<FileFormat>)>| {
                let editor = match side {
                    Some((Revision::Local, _)) => local.clone().map(SideContent::Document),
                    Some((Revision::Staged, _)) => staged.clone().map(SideContent::Staged),
                    _ => None,
                };
                editor.unwrap_or_else(|| text.map_or(SideContent::Missing, |(text, format)| SideContent::Text(text, format)))
            };
            let [before, after] = texts;
            Ok([content(&request.before, before), content(&request.after, after)])
        })
    }

    /// Tells the comparison what the files whose documents it shows are written in now.
    pub(crate) fn update_formats(&self, diff: &Entity<ClipboardDiff>, cx: &mut Context<Self>) {
        let formats = diff.read(cx).revisions().each_ref().map(|side| match side {
            Some((Revision::Local, path)) => Some(self.entry(path)?.file.as_ref()?.format),
            Some((Revision::Staged, path)) => self.staged_format(path),
            _ => None,
        });
        diff.read(cx).viewer().clone().update(cx, |viewer, cx| viewer.set_formats(formats, cx));
    }

    /// The same for the comparisons in tabs.
    pub(super) fn update_shown_formats(&self, cx: &mut Context<Self>) {
        let shown: Vec<_> = self.tabs.iter().filter_map(|tab| Some(tab.diff()?.clone())).collect();
        for diff in shown {
            self.update_formats(&diff, cx);
        }
    }

    /// Lets go of the documents that comparisons made and no longer show, but for those that were changed
    /// (`FileDocumentManager` holds documents weakly). `shown` is a comparison outside the tabs.
    pub(crate) fn release_compared(&mut self, shown: Option<&ChangeRequest>, window: &mut Window, cx: &mut Context<Self>) {
        self.release_staged(shown, window, cx);
        let shown = shown.and_then(ChangeRequest::local_path);
        let in_tabs: std::collections::HashSet<MachinePathBuf> = self
            .tabs
            .iter()
            .filter_map(|tab| match &tab.content {
                TabContent::Diff(diff) => Some(&diff.files),
                _ => None,
            })
            .flat_map(|files| files.iter().flatten().map(|file| file.path.clone()))
            .collect();
        self.documents.retain(|document| {
            let has_history = matches!(&document.content, TabContent::Editor(editor) if editor.read(cx).has_history());
            !document.compared || document.dirty() || has_history || shown == Some(&*document.path) || in_tabs.contains(&document.path)
        });
    }

    /// A usage preview's editor changed the file's text: the file's document takes the change and
    /// its undo history. `before` is the text the preview had read.
    pub(crate) fn preview_edited(
        &mut self,
        path: &MachinePath,
        before: Arc<Document>,
        preview: &Entity<Editor>,
        change: DocumentChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.document_editor(path, Read::text(before), window, cx)
            && !Arc::ptr_eq(editor.read(cx).document(), preview.read(cx).document())
        {
            editor.update(cx, |editor, cx| editor.adopt_document(preview, change, cx));
        }
    }

    /// Opens the file's tab among the tabs as [`EditorTab::open`] does. A document the file already
    /// has becomes the tab's, its unsaved changes and undo history with it.
    pub(super) fn open_tab(
        &mut self,
        side: usize,
        active: Option<usize>,
        path: MachinePathBuf,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let is_open = self.tabs.iter().any(|tab| tab.path == path);
        if !is_open && let Some(old) = self.tabs.iter().position(|tab| tab.preview && tab.side == side) {
            // It makes room for the new one.
            self.keep_view(old, cx);
            self.note_closed(old, side, cx);
        }
        let revision = self.revisions.get(&path).cloned();
        let kept = self.documents.iter().position(|document| document.path == path).map(|at| self.documents.remove(at));
        // A changed file's tab isn't a preview (`FileEditorManagerImpl.fileUpdateChannel`).
        let preview = preview && !kept.as_ref().is_some_and(EditorTab::dirty);
        let place = self.place_after(active, side, cx);
        let (mut read, mut later) = (None, None);
        if !is_open && kept.is_none() && revision.is_none() {
            match crate::workers::in_time(disk::read(&self.root, &path, cx), cx) {
                Ok(answer) => read = Some(Self::opened_or_not(answer)),
                Err(answer) => later = Some(answer),
            }
        }
        let (stamp, hash) = read.as_ref().map(|read| (read.stamp, read.hash)).unwrap_or_default();
        let index = self.add_tab(side, active, path, preview, place, |_| match kept.as_ref().map(|kept| &kept.content) {
            // An editor belongs to the window it was made in: the tab gets one of its own.
            Some(TabContent::Editor(source)) => {
                let content = Self::build_content(Opened::Text(source.read(cx).document().clone()), window, cx);
                if let TabContent::Editor(editor) = &content {
                    editor.update(cx, |editor, cx| editor.sync_document(source, cx));
                }
                content
            }
            _ => match &revision {
                Some(revision) => Self::build_content(revision.opened(), window, cx),
                None => match read {
                    Some(read) => Self::build_content(read.opened, window, cx),
                    None => Self::loading_content(cx),
                },
            },
        });
        if stamp.is_some() {
            self.tabs[index].stamp = stamp;
        }
        if let Some(later) = later {
            let path = self.tabs[index].path.clone();
            self.go_on_later(later, window, cx, move |this, read, window, cx| {
                this.loaded(&path, Self::opened_or_not(read), window, cx);
            });
        }
        self.tabs[index].revision = revision;
        if let Some(kept) = kept {
            self.tabs[index].file = kept.file;
            self.tabs[index].stamp = kept.stamp;
        }
        let access = self.read_only_handler(cx.weak_entity());
        self.tabs[index].attach(hash, &access, cx);
        match is_open {
            false => self.recall(index, cx),
            true => {
                if let TabContent::Editor(editor) = &self.tabs[index].content {
                    let (path, editor) = (self.tabs[index].path.clone(), editor.clone());
                    self.recall_commands(&Stored::Disk(path), &editor, cx);
                }
            }
        }
        let path = self.tabs[index].path.clone();
        self.show_bookmarks(&path, cx);
        index
    }

    /// The file's document changed in memory: Find in Files' usages and preview follow it.
    pub(super) fn notify_find(&mut self, path: &MachinePath, editor: &Entity<Editor>, change: &DocumentChange, cx: &mut Context<Self>) {
        cx.emit(super::EditorAreaEvent::DocumentChanged(path.to_path_buf(), editor.clone(), change.clone()));
        if let Some((popup, _)) = &self.find_files {
            let (popup, path, editor, change) = (popup.clone(), path.to_path_buf(), editor.clone(), change.clone());
            cx.defer(move |cx| popup.update(cx, |popup, cx| popup.document_changed(&path, &editor, &change, cx)));
        }
    }

    /// The file's document is read again from disk: so is Find in Files' copy of it.
    pub(super) fn reload_find(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        if let Some((popup, _)) = &self.find_files {
            let (popup, path) = (popup.clone(), path.to_path_buf());
            cx.defer(move |cx| popup.update(cx, |popup, cx| popup.document_reloaded(&path, cx)));
        }
    }

    /// Writes the file's text made anew from the text so far, none for a missing file, through its
    /// document if it has one, saved at once. The second value of `text` is handed back.
    pub(crate) fn rewrite(
        &mut self,
        path: &MachinePath,
        text: impl FnOnce(Option<&str>) -> (String, bool) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<bool, String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.entry(path).is_some_and(EditorTab::is_loading) {
            let own = path.to_owned();
            return self.with_document(path, window, cx, move |this, _, window, cx| this.rewrite(&own, text, window, cx, then));
        }
        if let Some(editor) = self.cached_editor(path) {
            let doc = editor.read(cx).document().clone();
            let before = doc.contents();
            let (text, flag) = text(Some(&before));
            // Added text leaves the caret where it is.
            let (start, text) = text.strip_prefix(&*before).map_or((0, &*text), |added| (doc.len_chars(), added));
            editor.update(cx, |editor, cx| editor.replace_text(start, doc.len_chars(), text, cx));
            // Once the document has told of its change.
            let path = path.to_owned();
            return cx.defer_in(window, move |this, window, cx| {
                this.save_then(vec![Stored::Disk(path)], window, cx, move |this, _, window, cx| then(this, Ok(flag), window, cx));
            });
        }
        let worker = crate::workers::of_project(&self.root, cx);
        let path = crate::workers::folder(path);
        let written = async move {
            let no_answer = || "No answer from the project's worker".to_owned();
            let read = ReadFile { path: path.clone(), most: CONTENT_LOAD_LIMIT };
            let before = match worker.ask(read).await.ok_or_else(no_answer)? {
                FileOnDisk::Content { content, .. } => Some(String::from_utf8(content).map_err(|error| error.to_string())?),
                FileOnDisk::Missing => None,
                FileOnDisk::TooLarge(_) => return Err("The file is too large".into()),
                FileOnDisk::Failed(error) => return Err(error),
            };
            let expected = before.as_ref().map(|before| ContentHash::of(before.as_bytes()));
            Ok((worker, path, before, expected))
        };
        self.go_on(Box::pin(written), window, cx, move |this, read, window, cx| {
            let (worker, path, before, expected) = match read {
                Ok(read) => read,
                Err(error) => return then(this, Err(error), window, cx),
            };
            let (text, flag) = text(before.as_deref());
            let file = FileToSave { path, expected, content: text.into_bytes() };
            let saved = async move { worker.ask(SaveFiles { files: vec![file], most: 0 }).await?.pop() };
            this.go_on(Box::pin(saved), window, cx, move |this, saved, window, cx| {
                let saved = match saved {
                    Some(FileSaved::Saved(_)) => Ok(flag),
                    Some(FileSaved::Failed(error)) => Err(error),
                    Some(FileSaved::Changed(_)) => Err("The file has changed".into()),
                    None => Err("No answer from the project's worker".into()),
                };
                then(this, saved, window, cx);
            });
        });
    }

    /// `showLine`: opens the file with its line of `source` selected.
    pub(crate) fn show_exclusion(&mut self, file: &MachinePath, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate_to(file.to_owned(), 0, true, window, cx);
        let source = source.to_owned();
        self.once_open(file, window, cx, move |editor, cx| {
            let text = editor.document().contents();
            if let Some(at) = jolt_util::analysis_ignore::line_offset(&text, &source) {
                let start = text[..at].chars().count();
                editor.move_caret_and_center(start, cx);
                editor.select_range(start, start + source.chars().count(), cx);
            }
        });
    }

    /// Makes Replace in Files' replacements in the files' documents, their editors left as they
    /// are and none opened (`ReplaceInProjectManager.replaceUsage`: `document.replaceString`), all as one step to undo.
    pub(crate) fn replace_in_files(&mut self, changes: Vec<crate::find_files::FileChange>, window: &mut Window, cx: &mut Context<Self>) {
        let paths = changes.iter().map(|change| change.path.clone()).collect();
        // `ensureUsagesWritable`.
        let replace = move |this: &mut Self, answer: Result<(), String>, window: &mut Window, cx: &mut Context<Self>| {
            if answer.is_ok() {
                this.replace_writable(changes, window, cx);
            }
        };
        self.read_only_handler(cx.weak_entity()).ensure_writable(paths, self, replace, window, cx);
    }

    fn replace_writable(&mut self, changes: Vec<crate::find_files::FileChange>, window: &mut Window, cx: &mut Context<Self>) {
        let paths = changes.iter().map(|change| change.path.clone()).collect();
        self.with_documents(paths, window, cx, move |this, editors, _, cx| {
            let mut edits = Vec::new();
            for (change, editor) in changes.into_iter().zip(editors) {
                let Some(editor) = editor else { continue };
                // Another text than the one the usages were found in has none of them there.
                if ContentHash::of(editor.read(cx).document().contents().as_bytes()) == change.stamp {
                    edits.push((change.path, editor, vec![(change.start..change.end, change.text)]));
                }
            }
            let name = jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", "find.replace.command", &[], cx);
            this.run_command(&name.unwrap_or_default(), true, Done::default(), edits, None, cx);
        });
    }
}
