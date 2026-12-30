//! Tabs of files whose text hasn't come from the project's worker, and what waits for it.

use std::cell::RefCell;
use std::collections::HashSet;

use jolt_ui::loading_decorator::{DEFAULT_DELAY, LoadingDecorator, LoadingPlace};
use serde_json::Value as Json;

use super::disk::{self, Read};
use super::files::Stored;
use super::*;

/// The content of a tab until its file is read. It shows after a moment that it loads.
#[derive(Clone)]
pub(super) struct Loading {
    pub shown: Entity<LoadingDecorator>,
    /// How the file was looked at before, which its editor is to show.
    pub view: RefCell<Json>,
}

type WithEditor = Box<dyn FnOnce(&mut EditorArea, Option<Entity<Editor>>, &mut Window, &mut Context<EditorArea>)>;

/// What is to happen once files are read.
#[derive(Default)]
pub(super) struct AfterLoading {
    then: Vec<(PathBuf, WithEditor)>,
    /// The files that have changed since they were asked for.
    pub changed: HashSet<PathBuf>,
}

impl EditorTab {
    pub(super) fn is_loading(&self) -> bool {
        matches!(self.content, TabContent::Loading(_))
    }
}

impl EditorArea {
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// A tab's content until its file is read.
    pub(super) fn loading_content(cx: &mut Context<Self>) -> TabContent {
        let shown = cx.new(|cx| {
            let mut shown = LoadingDecorator::new(LoadingPlace::Middle, cx).delay(DEFAULT_DELAY);
            shown.start(cx);
            shown
        });
        TabContent::Loading(Loading { shown, view: RefCell::default() })
    }

    /// Why there is no text if there is no answer.
    pub(super) fn opened_or_not(read: Option<Read>) -> Read {
        let error = "No answer from the project's worker".to_owned();
        read.unwrap_or(Read { opened: Opened::Error(error), stamp: None, hash: None, is_missing: false })
    }

    /// The tab of a file that was loading gets its content, and all goes on that waited for it.
    pub(super) fn loaded(&mut self, path: &Path, read: Read, window: &mut Window, cx: &mut Context<Self>) {
        let then: Vec<_> = self.loading.then.extract_if(.., |(waiting, _)| waiting == path).collect();
        let has_changed = self.loading.changed.remove(path);
        let Some(index) = self.tabs.iter().position(|tab| tab.path == path && tab.is_loading()) else { return };
        let access = self.read_only_handler(cx.weak_entity());
        let content = Self::build_content(read.opened, window, cx);
        let tab = &mut self.tabs[index];
        tab.stamp = read.stamp;
        let before = std::mem::replace(&mut tab.content, content);
        tab.attach(read.hash, &access, cx);
        self.recall(index, cx);
        let tab = &mut self.tabs[index];
        workspace::take_view(&before, &tab.content, cx);
        for (side, before) in std::mem::take(&mut tab.mirrors) {
            tab.mirror(side, window, cx);
            if let Some(mirror) = tab.mirrors.get(&side) {
                workspace::take_view(&before, mirror, cx);
            }
        }
        self.show_bookmarks(path, cx);
        cx.emit(EditorAreaEvent::Reloaded(path.to_owned()));
        if self.active == Some(index) {
            match self.focus_handle.is_focused(window) {
                true => self.activate(index, window, cx),
                false => {
                    self.select_group(index);
                    self.track_line_status(path, cx);
                }
            }
        }
        let editor = self.cached_editor(path);
        then.into_iter().for_each(|(_, then)| then(self, editor.clone(), window, cx));
        if has_changed {
            self.reload(&[path.to_owned()], window, cx);
        }
        cx.notify();
    }

    /// A new editor of a file gets what its file had before: its commands to undo, and how it was looked at.
    pub(super) fn recall(&mut self, index: usize, cx: &mut Context<Self>) {
        if let TabContent::Editor(editor) = &self.tabs[index].content {
            let (path, editor) = (self.tabs[index].path.clone(), editor.clone());
            self.recall_commands(&Stored::Disk(path), &editor, cx);
        }
        self.restore_view(index, cx);
    }

    /// Goes on with a file's editor ([`Self::document_editor`]), once its text is there. None if it can't have one.
    pub(crate) fn with_document(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Option<Entity<Editor>>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        match self.entry(path) {
            Some(tab) if tab.is_loading() => return self.loading.then.push((path.to_owned(), Box::new(then))),
            Some(_) => {
                let editor = self.cached_editor(path);
                return then(self, editor, window, cx);
            }
            None => {}
        }
        let read = disk::read(&self.root, path, cx);
        let path = path.to_owned();
        self.go_on(read, window, cx, move |this, read, window, cx| {
            let editor = this.document_editor(&path, Self::opened_or_not(read), window, cx);
            then(this, editor, window, cx);
        });
    }

    /// The same for several files, one after the other.
    pub(super) fn with_documents(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<Option<Entity<Editor>>>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.add_documents(paths.into_iter(), Vec::new(), window, cx, Box::new(then));
    }

    #[allow(clippy::type_complexity)]
    fn add_documents(
        &mut self,
        mut paths: std::vec::IntoIter<PathBuf>,
        mut editors: Vec<Option<Entity<Editor>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: Box<dyn FnOnce(&mut Self, Vec<Option<Entity<Editor>>>, &mut Window, &mut Context<Self>)>,
    ) {
        // Without a call into the next one for each that is there already.
        while let Some(path) = paths.next() {
            if self.entry(&path).is_none_or(EditorTab::is_loading) {
                return self.with_document(&path, window, cx, move |this, editor, window, cx| {
                    editors.push(editor);
                    this.add_documents(paths, editors, window, cx, then);
                });
            }
            editors.push(self.cached_editor(&path));
        }
        then(self, editors, window, cx);
    }

    /// The file's editor for the commands on files, which wait for the worker.
    pub(super) fn document_here(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<Editor>> {
        if self.entry(path).is_none_or(EditorTab::is_loading) {
            let read = disk::read(&self.root, path, cx);
            let read = cx.foreground_executor().block_on(read);
            return self.document_editor(path, Self::opened_or_not(read), window, cx);
        }
        self.cached_editor(path)
    }
}
