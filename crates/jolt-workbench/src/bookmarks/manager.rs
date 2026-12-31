// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/bookmarks/src/com/intellij/ide/bookmark/BookmarksManagerImpl.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/GutterLineBookmarkRenderer.kt (getTooltipText)
// - platform/bookmarks/src/com/intellij/ide/bookmark/providers/LineBookmarkProvider.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/BookmarksViewState.kt

//! A project's bookmarks: stored with it, and following the texts of its files.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{App, AppContext as _, Context, EventEmitter, Task};
use jolt_editor::{Document, DocumentChange, GutterBookmark};
use jolt_settings::ProjectProperties;
use jolt_ui::popup_menu::ActionShortcuts;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::following::{OnDisk, read_lines, validated, wanted_texts};
use super::model::{Bookmark, Bookmarks, GroupId};
use crate::editor_area::{Kinds, disk};
use crate::main_menu::message;

pub(crate) const BUNDLE: &str = "messages.BookmarkBundle";
/// The names the components store their state under.
const MANAGER: &str = "BookmarksManager";
const VIEW: &str = "BookmarksViewState";
/// `LineBookmarkProvider`'s delays before it looks at the files, and at the lines that were edited.
const VALIDATION_DELAY: Duration = Duration::from_millis(100);
const EDIT_DELAY: Duration = Duration::from_millis(2000);

pub(crate) struct BookmarksManager {
    root: MachinePathBuf,
    model: Bookmarks,
    /// The texts of the open files with bookmarks, after the changes heard of.
    texts: HashMap<MachinePathBuf, Document>,
    /// What waits for an edit's end, by the file edited.
    edited: HashMap<MachinePathBuf, Task<()>>,
    validation: Option<Task<()>>,
    /// Files whose whole text was set anew, which their editors are yet to tell.
    replaced: HashSet<MachinePathBuf>,
}

pub(crate) enum BookmarksEvent {
    /// A list or a bookmark was added, for the tool window to select (`BookmarksListener.groupAdded`, `bookmarkAdded`).
    Added(GroupId, Option<Bookmark>),
}

impl EventEmitter<BookmarksEvent> for BookmarksManager {}

/// `UUID.randomUUID`, for telling a bookmark's memorial.
fn new_key() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    format!("{:x}-{:x}-{:x}", now.as_nanos(), std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed))
}

impl BookmarksManager {
    /// The bookmarks of the project at `root`: those stored, or the lines `older` that earlier versions of Jolt kept.
    pub fn new(root: MachinePathBuf, older: Vec<(MachinePathBuf, usize)>, cx: &mut Context<Self>) -> Self {
        let project = root.file_name().unwrap_or(root.as_os_str()).to_string_lossy().into_owned();
        let mut model = Bookmarks::new(project);
        if let Some(view) = ProjectProperties::get(&root, VIEW).and_then(|view| serde_json::from_value(view).ok()) {
            model.view = view;
        }
        let stored = ProjectProperties::get_own(&root, MANAGER);
        let is_older = stored.is_none() && !older.is_empty();
        match stored {
            Some(state) => model.load(&state),
            None => model.load_older(older),
        }
        let mut this = Self { root, model, texts: HashMap::new(), edited: HashMap::new(), validation: None, replaced: HashSet::new() };
        if is_older {
            this.save();
        }
        this.validate(true, cx);
        this
    }

    pub fn bookmarks(&self) -> &Bookmarks {
        &self.model
    }

    fn save(&self) {
        ProjectProperties::set_own(&self.root, MANAGER, self.model.state());
    }

    /// Runs a change of the bookmarks, stores them and tells of it.
    pub fn change<R>(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Bookmarks) -> R) -> R {
        let before = self.model.changes;
        let result = change(&mut self.model);
        if self.model.changes != before {
            self.save();
            cx.notify();
        }
        if let Some((group, bookmark)) = self.model.added.take() {
            cx.emit(BookmarksEvent::Added(group, bookmark));
        }
        result
    }

    /// Changes how the tool window shows them.
    pub fn change_view(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut super::ViewState)) {
        let before = self.model.view.clone();
        change(&mut self.model.view);
        if self.model.view != before {
            ProjectProperties::set(&self.root, VIEW, serde_json::to_value(&self.model.view).unwrap_or_default());
            cx.notify();
        }
    }

    /// Follows the text of a file that is open, if it has bookmarks.
    pub fn follow(&mut self, path: &MachinePath, document: &Document, cx: &mut Context<Self>) {
        if !(self.model.has_lines_in(path) || self.model.has_invalid_in(path)) {
            self.texts.remove(path);
            return;
        }
        let text = self.texts.entry(path.to_owned()).or_insert_with(|| Document::from_text(&document.contents()));
        if self.model.follow(path, text) {
            cx.notify();
        }
    }

    /// Only these files are open.
    pub fn open_files(&mut self, open: &[MachinePathBuf]) {
        for path in self.texts.extract_if(|path, _| !open.contains(path)).map(|(path, _)| path) {
            self.edited.remove(&path);
            self.model.unfollow(&path);
        }
    }

    /// Runs a change that needs the text of an open file.
    fn change_with(&mut self, path: &MachinePath, cx: &mut Context<Self>, change: impl FnOnce(&mut Bookmarks, &mut Document)) {
        if let Some(mut text) = self.texts.remove(path) {
            self.change(cx, |model| change(model, &mut text));
            self.texts.insert(path.to_owned(), text);
        }
    }

    /// The text of an open file changed.
    pub fn text_changed(&mut self, path: &MachinePath, change: &DocumentChange, cx: &mut Context<Self>) {
        if self.replaced.remove(path) || self.texts.get(path).is_none_or(|text| change.range.end > text.len_chars()) {
            return;
        }
        self.change_with(path, cx, |model, text| {
            text.replace(change.range.start, change.range.end, &change.text);
            model.text_changed(path, change, text);
        });
        let file = path.to_owned();
        let edited = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(EDIT_DELAY).await;
            this.update(cx, |this, cx| {
                this.edited.remove(&file);
                this.change_with(&file, cx, |model, text| model.text_edited(&file, text, new_key));
            })
            .ok();
        });
        self.edited.insert(path.to_owned(), edited);
        if self.model.has_invalid_in(path) {
            self.validate(false, cx);
        }
    }

    /// The file is about to be saved: what follows its edits doesn't wait (`beforeDocumentSaving`).
    pub fn saving(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        if self.edited.remove(path).is_some() {
            self.change_with(path, cx, |model, text| model.text_edited(path, text, new_key));
        }
    }

    /// The text of an open file is about to be replaced by what is on the disk, which its editor tells as a change afterwards.
    pub fn reloading(&mut self, path: &MachinePath, new: &Document, cx: &mut Context<Self>) {
        if self.text_replaced(path, new, cx) {
            self.replaced.insert(path.to_owned());
        }
    }

    /// An open file has another text. Whether it differs.
    pub fn text_replaced(&mut self, path: &MachinePath, new: &Document, cx: &mut Context<Self>) -> bool {
        let new = new.contents();
        if self.texts.get(path).is_none_or(|text| text.contents() == new) {
            return false;
        }
        self.edited.remove(path);
        self.change_with(path, cx, |model, text| {
            let old = std::mem::replace(text, Document::from_text(&new));
            model.text_replaced(path, &old.contents(), text);
        });
        true
    }

    /// Files changed on the disk: whether the bookmarks look after them.
    pub fn files_changed(&mut self, concerned: impl Fn(&MachinePath) -> bool, cx: &mut Context<Self>) {
        if self.model.bookmarks().any(|bookmark| concerned(bookmark.path())) {
            self.validate(false, cx);
        }
    }

    pub fn renamed(&mut self, old: &MachinePath, new: &MachinePath, cx: &mut Context<Self>) {
        self.change(cx, |model| model.renamed(old, new));
    }

    /// `validateAndUpdate`: looks after a moment whether the bookmarks' files and lines are there.
    fn validate(&mut self, just_loaded: bool, cx: &mut Context<Self>) {
        self.validation = Some(cx.spawn(async move |this, cx| {
            if !just_loaded {
                cx.background_executor().timer(VALIDATION_DELAY).await;
            }
            let state = this.update(cx, |this, _| {
                let texts = this.texts.iter().map(|(path, text)| (path.clone(), Arc::new(text.clone())));
                (this.model.bookmarks().cloned().collect::<Vec<_>>(), texts.collect::<HashMap<_, _>>())
            });
            let Ok((bookmarks, texts)) = state else { return };
            let paths = bookmarks.iter().map(|bookmark| bookmark.path().to_owned()).collect();
            let wanted = wanted_texts(&bookmarks, just_loaded, |path| texts.contains_key(path));
            let Ok((kinds, read)) = this.update(cx, |this, cx| (Kinds::read(&this.root, paths, cx), disk::texts(&this.root, wanted, cx)))
            else {
                return;
            };
            let on_disk = OnDisk { kinds: kinds.await, texts: read.await };
            let updates = cx.background_spawn(async move { validated(bookmarks, &texts, &on_disk, just_loaded) }).await;
            let unread = this.update(cx, |this, cx| {
                this.change(cx, |model| {
                    model.update(updates);
                    model.without_text()
                })
            });
            let Ok(unread) = unread else { return };
            if !unread.is_empty() {
                let files: HashSet<_> = unread.iter().map(|(path, _)| path.clone()).collect();
                let read = this.update(cx, |this, cx| disk::texts(&this.root, files.into_iter().collect(), cx));
                let Ok(read) = read else { return };
                let read = read.await;
                let texts = cx.background_spawn(async move { read_lines(unread, &read) }).await;
                this.update(cx, |this, cx| this.change(cx, |model| model.set_texts(texts))).ok();
            }
        }));
    }

    /// What the gutter shows for the file's lines.
    pub fn in_gutter(&self, path: &MachinePath, cx: &App) -> Vec<GutterBookmark> {
        let lines = self.model.bookmarks().filter(|bookmark| bookmark.is_line() && bookmark.path() == path);
        let shown = lines.filter_map(|bookmark| {
            let sign = self.model.kind(bookmark).unwrap_or_default().mnemonic();
            Some(GutterBookmark { line: bookmark.as_line()?.line, sign, tooltip: self.tooltip(bookmark, sign, cx).into() })
        });
        shown.collect()
    }

    /// `GutterLineBookmarkRenderer.getTooltipText`.
    fn tooltip(&self, bookmark: &Bookmark, sign: Option<char>, cx: &App) -> String {
        let mut text = message(BUNDLE, "bookmark.text", &[], cx);
        if let Some(sign) = sign {
            text.extend([' ', sign]);
        }
        let mut descriptions = self.model.groups_of(bookmark).into_iter().filter_map(|group| self.model.description(group, bookmark));
        if let (Some(description), None) = (descriptions.next().filter(|text| !text.is_empty()), descriptions.next()) {
            text += &format!(": {description}");
        }
        let shortcut = |id: &str| ActionShortcuts::text(id, cx);
        let of_sign = sign.and_then(|sign| {
            Some(match (shortcut(&format!("ToggleBookmark{sign}")), shortcut(&format!("GotoBookmark{sign}"))) {
                (Some(toggle), Some(jump)) => message(BUNDLE, "bookmark.shortcut.to.toggle.and.jump", &[&toggle, &jump], cx),
                (Some(toggle), None) => message(BUNDLE, "bookmark.shortcut.to.toggle", &[&toggle], cx),
                (None, Some(jump)) => message(BUNDLE, "bookmark.shortcut.to.jump", &[&jump], cx),
                (None, None) => return None,
            })
        });
        let to_toggle = || shortcut("ToggleBookmark").map(|toggle| message(BUNDLE, "bookmark.shortcut.to.toggle", &[&toggle], cx));
        if let Some(shortcut) = of_sign.or_else(to_toggle) {
            text += &format!(" ({shortcut})");
        }
        text
    }
}
