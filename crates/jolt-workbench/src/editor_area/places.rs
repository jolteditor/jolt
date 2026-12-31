// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/history/WorkspaceDocumentHistory.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorTabbedContainer.kt
// - platform/platform-impl/src/com/intellij/ide/actions/JumpToLastEditAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/JumpToNextEditAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ShowChangeMarkerAction.java
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusMarkerRendererWithPopup.kt (moveToRange)

//! Going to where the caret was, to where the text was edited, and to what changed since the last commit.

use super::*;
use crate::files;
use crate::place_history::Place;
use jolt_editor::line_status::{self, LineStatusRange};
use jolt_ui::advanced_settings::MAX_RECENT_LOCATIONS;

/// How often to see whether the view has stopped.
const FRAME: std::time::Duration = std::time::Duration::from_millis(16);

impl EditorArea {
    /// The file whose tab shows `editor`.
    pub(super) fn path_of(&self, editor: &Entity<Editor>) -> Option<MachinePathBuf> {
        let shows = |content: &TabContent| matches!(content, TabContent::Editor(e) if e == editor);
        self.tabs.iter().find(|tab| shows(&tab.content) || tab.mirrors.values().any(shows)).map(|tab| tab.path.clone())
    }

    pub(crate) fn active_editor(&self) -> Option<(MachinePathBuf, Entity<Editor>)> {
        let tab = self.tabs.get(self.active?)?;
        let TabContent::Editor(editor) = &tab.content else { return None };
        Some((tab.path.clone(), editor.clone()))
    }

    /// Tells the editors which one is selected (`FileEditorManagerListener.selectionChanged`).
    pub(super) fn follow_active_editor(&mut self, cx: &mut Context<Self>) {
        let active = self.active_editor().map(|(_, editor)| editor.downgrade());
        if active == self.selected_editor {
            return;
        }
        let before = std::mem::replace(&mut self.selected_editor, active.clone());
        for (editor, is_selected) in [(before, false), (active, true)] {
            if let Some(editor) = editor.and_then(|editor| editor.upgrade()) {
                editor.update(cx, |editor, cx| editor.set_selected(is_selected, cx));
            }
        }
    }

    /// `getCurrentPlaceInfo`.
    pub(super) fn place(&self, cx: &App) -> Option<Place> {
        let (path, editor) = self.active_editor()?;
        Some(Place::of(path, editor.read(cx).saved_place(cx)))
    }

    /// Notes where the caret is, before it goes elsewhere.
    pub(super) fn remember(&mut self, cx: &App) {
        if let Some(place) = self.place(cx) {
            self.places.left(place);
        }
    }

    /// Notes `place`, where the caret was, if another tab is selected since (`EditorTabbedContainer`'s selection change
    /// handler, `onSelectionChanged`).
    pub(super) fn left_tab(&mut self, place: Option<Place>) {
        let selected = self.active.and_then(|active| self.tabs.get(active)).map(|tab| &tab.path);
        if let Some(place) = place.filter(|place| selected != Some(&place.path)) {
            self.places.left(place);
        }
    }

    /// Notes that the caret of `editor` went away from `from` (`includeCurrentCommandAsNavigation`).
    pub(super) fn left(&mut self, editor: &Entity<Editor>, from: jolt_editor::ViewState) {
        if let Some(path) = self.path_of(editor) {
            self.places.left(Place::of(path, from));
        }
    }

    /// Notes where the text of the active editor changed.
    pub(super) fn note_change(&mut self, path: &MachinePath, cx: &App) {
        self.history.edited(path);
        if let Some(place) = self.place(cx).filter(|place| place.path == path) {
            self.places.changed(place);
        }
    }

    /// The places the caret was at, or those edited, the last one first (`createPlaceLinePairs`).
    pub(crate) fn recent_places(&self, edited: bool, cx: &App) -> Vec<Place> {
        let mut found: Vec<Place> = Vec::new();
        let places: &mut dyn Iterator<Item = &Place> =
            if edited { &mut self.places.change_places() } else { &mut self.places.back_places() };
        for place in places {
            if found.len() >= MAX_RECENT_LOCATIONS.most() {
                break;
            }
            if !found.iter().any(|other| other.is_same(place)) && files::is_file(&place.path, cx) {
                found.push(place.clone());
            }
        }
        found
    }

    /// The files edited lately.
    pub(crate) fn edited_files(&self) -> std::collections::HashSet<MachinePathBuf> {
        self.places.change_places().map(|place| place.path.clone()).collect()
    }

    pub(crate) fn remove_places(&mut self, edited: bool, places: &[Place]) {
        for place in places {
            self.places.remove(place, edited);
        }
    }

    /// `gotoPlaceInfo` for each of `places`.
    pub(crate) fn go_to_places(&mut self, places: Vec<Place>, window: &mut Window, cx: &mut Context<Self>) {
        for place in places {
            self.remember(cx);
            self.show_history_place(place, window, cx);
        }
    }

    pub(super) fn go_to_place(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let revisions = &self.revisions;
        self.places.retain(|path| revisions.get(path).is_some() || files::exists(path, cx));
        let current = self.place(cx);
        let target = if back { self.places.go_back(current) } else { self.places.go_forward(current) };
        if let Some(target) = target {
            self.show_history_place(target, window, cx);
        }
    }

    /// `JumpToLastEditAction` and `JumpToNextEditAction`.
    pub(super) fn go_to_edit(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let revisions = &self.revisions;
        self.places.retain(|path| revisions.get(path).is_some() || files::exists(path, cx));
        let current = self.place(cx);
        let Some(target) = self.places.go_to_change(next, current.as_ref()) else { return };
        // Opening a file is a selection that changed, even that of the file shown.
        if let Some(current) = current {
            self.places.left(current);
        }
        self.show_history_place(target, window, cx);
    }

    fn show_history_place(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.open_at_path(place.path, OpenMode::Focus, window, cx);
        if let Some((_, editor)) = self.active_editor() {
            editor.update(cx, |editor, cx| {
                if let Some(view) = &place.view {
                    return editor.restore_place(view, cx);
                }
                let line = place.line.min(editor.document().line_count() - 1);
                let offset = editor.document().char_index(line, place.column.min(editor.document().line_len(line)));
                editor.select_range(offset, offset, cx);
            });
        }
    }

    /// `ShowChangeMarkerAction`: to the change after or before the caret's line, or the popup of the one there.
    pub(super) fn go_to_change_marker(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, editor)) = self.active_editor() else { return };
        let (ranges, line) = (editor.read(cx).line_status(cx), editor.read(cx).caret().line);
        match id {
            "VcsShowCurrentChangeMarker" => {
                if let Some(range) = line_status::range_at(&ranges, line) {
                    self.show_line_status_popup(&editor, &path, range, None, window, cx);
                }
            }
            _ => {
                let next = id == "VcsShowNextChangeMarker";
                let range = if next { line_status::next_range(&ranges, line) } else { line_status::previous_range(&ranges, line) };
                if let Some(range) = range {
                    self.scroll_and_show_change(&editor, &path, range, window, cx);
                }
            }
        }
    }

    /// `scrollAndShow`: the caret goes to the range's last line, and the range's popup shows once that is in view.
    pub(crate) fn scroll_and_show_change(
        &mut self,
        editor: &Entity<Editor>,
        path: &MachinePath,
        range: LineStatusRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        editor.update(cx, |editor, cx| {
            let line = if range.line1 == range.line2 { range.line2 } else { range.line2 - 1 };
            editor.go_to_line_start(line, cx);
        });
        // `runActionOnScrollingFinished`.
        let (editor, path) = (editor.clone(), path.to_path_buf());
        self.change_after_scroll = Some(cx.spawn_in(window, async move |area, cx| {
            while editor.read_with(cx, |editor, _| editor.is_scrolling()) {
                cx.background_executor().timer(FRAME).await;
            }
            super::floating::update_here(&area, cx, |area, window, cx| {
                area.show_line_status_popup(&editor, &path, range, None, window, cx)
            })
            .ok();
        }));
    }

    /// What the main menu knows of the places to go to.
    pub(crate) fn places_state(&self) -> crate::main_menu::PlacesState {
        crate::main_menu::PlacesState {
            back: self.places.is_back_available(),
            forward: self.places.is_forward_available(),
            last_edit: self.places.is_previous_change_available(),
            next_edit: self.places.is_next_change_available(),
        }
    }
}
