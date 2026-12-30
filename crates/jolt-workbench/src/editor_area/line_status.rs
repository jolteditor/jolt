// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/LineStatusTrackerManager.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/LineStatusTracker.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/LineStatusActionBase.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/RollbackLineStatusAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/ShowDiffLineStatusAction.java
// - plugins/git4idea/backend/src/index/GitStageLineStatusTracker.kt (when it saves)
// - plugins/git4idea/backend/src/index/GitStageLineStatusTrackerProvider.kt (loadContent)

//! The editors' VCS markers (`LineStatusTrackerManager`): each open file's text against its
//! content in `HEAD`, recomputed off the UI thread as the document changes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity};
use jolt_editor::Editor;
use jolt_editor::line_status::{LineStatusRange, MarkedRange, StagedChanges};

use super::files::Stored;
use super::{EditorArea, TabContent};
use crate::git::Repository;
use crate::workers;

/// The base content each tracked file is compared with (none for a file the VCS doesn't track),
/// and the latest computation per file, so a slower earlier one can't win.
#[derive(Default)]
pub(super) struct LineStatusBases {
    bases: HashMap<PathBuf, Option<Arc<String>>>,
    generations: HashMap<PathBuf, u64>,
    /// With the staging area, each file's text in the index, none for a file that isn't there.
    staged: HashMap<PathBuf, Option<Arc<String>>>,
    unchanged: HashMap<PathBuf, Unchanged>,
}

impl LineStatusBases {
    /// What a file's changes are against.
    pub fn base(&self, path: &Path) -> Option<Arc<String>> {
        self.bases.get(path).cloned().flatten()
    }

    /// What the index has of a file.
    pub fn staged_content(&self, path: &Path) -> Option<Arc<String>> {
        self.staged.get(path).cloned().flatten()
    }
}

/// With the staging area, whether the staged text is the last commit's and whether the file's text is the staged one
/// (`GitStageLineStatusTracker.isTrackerEmpty`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Unchanged {
    staged: bool,
    unstaged: bool,
}

impl Unchanged {
    /// What is saved when it was `before` (`MyDocumentTrackerHandler.afterBulkRangeChange`).
    fn to_save(self, before: Option<Self>) -> ToSave {
        // `wasEmpty` before the contents are there.
        let before = before.unwrap_or(Self { staged: true, unstaged: true });
        ToSave { file: self.unstaged && !before.unstaged, staged: self != before }
    }
}

/// The documents to save because they have no changes left, or their first ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ToSave {
    file: bool,
    staged: bool,
}

/// What a file's text is compared with, as far as it is known already.
struct Bases {
    repository: Option<Repository>,
    file: PathBuf,
    base: Option<Option<Arc<String>>>,
    /// With the staging area, what the index has of the file.
    staged: Option<Option<Option<Arc<String>>>>,
    /// The staged document's text, which may not be in the index yet.
    staged_document: Option<String>,
}

/// A file's bases and its changes against them.
struct Compared {
    base: Option<Arc<String>>,
    staged: Option<Arc<String>>,
    ranges: Option<Vec<MarkedRange>>,
    unchanged: Option<Unchanged>,
}

impl Bases {
    /// Reads what isn't known yet.
    async fn read(mut self) -> Self {
        if self.base.is_none() {
            self.base = Some(load_base(self.repository.as_ref(), &self.file).await);
        }
        if let Some(staged @ None) = &mut self.staged {
            *staged = Some(load_staged(self.repository.as_ref(), &self.file).await);
        }
        self
    }

    fn compare(self, text: &str) -> Compared {
        let base = self.base.flatten();
        let Some(staged) = self.staged else {
            let ranges = base.as_ref().map(|base| jolt_editor::line_status::compute_marked(base, text));
            return Compared { base, staged: None, ranges, unchanged: None };
        };
        // `GitStageLineStatusTrackerProvider`: a file that isn't in the index has no markers, and one that isn't in the last commit is
        // compared with nothing.
        let Some(staged) = staged.flatten() else {
            return Compared { base: None, staged: None, ranges: None, unchanged: None };
        };
        let base = base.unwrap_or_default();
        let changes = StagedChanges::compute(&base, self.staged_document.as_ref().unwrap_or(&staged), text);
        let unchanged = Unchanged { staged: !changes.has_staged(), unstaged: !changes.has_unstaged() };
        Compared { base: Some(base), staged: Some(staged), ranges: Some(changes.ranges()), unchanged: Some(unchanged) }
    }
}

impl EditorArea {
    /// The editors showing `path`, its tab's and its mirrors'.
    pub(crate) fn editors_of(&self, path: &Path) -> Vec<Entity<Editor>> {
        self.tabs
            .iter()
            .filter(|tab| tab.path == path)
            .flat_map(|tab| std::iter::once(&tab.content).chain(tab.mirrors.values()))
            .filter_map(|content| match content {
                TabContent::Editor(editor) => Some(editor.clone()),
                _ => None,
            })
            .collect()
    }

    /// Tracks a file shown in an editor (`LineStatusTrackerManager.onEditorCreated`): its editors,
    /// new ones included, get the markers, the base read once.
    pub(super) fn track_line_status(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.refresh_line_status(path, cx);
        self.show_bookmarks(path, cx);
    }

    /// Reads a file's bases again, whose encoding is the file's (`LineStatusTrackerManager`: `VirtualFile.PROP_ENCODING`).
    pub(super) fn reload_line_status_base(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.line_status.bases.remove(path);
        self.line_status.staged.remove(path);
        self.refresh_line_status(path, cx);
    }

    /// A file's base is known to be this text now.
    pub(super) fn set_line_status_base(&mut self, path: &Path, base: Arc<String>, cx: &mut Context<Self>) {
        self.line_status.bases.insert(path.to_path_buf(), Some(base));
        self.refresh_line_status(path, cx);
    }

    /// Recomputes a file's markers against its base, reading the base first if it has none yet. Then the document is saved if it has
    /// no changes any more.
    pub(super) fn refresh_line_status(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some((bases, text, generation)) = self.to_compare(path, cx) else { return };
        let task = cx.background_spawn({
            let text = text.clone();
            async move { bases.read().await.compare(&text.to_string()) }
        });
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let compared = task.await;
            this.update(cx, |this, cx| {
                if this.line_status.generations.get(&path) == Some(&generation) {
                    this.compared(path, text, compared, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The same at once, when something has to know the markers.
    pub(super) fn refresh_line_status_now(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some((bases, text, _)) = self.to_compare(path, cx) else { return };
        match workers::in_time(Box::pin(bases.read()), cx) {
            Ok(bases) => self.compared(path.to_path_buf(), text.clone(), bases.compare(&text.to_string()), cx),
            // They are known later.
            Err(_) => self.refresh_line_status(path, cx),
        }
    }

    /// What a file's text is to be compared with, that text, and the comparison's number.
    fn to_compare(&mut self, path: &Path, cx: &mut Context<Self>) -> Option<(Bases, ropey::Rope, u64)> {
        // A file changed without an editor (Replace in Files) has no tracker.
        if self.documents.iter().any(|document| document.path == path && !document.compared) {
            return None;
        }
        let text = self.cached_editor(path)?.read(cx).document().rope().clone();
        let generation = self.line_status.generations.entry(path.to_path_buf()).and_modify(|number| *number += 1).or_default();
        let generation = *generation;
        let has_staging_area = crate::VcsSettings::get(cx).staging_area;
        let bases = Bases {
            repository: Repository::discover(path, cx),
            file: path.to_path_buf(),
            base: self.line_status.bases.get(path).cloned(),
            staged: has_staging_area.then(|| self.line_status.staged.get(path).cloned()),
            staged_document: self.staged_text(path, cx),
        };
        Some((bases, text, generation))
    }

    /// Takes the comparison of a file's `text`.
    fn compared(&mut self, path: PathBuf, text: ropey::Rope, compared: Compared, cx: &mut Context<Self>) {
        let Compared { base, staged, ranges, unchanged } = compared;
        let has_staging_area = crate::VcsSettings::get(cx).staging_area;
        // `ChangelistsLocalStatusTrackerProvider.isTrackedFile`: not with a conflict.
        let is_conflicted = crate::file_statuses::FileStatuses::of(&path, cx) == Some(jolt_git::FileStatus::Conflict.into());
        let partial = base.as_ref().zip(ranges.as_ref()).filter(|_| !has_staging_area && !is_conflicted);
        self.partial_changes.update(cx, |changes, cx| match partial {
            Some((base, ranges)) => changes.compared_as(&path, base, text, ranges.iter().map(|marked| marked.range), cx),
            None => changes.remove(&path, cx),
        });
        self.line_status.bases.insert(path.clone(), base);
        self.line_status.staged.insert(path.clone(), staged);
        let to_save = if has_staging_area {
            unchanged.map(|now| now.to_save(self.line_status.unchanged.insert(path.clone(), now)))
        } else {
            // `LocalLineStatusTrackerImpl.LocalDocumentTrackerHandler`.
            ranges.as_ref().map(|ranges| ToSave { file: ranges.is_empty(), staged: false })
        };
        let mut editors = self.editors_of(&path);
        // A comparison's document without a tab, whose changes the annotations of its side leave out.
        editors.extend(self.cached_editor(&path).filter(|cached| !editors.contains(cached)));
        for editor in editors {
            editor.update(cx, |editor, cx| editor.set_line_status(ranges.clone(), cx));
        }
        if let Some(to_save) = to_save {
            self.save_when_unchanged(path, to_save, cx);
        }
    }

    /// `saveDocumentWhenUnchanged`.
    fn save_when_unchanged(&mut self, path: PathBuf, to_save: ToSave, cx: &mut Context<Self>) {
        let is_unsaved = to_save.file && self.entry(&path).is_some_and(super::EditorTab::dirty);
        let is_staged_unsaved = to_save.staged && self.unsaved_staged_paths().contains(&path);
        if !(is_unsaved || is_staged_unsaved) || !jolt_settings::GeneralOptions::get(cx).save_on_deactivation {
            return;
        }
        let this = cx.entity();
        cx.defer(move |cx| {
            let save = |window: &mut gpui::Window, cx: &mut gpui::App| {
                this.update(cx, |this, cx| {
                    let file = is_unsaved.then(|| Stored::Disk(path.clone()));
                    let staged = is_staged_unsaved.then(|| Stored::Index(path.clone()));
                    this.save_or_tell(file.into_iter().chain(staged).collect(), window, cx, |_, _, _, _| {});
                });
            };
            cx.with_window(this.entity_id(), save);
        });
    }

    /// `RollbackLineStatusAction` and `ShowDiffLineStatusAction` on the changes in the selected lines: undoes them all, or
    /// compares the lines from the first to the last.
    pub(super) fn act_on_selected_changes(&mut self, id: &str, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some((path, editor)) = self.active_editor() else { return cx.propagate() };
        // Disabled, it leaves its shortcut to the other actions that have it.
        if !editor.read(cx).is_some_change_selected(cx) {
            return cx.propagate();
        }
        let changes = editor.read(cx).selected_changes(cx);
        if id == "Vcs.RollbackChangedLines" {
            return self.roll_back_changes(&editor, &path, changes, window, cx);
        }
        let (Some(first), Some(last), Some(base)) = (changes.first(), changes.last(), self.line_status.base(&path)) else { return };
        let range = LineStatusRange { line2: last.line2, vcs_line2: last.vcs_line2, ..*first };
        self.show_range_diff(&path, &base, &editor, range, window, cx);
    }

    /// `LineStatusMarkerPopupActions.showDiff`: the range's lines in a comparison of their own.
    pub(crate) fn show_range_diff(
        &mut self,
        path: &Path,
        base: &str,
        editor: &Entity<Editor>,
        range: LineStatusRange,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| crate::clipboard_diff::ClipboardDiff::range(path, base, editor, range, window, cx));
        self.show_diff(view, [None, Some(path)], window, cx);
    }

    /// Shows a marker's popup (`LineStatusMarkerPopupService.showPopupAt`) at `anchor` in the
    /// window, as wide as given, or under the range's last line: a hint inside the window
    /// (`LightweightHint` with `setForceLightweightPopup`), replacing any other.
    pub(crate) fn show_line_status_popup(
        &mut self,
        editor: &Entity<Editor>,
        path: &Path,
        range: jolt_editor::line_status::LineStatusRange,
        anchor: Option<gpui::Point<gpui::Pixels>>,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.close_line_status_popup(cx);
        let Some(base) = self.line_status.base(path) else { return };
        let origin = anchor.unwrap_or_else(|| editor.read(cx).line_status_anchor(cx));
        let theirs = editor.read(cx).document().clone();
        let ranges = editor.read(cx).line_status(cx);
        let owner = cx.weak_entity();
        // With changelists (`ChangelistsLocalLineStatusTracker`), not the staging area's tracker,
        // the popup has the changelists group and the commit field.
        let changelists = !crate::VcsSettings::get(cx).staging_area;
        let staged = editor.read(cx).staged_lines(&range).zip(self.staged_base(path, cx));
        let staging = staged.map(|(lines, text)| crate::line_status_popup::Staging { lines, text });
        let commit = changelists.then_some(&mut self.chunk_commit);
        let popup = cx.new(|cx| {
            crate::line_status_popup::LineStatusPopup::new(
                editor.downgrade(),
                owner,
                (path.to_path_buf(), base),
                (range, ranges),
                (origin, anchor),
                staging,
                commit,
                window,
                cx,
            )
        });
        // `installMasterEditorWordHighlighters`.
        let marks = popup.update(cx, |popup, cx| popup.word_highlighters(&theirs, cx));
        editor.update(cx, |editor, cx| editor.set_highlighters(marks, cx));
        let (fragment, panes) = (popup.read(cx).fragment().cloned(), popup.read(cx).panes());
        let mut menus = Vec::from_iter(fragment.map(|fragment| {
            let (editor, path) = (editor.clone(), path.to_path_buf());
            cx.subscribe_in(&fragment, window, move |area, _, event: &jolt_editor::EditorEvent, window, cx| {
                if let jolt_editor::EditorEvent::ContentPopup { position } = event {
                    area.show_fragment_menu(&editor, &path, (range, anchor), *position, window, cx);
                }
            })
        }));
        menus.extend(panes.into_iter().map(|pane| {
            cx.subscribe_in(&pane, window, |area, pane, event: &jolt_editor::EditorEvent, window, cx| {
                if let jolt_editor::EditorEvent::ContentPopup { position } = event {
                    area.show_pane_menu(pane, *position, window, cx);
                }
            })
        }));
        popup.update(cx, |popup, cx| popup.init_commit(window, cx));
        // `setupEditorListeners`: the popup closes when the editor's text, selection, caret or
        // scroll position changes (which a mouse press in it does too).
        let snapshot = |editor: &Editor| (editor.document().clone(), editor.caret(), editor.selection(), editor.scroll_position());
        let opened = snapshot(editor.read(cx));
        let watch = cx.observe(editor, move |this, editor, cx| {
            let now = snapshot(editor.read(cx));
            if !Arc::ptr_eq(&now.0, &opened.0) || now.1 != opened.1 || now.2 != opened.2 || now.3 != opened.3 {
                this.close_line_status_popup(cx);
            }
        });
        self.line_status_popup =
            Some(crate::line_status_popup::PopupHost { popup, origin, editor: editor.downgrade(), _watch: watch, _menus: menus });
        cx.notify();
    }

    /// `LineStatusMarkerPopupService.closeActivePopup`.
    pub(crate) fn close_line_status_popup(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.line_status_popup.take() {
            host.editor.update(cx, |editor, cx| editor.set_highlighters(Vec::new(), cx)).ok();
            cx.notify();
        }
    }

    /// A shortcut of the popup, pressed in its editor: whether it is one.
    pub(super) fn perform_in_line_status_popup(&mut self, id: &str, window: &mut gpui::Window, cx: &mut Context<Self>) -> bool {
        let Some(host) = &self.line_status_popup else { return false };
        let is_in_editor = |editor: Entity<Editor>| gpui::Focusable::focus_handle(editor.read(cx), cx).contains_focused(window, cx);
        if !host.editor.upgrade().is_some_and(is_in_editor) {
            return false;
        }
        let popup = host.popup.clone();
        let Some(action) = popup.read(cx).action_of_shortcut(id, cx) else { return false };
        // It changes this area.
        window.defer(cx, move |window, cx| popup.update(cx, |popup, cx| popup.perform(action, window, cx)));
        true
    }

    /// Closes it on Escape, its editor taking the focus back.
    pub(crate) fn escape_line_status_popup(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.line_status_popup.as_ref().and_then(|host| host.editor.upgrade()) {
            gpui::Focusable::focus_handle(editor.read(cx), cx).focus(window, cx);
        }
        self.close_line_status_popup(cx);
    }

    /// The menu of the old lines (`createEditorContextMenuActions`).
    fn show_fragment_menu(
        &mut self,
        editor: &Entity<Editor>,
        path: &Path,
        (range, anchor): (jolt_editor::line_status::LineStatusRange, Option<gpui::Point<gpui::Pixels>>),
        position: gpui::Point<gpui::Pixels>,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts, MenuEntry, MenuIcon, MenuItem};
        let mut copy = MenuItem::new("$Copy", ActionTexts::text("$Copy", None, cx).unwrap_or_default());
        copy.shortcut = ActionShortcuts::text("$Copy", cx);
        copy.icon = jolt_icons::action_icon("AllIcons.Actions.Copy").map_or(MenuIcon::None, |path| MenuIcon::Path(path.into()));
        let entries = move || {
            // DiffBundle highlight.words
            let mut words = MenuItem::new("words", "Highlight Words");
            words.icon = if crate::line_status_popup::highlights_words() { MenuIcon::Checked } else { MenuIcon::Unchecked };
            vec![MenuEntry::Item(copy.clone()), MenuEntry::Separator, MenuEntry::Item(words)]
        };
        let (editor, path) = (editor.clone(), path.to_path_buf());
        let chosen = move |area: &mut Self, id: gpui::SharedString, window: &mut gpui::Window, cx: &mut Context<Self>| {
            if id == "words" {
                crate::line_status_popup::toggle_words();
                area.show_line_status_popup(&editor, &path, range, anchor, window, cx);
            } else if let Some(popup) = area.line_status_popup.as_ref().map(|host| host.popup.clone()) {
                popup.update(cx, |popup, cx| popup.copy(window, cx));
            }
        };
        use jolt_ui::popup_menu::ContextMenu;
        ContextMenu::show(self, |area| &mut area.context_menu, entries(), position, chosen, window, cx);
        ContextMenu::keep_for_toggles(self, |area| &mut area.context_menu, move |_, _, _| entries(), window, cx);
    }

    /// The menu of the staged lines and of the last commit's under them, that of any text field
    /// (`IdeActions.GROUP_BASIC_EDITOR_POPUP`).
    fn show_pane_menu(
        &mut self,
        pane: &Entity<Editor>,
        position: gpui::Point<gpui::Pixels>,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        use jolt_ui::popup_menu::{ActionGroups, ContextMenu, MenuItem, present};
        let has_selection = pane.read(cx).has_selection();
        let entries = present(ActionGroups::entries("BasicEditorPopupMenu", cx), &|item: &mut MenuItem| {
            let is_copy = item.id == "$Copy";
            item.set_enabled(is_copy);
            !is_copy || has_selection
        });
        let chosen = |_: &mut Self, id: gpui::SharedString, window: &mut gpui::Window, cx: &mut Context<Self>| {
            window.dispatch_action(Box::new(jolt_ui::PerformAction { id }), cx);
        };
        ContextMenu::show(self, |area| &mut area.context_menu, entries, position, chosen, window, cx);
    }

    /// The VCS state changed (a commit, a checkout, a rollback): every open file's base is read
    /// again (`LineStatusTrackerManager` on `VcsBaseContentProviderListener`).
    pub(crate) fn reload_line_status_bases(&mut self, cx: &mut Context<Self>) {
        self.line_status.bases.clear();
        self.line_status.staged.clear();
        let mut paths = self.document_paths();
        paths.dedup();
        for path in paths {
            self.refresh_line_status(&path, cx);
        }
    }
}

/// What `HEAD` has of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Base {
    NoRepository,
    Untracked,
    /// It is tracked, but `HEAD` doesn't have it.
    New,
    Text(Arc<String>),
}

impl Base {
    pub async fn of(repository: Option<&Repository>, path: &Path) -> Self {
        let Some(repository) = repository else { return Self::NoRepository };
        if !repository.is_tracked(path).await {
            return Self::Untracked;
        }
        match committed(repository, path).await {
            Some(text) => Self::Text(text),
            None => Self::New,
        }
    }

    /// Whether a file's text is the same in `HEAD` (`VcsFacadeImpl.hasChanges`).
    pub fn changes(&self, text: &str) -> FileChanges {
        match self {
            Self::NoRepository => FileChanges::NoRepository,
            Self::Untracked => FileChanges::Untracked,
            Self::Text(base) if jolt_editor::line_status::compute(base, text).is_empty() => FileChanges::None,
            Self::New | Self::Text(_) => FileChanges::Some,
        }
    }

    /// The lines of a file's text that aren't the same in `HEAD`: all of a new file, none of one that isn't tracked
    /// (`VcsFacadeImpl.getChangedRangesInfo`).
    pub fn changed_lines(&self, text: &str) -> Vec<std::ops::Range<usize>> {
        match self {
            Self::NoRepository | Self::Untracked => Vec::new(),
            Self::New => vec![0..usize::MAX],
            Self::Text(base) => {
                let ranges = jolt_editor::line_status::compute(base, text).into_iter();
                ranges.filter(|range| range.line1 < range.line2).map(|range| range.line1..range.line2).collect()
            }
        }
    }

    /// The markers of a file's text, none when it isn't tracked (`LineStatusTrackerManager` for an editor of a file not open in a tab).
    pub fn ranges(&self, text: &str) -> Option<Vec<jolt_editor::line_status::MarkedRange>> {
        let Self::Text(base) = self else { return None };
        Some(jolt_editor::line_status::compute_marked(base, text))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileChanges {
    NoRepository,
    Untracked,
    None,
    Some,
}

async fn committed(repository: &Repository, path: &Path) -> Option<Arc<String>> {
    let bytes = repository.file_content("HEAD", &repository.last_commit_path(path).await).await.ok()?;
    Some(Arc::new(crate::encodings::text_of_revision(repository, &bytes, path).await))
}

/// A file's markers for the search, which doesn't go through the worker yet.
pub(crate) fn line_status_ranges(path: &Path, text: &str) -> Option<Vec<jolt_editor::line_status::MarkedRange>> {
    let repository = jolt_git::Repository::discover(path).filter(|repository| repository.is_tracked(path))?;
    let bytes = repository.file_content("HEAD", &repository.last_commit_path(path)).ok()?;
    let base = crate::encodings::revision_in(&bytes, path, None).rope().to_string();
    Some(jolt_editor::line_status::compute_marked(&base, text))
}

/// The file's content in `HEAD`, or none for a file outside a repository or not tracked
/// (`GitTrackerContentProvider.isTrackedFile`).
pub(super) async fn load_base(repository: Option<&Repository>, path: &Path) -> Option<Arc<String>> {
    let repository = repository?;
    if !repository.is_tracked(path).await {
        return None;
    }
    committed(repository, path).await
}

/// The file's content in the index, or none for a file that isn't there.
async fn load_staged(repository: Option<&Repository>, path: &Path) -> Option<Arc<String>> {
    let staged = super::staged_documents::Staged::read(repository?, path).await.ok()??;
    Some(Arc::new(crate::encodings::text_of_revision(repository?, &staged.bytes, path).await))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_when_the_changes_begin_or_end() {
        let state = |staged, unstaged| Unchanged { staged, unstaged };
        let compared = |base: Option<&str>, staged: Option<&str>, text: &str| {
            let known = |text: Option<&str>| text.map(|text| Arc::new(text.to_owned()));
            let bases = Bases {
                repository: None,
                file: PathBuf::new(),
                base: Some(known(base)),
                staged: Some(Some(known(staged))),
                staged_document: None,
            };
            bases.compare(text)
        };
        assert_eq!(compared(Some("a\nb\n"), Some("a\r\nb\r\n"), "a\nc\n").unchanged, Some(state(true, false)));
        assert_eq!(compared(Some("a\nb\n"), Some("a\nc\n"), "a\nc\n").unchanged, Some(state(false, true)));
        // A new file is all staged, and one that isn't in the index has no markers.
        let new = compared(None, Some("a\n"), "a\n");
        assert_eq!((new.unchanged, new.ranges.unwrap().len()), (Some(state(false, true)), 1));
        assert!(compared(Some("a\n"), None, "b\n").ranges.is_none());
        let save = |file, staged| ToSave { file, staged };
        // The first of several changes is staged, then another one, then the last.
        assert_eq!(state(false, false).to_save(Some(state(true, false))), save(false, true));
        assert_eq!(state(false, false).to_save(Some(state(false, false))), save(false, false));
        assert_eq!(state(false, true).to_save(Some(state(false, false))), save(true, true));
        // Nothing has changed since the file was opened.
        assert_eq!(state(true, true).to_save(None), save(false, false));
        assert_eq!(state(false, true).to_save(Some(state(false, true))), save(false, false));
    }
}
