// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/LineStatusTrackerManager.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/LineStatusTracker.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/LineStatusActionBase.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/RollbackLineStatusAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/ShowDiffLineStatusAction.java
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusTrackerBase.kt (rollbackChanges)
// - plugins/git4idea/backend/src/index/GitStageLineStatusTracker.kt (when it saves)
// - plugins/git4idea/backend/src/index/GitStageLineStatusTrackerProvider.kt (loadContent)

//! The editors' VCS markers (`LineStatusTrackerManager`): each open file's text against its
//! content in `HEAD`, recomputed off the UI thread as the document changes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity};
use jolt_editor::{Editor, line_status::LineStatusRange};

use super::{EditorArea, TabContent};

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

/// With the staging area, whether the staged text is the last commit's and whether the file's text is the staged one
/// (`GitStageLineStatusTracker.isTrackerEmpty`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Unchanged {
    staged: bool,
    unstaged: bool,
}

impl Unchanged {
    fn of(base: &str, staged: &str, text: &str) -> Self {
        let is_same = |before, after| jolt_editor::line_status::compute(before, after).is_empty();
        Self { staged: is_same(base, staged), unstaged: is_same(staged, text) }
    }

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

/// `LineStatusTrackerBase.rollbackChanges`: the ranges' lines become those of the last commit's text `base` again, in one step.
pub(crate) fn roll_back_changes(
    editor: &Entity<Editor>,
    base: Arc<String>,
    ranges: Vec<LineStatusRange>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    let roll_back = move |editor: &mut Editor, _: &mut gpui::Window, cx: &mut Context<Editor>| {
        let (document, base) = (editor.document().clone(), jolt_editor::Document::from_text(&base));
        let old = |range: &LineStatusRange| {
            crate::diff_viewer::apply_modification(&document, range.line1..range.line2, &base, range.vcs_line1..range.vcs_line2)
        };
        let edits: Vec<_> = ranges.iter().filter_map(old).map(|(start, end, text)| (start..end, text)).collect();
        let name = jolt_ui::popup_menu::ActionTexts::message("messages.DiffBundle", "rollback.change.command.name", &[], cx);
        editor.in_named_command(name, |editor| editor.replace_differences(&edits, cx));
    };
    editor.update(cx, |editor, cx| editor.change_with_access(roll_back, window, cx));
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
        // A file changed without an editor (Replace in Files) has no tracker.
        if self.documents.iter().any(|document| document.path == path && !document.compared) {
            return;
        }
        let Some(editor) = self.cached_editor(path) else { return };
        let text = editor.read(cx).document().rope().clone();
        let rope = text.clone();
        let generation = {
            let next = self.line_status.generations.get(path).map_or(0, |g| g + 1);
            self.line_status.generations.insert(path.to_path_buf(), next);
            next
        };
        let base = self.line_status.bases.get(path).cloned();
        let has_staging_area = crate::VcsSettings::get(cx).staging_area;
        let staged = self.line_status.staged.get(path).cloned();
        let staged_document = self.staged_text(path, cx);
        let file = path.to_path_buf();
        let task = cx.background_spawn(async move {
            let text = text.to_string();
            let base = base.unwrap_or_else(|| load_base(&file));
            let ranges = base.as_ref().map(|base| jolt_editor::line_status::compute_marked(base, &text));
            let staged = if has_staging_area { staged.unwrap_or_else(|| load_staged(&file)) } else { None };
            let unchanged = staged
                .as_ref()
                .map(|staged| Unchanged::of(base.as_ref().map_or("", |base| base), staged_document.as_ref().unwrap_or(staged), &text));
            (base, ranges, staged, unchanged)
        });
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let (base, ranges, staged, unchanged) = task.await;
            this.update(cx, |this, cx| {
                if this.line_status.generations.get(&path) != Some(&generation) {
                    return;
                }
                // `ChangelistsLocalStatusTrackerProvider.isTrackedFile`: not with a conflict.
                let is_conflicted = crate::commit_view::FileStatuses::of(&path, cx) == Some(Some(jolt_git::FileStatus::Conflict));
                let partial = base.as_ref().zip(ranges.as_ref()).filter(|_| !has_staging_area && !is_conflicted);
                this.partial_changes.update(cx, |changes, cx| match partial {
                    Some((base, ranges)) => changes.compared_as(&path, base, rope, ranges.iter().map(|marked| marked.range), cx),
                    None => changes.remove(&path, cx),
                });
                this.line_status.bases.insert(path.clone(), base);
                this.line_status.staged.insert(path.clone(), staged);
                let to_save = if has_staging_area {
                    unchanged.map(|now| now.to_save(this.line_status.unchanged.insert(path.clone(), now)))
                } else {
                    // `LocalLineStatusTrackerImpl.LocalDocumentTrackerHandler`.
                    ranges.as_ref().map(|ranges| ToSave { file: ranges.is_empty(), staged: false })
                };
                let mut editors = this.editors_of(&path);
                // A comparison's document without a tab, whose changes the annotations of its side leave out.
                editors.extend(this.cached_editor(&path).filter(|cached| !editors.contains(cached)));
                for editor in editors {
                    editor.update(cx, |editor, cx| editor.set_line_status(ranges.clone(), cx));
                }
                if let Some(to_save) = to_save {
                    this.save_when_unchanged(path, to_save, cx);
                }
            })
            .ok();
        })
        .detach();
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
                    let mut outcomes = Vec::new();
                    if is_unsaved {
                        outcomes.push(this.save_document(&path, window, cx));
                    }
                    if is_staged_unsaved {
                        outcomes.push(this.save_staged(&path, window, cx));
                    }
                    let failures = outcomes.into_iter().filter_map(|outcome| match outcome {
                        super::files::SaveOutcome::Failed(stored, error) => Some((stored, error)),
                        _ => None,
                    });
                    this.show_save_failures(failures.collect(), window, cx);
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
        if !editor.read(cx).is_some_change_selected() {
            return cx.propagate();
        }
        let changes = editor.read(cx).selected_changes();
        let (Some(first), Some(last), Some(base)) = (changes.first(), changes.last(), self.line_status.bases.get(&path).cloned().flatten())
        else {
            return;
        };
        if id == "Vcs.RollbackChangedLines" {
            return roll_back_changes(&editor, base, changes, window, cx);
        }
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
        let Some(base) = self.line_status.bases.get(path).cloned().flatten() else { return };
        let origin = anchor.unwrap_or_else(|| editor.read(cx).line_status_anchor(cx));
        let theirs = editor.read(cx).document().clone();
        let ranges = editor.read(cx).line_status();
        let owner = cx.weak_entity();
        // With changelists (`ChangelistsLocalLineStatusTracker`), not the staging area's tracker,
        // the popup has the changelists group and the commit field.
        let changelists = !crate::VcsSettings::get(cx).staging_area;
        let commit = changelists.then_some(&mut self.chunk_commit);
        let popup = cx.new(|cx| {
            crate::line_status_popup::LineStatusPopup::new(
                editor.downgrade(),
                owner,
                (path.to_path_buf(), base),
                (range, ranges),
                origin,
                commit,
                window,
                cx,
            )
        });
        // `installMasterEditorWordHighlighters`.
        let marks = popup.update(cx, |popup, cx| popup.word_highlighters(&theirs, cx));
        editor.update(cx, |editor, cx| editor.set_highlighters(marks, cx));
        let menu = popup.read(cx).fragment().cloned().map(|fragment| {
            let (editor, path) = (editor.clone(), path.to_path_buf());
            cx.subscribe_in(&fragment, window, move |area, _, event: &jolt_editor::EditorEvent, window, cx| {
                if let jolt_editor::EditorEvent::ContentPopup { position } = event {
                    area.show_fragment_menu(&editor, &path, (range, anchor), *position, window, cx);
                }
            })
        });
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
            Some(crate::line_status_popup::PopupHost { popup, origin, editor: editor.downgrade(), _watch: watch, _menu: menu });
        cx.notify();
    }

    /// `LineStatusMarkerPopupService.closeActivePopup`.
    pub(crate) fn close_line_status_popup(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.line_status_popup.take() {
            host.editor.update(cx, |editor, cx| editor.set_highlighters(Vec::new(), cx)).ok();
            cx.notify();
        }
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

/// A file's markers against its VCS base, none when it isn't tracked
/// (`LineStatusTrackerManager` for an editor of a file not open in a tab).
pub(crate) fn line_status_ranges(path: &Path, text: &str) -> Option<Vec<jolt_editor::line_status::MarkedRange>> {
    load_base(path).map(|base| jolt_editor::line_status::compute_marked(&base, text))
}

/// The file's content in `HEAD`, or none for a file outside a repository or not tracked
/// (`GitTrackerContentProvider.isTrackedFile`).
pub(super) fn load_base(path: &Path) -> Option<Arc<String>> {
    base_of(path)?
}

/// The same, but for a tracked file there is an answer: none if it is new.
fn base_of(path: &Path) -> Option<Option<Arc<String>>> {
    let repository = jolt_git::Repository::discover(path)?;
    repository.is_tracked(path).then(|| {
        let bytes = repository.file_content("HEAD", &repository.last_commit_path(path)).ok()?;
        Some(Arc::new(crate::encodings::text_of_revision(&bytes, path)))
    })
}

/// The file's content in the index, or none for a file that isn't there.
fn load_staged(path: &Path) -> Option<Arc<String>> {
    let staged = super::staged_documents::Staged::read(&jolt_git::Repository::discover(path)?, path).ok()??;
    Some(Arc::new(crate::encodings::text_of_revision(&staged.bytes, path)))
}

/// Whether a file's text is the same in `HEAD` (`VcsFacadeImpl.hasChanges`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileChanges {
    NoRepository,
    Untracked,
    None,
    Some,
}

pub(crate) fn changes_of(path: &Path, text: &str) -> FileChanges {
    match base_of(path) {
        Some(Some(base)) if jolt_editor::line_status::compute(&base, text).is_empty() => FileChanges::None,
        Some(_) => FileChanges::Some,
        None if jolt_git::Repository::discover(path).is_none() => FileChanges::NoRepository,
        None => FileChanges::Untracked,
    }
}

/// The lines of a file's text that aren't the same in `HEAD`: all of a new file, none of one that isn't tracked
/// (`VcsFacadeImpl.getChangedRangesInfo`).
pub(crate) fn changed_lines(path: &Path, text: &str) -> Vec<std::ops::Range<usize>> {
    match base_of(path) {
        Some(Some(base)) => {
            let ranges = jolt_editor::line_status::compute(&base, text).into_iter();
            ranges.filter(|range| range.line1 < range.line2).map(|range| range.line1..range.line2).collect()
        }
        Some(None) => vec![0..usize::MAX],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_when_the_changes_begin_or_end() {
        let state = |staged, unstaged| Unchanged { staged, unstaged };
        assert_eq!(Unchanged::of("a\nb\n", "a\r\nb\r\n", "a\nc\n"), state(true, false));
        assert_eq!(Unchanged::of("a\nb\n", "a\nc\n", "a\nc\n"), state(false, true));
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
