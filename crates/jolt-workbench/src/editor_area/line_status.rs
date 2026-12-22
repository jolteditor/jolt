// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/LineStatusTrackerManager.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/LocalLineStatusTrackerImpl.kt

//! The editors' VCS markers (`LineStatusTrackerManager`): each open file's text against its
//! content in `HEAD`, recomputed off the UI thread as the document changes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity};
use jolt_editor::Editor;

use super::{EditorArea, TabContent};

/// The base content each tracked file is compared with (none for a file the VCS doesn't track),
/// and the latest computation per file, so a slower earlier one can't win.
#[derive(Default)]
pub(super) struct LineStatusBases {
    bases: HashMap<PathBuf, Option<Arc<String>>>,
    generations: HashMap<PathBuf, u64>,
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
    }

    /// Recomputes a file's markers against its base, reading the base first if it has none yet.
    pub(super) fn refresh_line_status(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(editor) = self.editors_of(path).into_iter().next() else { return };
        let text = editor.read(cx).text();
        let generation = {
            let next = self.line_status.generations.get(path).map_or(0, |g| g + 1);
            self.line_status.generations.insert(path.to_path_buf(), next);
            next
        };
        let base = self.line_status.bases.get(path).cloned();
        let file = path.to_path_buf();
        let task = cx.background_spawn(async move {
            let base = base.unwrap_or_else(|| load_base(&file));
            let ranges = base.as_ref().map(|base| jolt_editor::line_status::compute(base, &text));
            (base, ranges)
        });
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let (base, ranges) = task.await;
            this.update(cx, |this, cx| {
                if this.line_status.generations.get(&path) != Some(&generation) {
                    return;
                }
                this.line_status.bases.insert(path.clone(), base);
                for editor in this.editors_of(&path) {
                    editor.update(cx, |editor, cx| editor.set_line_status(ranges.clone(), cx));
                }
            })
            .ok();
        })
        .detach();
    }

    /// Shows a marker's popup (`LineStatusMarkerPopupService.showPopupAt`) at `anchor` in the
    /// window, as wide as given, or under the range's last line: a hint inside the window
    /// (`LightweightHint` with `setForceLightweightPopup`), replacing any other.
    pub(crate) fn show_line_status_popup(
        &mut self,
        editor: &Entity<Editor>,
        path: &Path,
        range: jolt_editor::line_status::LineStatusRange,
        anchor: Option<(gpui::Point<gpui::Pixels>, gpui::Pixels)>,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.close_line_status_popup(cx);
        let Some(base) = self.line_status.bases.get(path).cloned().flatten() else { return };
        let (anchor, width) = anchor.unwrap_or_else(|| editor.read(cx).line_status_anchor(&range, cx));
        let ranges = editor.read(cx).line_status();
        let owner = cx.weak_entity();
        // With changelists (`ChangelistsLocalLineStatusTracker`), not the staging area's tracker,
        // the popup has the changelists group and the commit field.
        let changelists = !crate::VcsSettings::get(cx).staging_area;
        let commit = changelists.then_some(&mut self.chunk_commit);
        let popup = cx.new(|_| {
            crate::line_status_popup::LineStatusPopup::new(
                editor.downgrade(),
                owner,
                (path.to_path_buf(), base),
                (range, ranges),
                f32::from(width),
                commit,
            )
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
        self.line_status_popup = Some(crate::line_status_popup::PopupHost { popup, origin: anchor, _watch: watch });
        cx.notify();
    }

    /// `LineStatusMarkerPopupService.closeActivePopup`.
    pub(crate) fn close_line_status_popup(&mut self, cx: &mut Context<Self>) {
        if self.line_status_popup.take().is_some() {
            cx.notify();
        }
    }

    /// The VCS state changed (a commit, a checkout, a rollback): every open file's base is read
    /// again (`LineStatusTrackerManager` on `VcsBaseContentProviderListener`).
    pub(crate) fn reload_line_status_bases(&mut self, cx: &mut Context<Self>) {
        self.line_status.bases.clear();
        let mut paths: Vec<PathBuf> = self.tabs.iter().filter(|tab| !tab.is_diff()).map(|tab| tab.path.clone()).collect();
        paths.dedup();
        for path in paths {
            self.refresh_line_status(&path, cx);
        }
    }
}

/// The file's content in `HEAD`, or none for a file outside a repository or not tracked
/// (`GitTrackerContentProvider.isTrackedFile`).
/// A file's markers against its VCS base, none when it isn't tracked
/// (`LineStatusTrackerManager` for an editor of a file not open in a tab).
pub(crate) fn line_status_ranges(path: &Path, text: &str) -> Option<Vec<jolt_editor::line_status::LineStatusRange>> {
    load_base(path).map(|base| jolt_editor::line_status::compute(&base, text))
}

fn load_base(path: &Path) -> Option<Arc<String>> {
    let repository = jolt_git::Repository::discover(path)?;
    if !repository.is_tracked(path) {
        return None;
    }
    let bytes = repository.file_content("HEAD", path).ok()?;
    Some(Arc::new(String::from_utf8_lossy(&bytes).into_owned()))
}
