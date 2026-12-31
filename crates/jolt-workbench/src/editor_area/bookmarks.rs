// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/bookmarks/src/com/intellij/ide/bookmark/GutterLineBookmarkRenderer.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/NextBookmarkInEditor.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/NextBookmarkService.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/GotoBookmarkTypeAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/extensions.kt

//! The bookmarks of the open files: in their gutters, and the actions on those of the selected editor.

use jolt_editor::BookmarkClick;

use super::*;
use crate::bookmarks::{Bookmark, BookmarkContext, BookmarkState, BookmarksManager, sign_of};
use crate::file_path_popup::PopupPlace;

/// `GutterLineBookmarkRenderer.getPopupMenuActions`.
const ICON_MENU: &str = "popup@BookmarkContextMenu";

impl EditorArea {
    pub(crate) fn bookmarks(&self) -> &Entity<BookmarksManager> {
        &self.bookmarks
    }

    /// The gutters follow the bookmarks, and their tooltips the keymap.
    pub(super) fn observe_bookmarks(bookmarks: &Entity<BookmarksManager>, cx: &mut Context<Self>) {
        cx.observe(bookmarks, |this, _, cx| this.show_all_bookmarks(cx)).detach();
        cx.observe_global::<jolt_ui::popup_menu::ActionShortcuts>(Self::show_all_bookmarks).detach();
    }

    fn show_all_bookmarks(&mut self, cx: &mut Context<Self>) {
        let paths = self.document_paths();
        self.bookmarks.update(cx, |bookmarks, _| bookmarks.open_files(&paths));
        for path in paths {
            self.show_bookmarks(&path, cx);
        }
        cx.notify();
    }

    /// Shows a file's bookmarks in its editors, and has them follow its text.
    pub(super) fn show_bookmarks(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        let Some(editor) = self.cached_editor(path) else { return };
        let document = editor.read(cx).document().clone();
        self.bookmarks.update(cx, |bookmarks, cx| bookmarks.follow(path, &document, cx));
        let shown = self.bookmarks.read(cx).in_gutter(path, cx);
        for editor in self.editors_of(path) {
            editor.update(cx, |editor, cx| editor.set_bookmarks(shown.clone(), cx));
        }
    }

    /// The bookmark of the line at the selected editor's caret (`contextBookmark`).
    pub(crate) fn bookmark_context(&self, cx: &App) -> Option<BookmarkContext> {
        let (path, editor) = self.active_editor().filter(|(path, _)| self.revisions.get(path).is_none())?;
        Some(BookmarkContext::One(Bookmark::line(path, editor.read(cx).caret().line)))
    }

    /// Runs an action on `context`; false for another action.
    pub(crate) fn perform_on_bookmark(
        &mut self,
        id: &str,
        context: Option<BookmarkContext>,
        editor: Option<&Entity<Editor>>,
        place: PopupPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let selected = editor.and_then(|editor| editor.read(cx).selected_text());
        crate::bookmarks::perform(id, &self.bookmarks, context, selected, place, window, cx)
    }

    /// The same for a line of an editor.
    pub(super) fn perform_on_line_bookmark(
        &mut self,
        id: &str,
        editor: &Entity<Editor>,
        path: &MachinePath,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let context = Some(BookmarkContext::One(Bookmark::line(path, line)));
        let place = PopupPlace::at_caret(editor.read(cx), cx);
        self.perform_on_bookmark(id, context, Some(editor), place, window, cx)
    }

    pub(super) fn line_bookmark_state(&self, path: &MachinePath, line: usize, cx: &App) -> BookmarkState {
        BookmarkState::new(Some(BookmarkContext::One(Bookmark::line(path, line))), self.bookmarks.read(cx))
    }

    /// `GutterLineBookmarkRenderer.getClickAction` and `getMiddleButtonClickAction`, or `BookmarksApi.addBookmark`.
    pub(crate) fn bookmark_clicked(
        &mut self,
        editor: &Entity<Editor>,
        path: &MachinePath,
        line: usize,
        click: BookmarkClick,
        cx: &mut Context<Self>,
    ) {
        if self.revisions.get(path).is_some() {
            return;
        }
        let (area, editor, path) = (cx.weak_entity(), editor.clone(), path.to_path_buf());
        cx.defer(move |cx| {
            cx.with_window(editor.entity_id(), |window, cx| {
                let id = if click == BookmarkClick::Edit { "EditBookmark" } else { "ToggleBookmark" };
                let context = Some(BookmarkContext::One(Bookmark::line(path, line)));
                let place = PopupPlace::at_caret(editor.read(cx), cx);
                // The text selected isn't its description.
                area.update(cx, |area, cx| area.perform_on_bookmark(id, context, None, place, window, cx)).ok();
            });
        });
    }

    /// The popup menu of a bookmark's icon.
    pub(super) fn show_bookmark_popup(
        &mut self,
        editor: Entity<Editor>,
        line: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.path_of(&editor) else { return };
        let state = self.line_bookmark_state(&path, line, cx);
        let entries = ActionGroups::entries_at(ICON_MENU, "ICON_NAVIGATION_SECONDARY_BUTTON", cx);
        let entries = present(entries, &|item| state.present_item(item, cx));
        let choose = move |this: &mut Self, id: gpui::SharedString, window: &mut Window, cx: &mut Context<Self>| {
            this.perform_on_line_bookmark(&id, &editor, &path, line, window, cx);
        };
        ContextMenu::show(self, |this| &mut this.context_menu, entries, position, choose, window, cx);
    }

    /// Goes to a bookmark (`Bookmark.navigate`).
    pub(crate) fn go_to_bookmark(&mut self, bookmark: &Bookmark, window: &mut Window, cx: &mut Context<Self>) {
        match bookmark {
            Bookmark::Line(line) => self.jump(line.path.clone(), Some(line.line), window, cx),
            Bookmark::File(path) if crate::files::is_folder(path, cx) => cx.emit(EditorAreaEvent::SelectInProject(path.clone())),
            Bookmark::File(path) => self.jump(path.clone(), None, window, cx),
            Bookmark::Invalid(_) => {}
        }
    }

    /// The next bookmarked line, or the one before, from the caret (`NextBookmarkService.next`).
    fn next_bookmark(&self, forward: bool, in_editor: bool, cx: &App) -> Option<Bookmark> {
        let here = self.active_editor().map(|(path, editor)| (path, editor.read(cx).caret().line));
        let model = self.bookmarks.read(cx).bookmarks();
        if in_editor {
            let (path, line) = here?;
            let line = model.next_line_in(forward, &path, line)?;
            return Some(Bookmark::line(path, line));
        }
        model.next_line(forward, here.as_ref().map(|(path, line)| (&**path, *line))).cloned().map(Bookmark::Line)
    }

    /// The actions that go to a bookmark and have one to go to, of those that the menus show.
    pub(crate) fn bookmark_targets(&self, cx: &App) -> Vec<&'static str> {
        let has = |(forward, in_editor)| self.next_bookmark(forward, in_editor, cx).is_some();
        NEXT.iter().filter(|(_, next)| has(*next)).map(|(id, _)| *id).collect()
    }

    /// Runs an action that goes to a bookmark; false for another.
    pub(crate) fn go_to_bookmark_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(sign) = sign_of(id, "GotoBookmark") {
            if let Some(bookmark) = self.bookmarks.read(cx).bookmarks().with_sign(sign).cloned() {
                self.go_to_bookmark(&bookmark, window, cx);
            }
            return true;
        }
        let Some((forward, in_editor)) = NEXT.iter().find(|(next, _)| *next == id).map(|(_, next)| *next) else { return false };
        let Some(next) = self.next_bookmark(forward, in_editor, cx) else { return true };
        match (in_editor, &next, self.active_editor()) {
            // `NextBookmarkInEditor`: one caret at the line's start, which is centered.
            (true, Bookmark::Line(line), Some((_, editor))) => editor.update(cx, |editor, cx| {
                let start = editor.document().char_index(line.line, 0);
                editor.move_caret_and_center(start, cx)
            }),
            _ => self.go_to_bookmark(&next, window, cx),
        }
        true
    }
}

/// The actions that go to the next bookmark or the one before, in the editor or anywhere.
const NEXT: [(&str, (bool, bool)); 4] = [
    ("GotoNextBookmark", (true, false)),
    ("GotoPreviousBookmark", (false, false)),
    ("GotoNextBookmarkInEditor", (true, true)),
    ("GotoPreviousBookmarkInEditor", (false, true)),
];
