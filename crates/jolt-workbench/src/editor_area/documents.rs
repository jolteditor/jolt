// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileDocumentManagerImpl.java.

//! The documents of files (`FileDocumentManager`): a file's document is its tab's, or, for a file
//! changed without one (Replace in Files, a usage preview), one of its own, which is saved,
//! reloaded and asked about as a tab's is, and which a tab opened later shows.

use super::files::Stored;
use super::staged_documents::Staged;
use super::*;
use crate::change_diff::{ChangeRequest, Revision};
use crate::clipboard_diff::{ClipboardDiff, SideContent};
use jolt_editor::document::FileFormat;
use jolt_editor::{Document, DocumentChange};
use std::sync::Arc;

impl EditorArea {
    /// The file's document and its state on disk, of its tab or its own.
    pub(super) fn entry(&self, path: &Path) -> Option<&EditorTab> {
        self.tabs.iter().chain(&self.documents).find(|tab| tab.path == path)
    }

    pub(super) fn entry_mut(&mut self, path: &Path) -> Option<&mut EditorTab> {
        self.tabs.iter_mut().chain(&mut self.documents).find(|tab| tab.path == path)
    }

    /// The files with a document (comparisons have none of their own).
    pub(crate) fn document_paths(&self) -> Vec<PathBuf> {
        self.tabs.iter().chain(&self.documents).filter(|tab| tab.is_file()).map(|tab| tab.path.clone()).collect()
    }

    /// The editor whose document and history are the file's (`getCachedDocument`), if it has any.
    pub(crate) fn cached_editor(&self, path: &Path) -> Option<Entity<Editor>> {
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

    /// The texts of the files that have a document without a tab.
    pub(crate) fn cached_documents(&self, cx: &App) -> Vec<(PathBuf, Arc<Document>)> {
        Self::texts(self.documents.iter(), cx)
    }

    /// The texts of all files with a document, which may differ from the disk.
    pub(crate) fn all_documents(&self, cx: &App) -> Vec<(PathBuf, Arc<Document>)> {
        Self::texts(self.tabs.iter().chain(&self.documents), cx)
    }

    fn texts<'a>(tabs: impl Iterator<Item = &'a EditorTab>, cx: &App) -> Vec<(PathBuf, Arc<Document>)> {
        tabs.filter(|tab| tab.is_file())
            .filter_map(|tab| match &tab.content {
                TabContent::Editor(editor) => Some((tab.path.clone(), editor.read(cx).document().clone())),
                _ => None,
            })
            .collect()
    }

    /// The text files open in tabs, in the tabs' order, which a search goes through first.
    pub(crate) fn open_text_files(&self, _: &App) -> Vec<PathBuf> {
        self.tabs.iter().filter(|tab| tab.is_file() && matches!(tab.content, TabContent::Editor(_))).map(|tab| tab.path.clone()).collect()
    }

    /// The files whose tabs are selected, in every split and window.
    pub(crate) fn shown_paths(&self) -> Vec<PathBuf> {
        let active = self.active_tab().map(Path::to_path_buf);
        active.into_iter().chain(self.groups.selected.values().cloned()).collect()
    }

    /// Opens the file at `path` with the caret at `offset` (`OpenFileDescriptor.navigate`); without
    /// `focus` its editor doesn't take the focus.
    pub(crate) fn navigate_to(&mut self, path: PathBuf, offset: usize, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.remember(cx);
        self.open_at_path(path.clone(), if focus { OpenMode::Focus } else { OpenMode::Select }, window, cx);
        if let Some(editor) = self.cached_editor(&path) {
            editor.update(cx, |editor, cx| editor.move_caret_and_center(offset, cx));
        }
    }

    /// Shows a place of a file as a selection in a tree does (`requestNavigate` without the focus and
    /// `recordAsBackHistory`), in the preview tab when asked.
    pub(crate) fn show_place(&mut self, path: PathBuf, offset: Option<usize>, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open_at_path(path.clone(), if preview { OpenMode::Preview } else { OpenMode::Select }, window, cx);
        if let (Some(offset), Some(editor)) = (offset, self.cached_editor(&path)) {
            editor.update(cx, |editor, cx| editor.move_caret_and_center(offset, cx));
        }
    }

    /// The same for a line, whose start the caret goes to.
    pub(crate) fn show_line(&mut self, path: PathBuf, line: Option<usize>, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.show_place(path.clone(), None, preview, window, cx);
        if let (Some(line), Some(editor)) = (line, self.cached_editor(&path)) {
            editor.update(cx, |editor, cx| {
                let document = editor.document();
                let start = document.char_index(line.min(document.line_count() - 1), 0);
                editor.move_caret_and_center(start, cx)
            });
        }
    }

    /// Puts the caret of the open file at `path` at a line and a column, or as near to them as the text goes.
    pub(crate) fn go_to_line(&mut self, path: &Path, line: usize, column: usize, cx: &mut Context<Self>) {
        if let Some(editor) = self.cached_editor(path) {
            editor.update(cx, |editor, cx| {
                let document = editor.document();
                let offset = document.char_index(line.min(document.line_count() - 1), column);
                editor.move_caret_and_center(offset, cx)
            });
        }
    }

    /// Goes to a place that a language server tells (`LspDefinitionNavigationTarget.navigationRequest`).
    pub(crate) fn navigate_to_target(&mut self, target: &jolt_lsp::Target, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate_to_place(target, true, window, cx);
    }

    /// The same, with the focus or without.
    pub(crate) fn navigate_to_place(&mut self, target: &jolt_lsp::Target, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.remember(cx);
        self.open_at_path(target.path.clone(), if focus { OpenMode::Focus } else { OpenMode::Select }, window, cx);
        if let Some(editor) = self.cached_editor(&target.path) {
            let offset = jolt_lsp::to_offset(editor.read(cx).document().rope(), target.range.start).unwrap_or(0);
            editor.update(cx, |editor, cx| editor.move_caret_and_center(offset, cx));
        }
    }

    /// Opens a file as a language server asks, with what it asks for selected (`LspServerNotificationsHandlerImpl.openFile`).
    /// Whether an editor has it then.
    pub(crate) fn show_document(
        &mut self,
        path: PathBuf,
        selection: Option<jolt_lsp::types::Range>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(range) = selection else {
            self.remember(cx);
            self.open_at_path(path.clone(), if focus { OpenMode::Focus } else { OpenMode::Select }, window, cx);
            return self.cached_editor(&path).is_some();
        };
        let target = jolt_lsp::Target { path, range };
        self.navigate_to_place(&target, focus, window, cx);
        let Some(editor) = self.cached_editor(&target.path) else { return false };
        editor.update(cx, |editor, cx| {
            let rope = editor.document().rope();
            let place = |position| jolt_lsp::to_offset(rope, position);
            if let (Some(start), Some(end)) = (place(range.start), place(range.end))
                && start != end
            {
                editor.select_range(start, end, cx);
            }
        });
        true
    }

    /// `FileDocumentManager.getDocument`: the file's editor, made without a tab when it has none.
    /// `read` is the file's text if the caller has read it: a save then takes a later change on
    /// disk for the conflict it is.
    pub(crate) fn document_editor(
        &mut self,
        path: &Path,
        read: Option<Arc<Document>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Editor>> {
        if let Some(editor) = self.cached_editor(path) {
            return Some(editor);
        }
        if self.entry(path).is_some() {
            return None;
        }
        let opened = read.map_or_else(|| jolt_editor::document::open(path), Opened::Text);
        let content = Self::build_content(opened, window, cx);
        let TabContent::Editor(editor) = &content else { return None };
        let editor = editor.clone();
        editor.update(cx, |editor, _| editor.set_unseen());
        let mut tab = EditorTab::new(path.to_path_buf(), 0, false, content);
        tab.attach(&self.read_only_handler(cx.weak_entity()), cx);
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
        let path = request.local_path().map(Path::to_path_buf);
        let cached = path.as_ref().and_then(|path| self.cached_editor(path));
        let text = cached.as_ref().map(|editor| editor.read(cx).text());
        let task = cx.background_spawn({
            let path = path.clone().filter(|_| text.is_none());
            let request = request.clone();
            async move {
                let read = path.and_then(|path| match jolt_editor::document::open(&path) {
                    Opened::Text(document) => Some(document),
                    _ => None,
                });
                let text = text.or_else(|| read.as_ref().map(|document| document.contents().to_string()));
                let repository = jolt_git::Repository::discover(&request.root).ok_or_else(|| "Not a Git repository".to_owned())?;
                let staged = match request.staged_path() {
                    Some(path) => Staged::read(&repository, path)?,
                    None => None,
                };
                let texts = request.load(&repository, |revision| match revision {
                    Revision::Local => text.clone(),
                    Revision::Staged => staged.as_ref().map(|staged| crate::encodings::text_of_revision(&staged.bytes, &staged.path)),
                    Revision::Commit(_) => None,
                })?;
                Ok::<_, String>((texts, read, staged))
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (texts, read, staged) = task.await?;
            let made = super::floating::update_here(&this, cx, |this, window, cx| {
                let staged = staged.and_then(|staged| this.staged_editor(staged, window, cx));
                let made = path.zip(read).and_then(|(path, read)| {
                    let had_document = this.entry(&path).is_some();
                    let editor = this.document_editor(&path, Some(read), window, cx);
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
            let content = |side: &Option<(Revision, PathBuf)>, text: Option<(String, Option<FileFormat>)>| {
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
        let in_tabs: std::collections::HashSet<PathBuf> = self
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
        path: &Path,
        before: Arc<Document>,
        preview: &Entity<Editor>,
        change: DocumentChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self.document_editor(path, Some(before), window, cx)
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
        path: PathBuf,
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
        // `EditorWindow.addComposite`: the place after the selected one's as they show.
        let place = active.and_then(|active| self.members(side, cx).iter().position(|&member| member == active));
        let active = place.and_then(|place| self.unsorted_members(side).nth(place)).or(active).filter(|_| !TabOptions::get(cx).open_at_end);
        let index = EditorTab::open(&mut self.tabs, side, active, path, preview, |path| match kept.as_ref().map(|kept| &kept.content) {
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
                None => Self::load(path, window, cx),
            },
        });
        self.tabs[index].revision = revision;
        if let Some(kept) = kept {
            self.tabs[index].file = kept.file;
            self.tabs[index].stamp = kept.stamp;
        }
        let access = self.read_only_handler(cx.weak_entity());
        self.tabs[index].attach(&access, cx);
        if let TabContent::Editor(editor) = &self.tabs[index].content {
            let (path, editor) = (self.tabs[index].path.clone(), editor.clone());
            self.recall_commands(&Stored::Disk(path.clone()), &editor, cx);
        }
        if !is_open {
            self.restore_view(index, cx);
        }
        let path = self.tabs[index].path.clone();
        self.show_bookmarks(&path, cx);
        index
    }

    /// The file's document changed in memory: Find in Files' usages and preview follow it.
    pub(super) fn notify_find(&mut self, path: &Path, editor: &Entity<Editor>, change: &DocumentChange, cx: &mut Context<Self>) {
        cx.emit(super::EditorAreaEvent::DocumentChanged(path.to_path_buf(), editor.clone(), change.clone()));
        if let Some((popup, _)) = &self.find_files {
            let (popup, path, editor, change) = (popup.clone(), path.to_path_buf(), editor.clone(), change.clone());
            cx.defer(move |cx| popup.update(cx, |popup, cx| popup.document_changed(&path, &editor, &change, cx)));
        }
    }

    /// The file's document is read again from disk: so is Find in Files' copy of it.
    pub(super) fn reload_find(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some((popup, _)) = &self.find_files {
            let (popup, path) = (popup.clone(), path.to_path_buf());
            cx.defer(move |cx| popup.update(cx, |popup, cx| popup.document_reloaded(&path, cx)));
        }
    }

    /// Writes the file's text made anew from the text so far, none for a missing file, through its
    /// document if it has one, saved at once. The second value of `text` is handed back.
    pub(crate) fn rewrite(
        &mut self,
        path: &Path,
        text: impl FnOnce(Option<&str>) -> (String, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::io::Result<bool> {
        if let Some(editor) = self.cached_editor(path) {
            let doc = editor.read(cx).document().clone();
            let before = doc.contents();
            let (text, flag) = text(Some(&before));
            // Added text leaves the caret where it is.
            let (start, text) = text.strip_prefix(&*before).map_or((0, &*text), |added| (doc.len_chars(), added));
            editor.update(cx, |editor, cx| editor.replace_text(start, doc.len_chars(), text, cx));
            // Once the document has told of its change.
            let path = path.to_owned();
            cx.defer_in(window, move |this, window, cx| _ = this.save_document(&path, window, cx));
            return Ok(flag);
        }
        let before = path.is_file().then(|| std::fs::read_to_string(path)).transpose()?;
        let (text, flag) = text(before.as_deref());
        std::fs::write(path, text)?;
        Ok(flag)
    }

    /// `showLine`: opens the file with its line of `source` selected.
    pub(crate) fn show_exclusion(&mut self, file: &Path, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate_to(file.to_owned(), 0, true, window, cx);
        let Some(editor) = self.cached_editor(file) else { return };
        editor.update(cx, |editor, cx| {
            let text = editor.document().contents();
            if let Some(at) = crate::analysis_ignore::line_offset(&text, source) {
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
                this.replace_writable(&changes, window, cx);
            }
        };
        self.read_only_handler(cx.weak_entity()).ensure_writable(paths, self, replace, window, cx);
    }

    fn replace_writable(&mut self, changes: &[crate::find_files::FileChange], window: &mut Window, cx: &mut Context<Self>) {
        let mut edits = Vec::new();
        for change in changes {
            let Some(editor) = self.document_editor(&change.path, None, window, cx) else { continue };
            // Another text than the one the usages were found in has none of them there.
            if crate::find_files::stamp(editor.read(cx).document()) == change.stamp {
                edits.push((change.path.clone(), editor, vec![(change.start..change.end, change.text.clone())]));
            }
        }
        let name = jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", "find.replace.command", &[], cx);
        self.run_command(&name.unwrap_or_default(), true, Vec::new(), edits, None, cx);
    }
}
