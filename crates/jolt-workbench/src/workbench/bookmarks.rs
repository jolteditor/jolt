// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/BookmarksViewFactory.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/ShowLineBookmarksAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/ShowTypeBookmarksAction.kt

//! The Bookmarks tool window in the frame: its header, its menus and what it asks of the frame, and the bookmarks' popups.

use jolt_ui::popup_menu::{ContextMenu, MenuEntry, MenuItem};

use super::*;
use crate::bookmarks::{self, BookmarksPopupEvent, BookmarksView, BookmarksViewEvent};

/// `Bookmarks.ToolWindow.TitleActions`: the actions with their icons, a separator between the two groups.
const TITLE_ACTIONS: [Option<(&str, &str)>; 7] = [
    Some(("BookmarksView.Create", "expui/bookmarks/addBookmarksList.svg")),
    Some(("BookmarksView.Rename", "expui/general/edit.svg")),
    None,
    Some(("SelectInProjectView", general::LOCATE)),
    Some(("ExpandAll", general::EXPAND_ALL)),
    Some(("CollapseAll", general::COLLAPSE_ALL)),
    Some(("BookmarksView.ShowPreview", "expui/general/previewVertically.svg")),
];

impl Workbench {
    pub(super) fn bookmarks_view_event(
        &mut self,
        view: &Entity<BookmarksView>,
        event: &BookmarksViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            BookmarksViewEvent::Go(bookmark) => self.editors.update(cx, |editors, cx| editors.go_to_bookmark(bookmark, window, cx)),
            BookmarksViewEvent::Show { path, line, preview } => {
                // `selectionChanged`'s default: while the tree has the focus.
                if self.is_active(layout::BOOKMARKS, window, cx) {
                    self.editors.update(cx, |editors, cx| editors.show_line(path.clone(), *line, *preview, window, cx));
                }
            }
            BookmarksViewEvent::ContextMenu(position) => {
                let (view, position) = (view.clone(), *position);
                let info = Self::bookmarked_info(&view, cx);
                let show = move |this: &mut Self, info: FileInfo, window: &mut Window, cx: &mut Context<Self>| {
                    let (entries, context) = this.bookmarks_menu(&view, info, cx);
                    let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
                        if !view.update(cx, |view, cx| view.perform(&id, window, cx))
                            && let Some(context) = &context
                        {
                            this.perform_on_file(&id, context, window, cx);
                        }
                    };
                    ContextMenu::show(this, |this| &mut this.context_menu, entries, position, choose, window, cx);
                };
                ContextMenu::fill(self, |this| &mut this.context_menu, info, position, show, window, cx);
            }
            BookmarksViewEvent::SelectInProject(path) => self.select_in(select_in::PROJECT_VIEW, path, window, cx),
            BookmarksViewEvent::EditSource => {}
        }
        cx.notify();
    }

    /// Has it read what git has of the first of the selected files.
    fn bookmarked_info(view: &Entity<BookmarksView>, cx: &mut App) -> impl Future<Output = FileInfo> + use<> {
        let file = view.read(cx).selected_files(cx).into_iter().next();
        let info = file.map(|file| FileInfo::read(&file, None, cx));
        async move {
            match info {
                Some(info) => info.await,
                None => FileInfo::default(),
            }
        }
    }

    /// The popup menu (`ContextMenuActionGroup`), and the selected files that its other actions are on.
    fn bookmarks_menu(&self, view: &Entity<BookmarksView>, info: FileInfo, cx: &App) -> (Vec<MenuEntry>, Option<FileContext>) {
        let view = view.read(cx);
        let files = view.selected_files(cx);
        let context = files.first().map(|path| self.selection_context(path.clone(), info, files.clone(), cx));
        let mut entries = context_menus::bookmarks_menu(view, context.as_ref(), cx);
        self.present_fetch(&mut entries, cx);
        (entries, context)
    }

    /// The header's buttons.
    pub(super) fn bookmarks_title_actions(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let (theme, view) = (cx.theme(), self.bookmarks_view.read(cx));
        let pressed = theme.color_or("ActionButton.pressedBackground", 0x4E5157);
        let button = |(id, icon): (&'static str, &'static str)| {
            let mut item = MenuItem::new(id, ActionTexts::text(id, Some(TOOLWINDOW_TITLE), cx).unwrap_or_default());
            if id.starts_with("BookmarksView.") {
                view.present(&mut item, cx);
            }
            let tooltip = HelpTooltip::new(item.text).shortcut(ActionShortcuts::text(id, cx));
            ActionButton::new(SharedString::from(format!("bookmarks-{id}")), icon)
                .help(tooltip)
                .disabled(!view.can(id, cx))
                .selected(id == "BookmarksView.ShowPreview" && view.shows_preview(cx), pressed, None)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate(layout::BOOKMARKS, window, cx);
                    this.bookmarks_view.update(cx, |view, cx| view.perform(id, window, cx));
                }))
                .into_any_element()
        };
        let is_shown = |action: &Option<(&str, &str)>| match action {
            // `SelectInProjectViewAction.update` hides it where it has nothing to select.
            Some((id @ "SelectInProjectView", _)) => view.can(id, cx),
            // `ShowPreviewToggleAction` is only for a tool window at the bottom.
            Some(("BookmarksView.ShowPreview", _)) => !view.is_vertical(),
            _ => true,
        };
        let shown = TITLE_ACTIONS.into_iter().filter(is_shown);
        shown.map(|action| action.map_or_else(|| toolbar_separator(theme).into_any_element(), button)).collect()
    }

    /// `ShowLineBookmarksAction`.
    pub(super) fn show_line_bookmarks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.line_bookmarks.is_some() {
            return;
        }
        let popup = bookmarks::show_line_bookmarks(self.root.clone(), &self.editors, &self.project_view, window, cx);
        cx.subscribe_in(&popup, window, |this, popup, event, window, cx| match event {
            BookmarksPopupEvent::Closed => {
                // Kept until what was chosen, which it tells next, has arrived.
                let popup = this.line_bookmarks.take();
                cx.defer(move |_| drop(popup));
            }
            BookmarksPopupEvent::Go(bookmark) => {
                this.editors.update(cx, |editors, cx| editors.go_to_bookmark(bookmark, window, cx));
            }
            BookmarksPopupEvent::ContextMenu(position) => {
                let view = popup.read(cx).view().clone();
                let info = Self::bookmarked_info(&view, cx);
                let entries = cx.spawn(async move |this, cx| {
                    let info = info.await;
                    this.update(cx, |this, cx| this.bookmarks_menu(&view, info, cx).0).unwrap_or_default()
                });
                popup.update(cx, |popup, cx| popup.show_menu(entries, *position, cx));
            }
            BookmarksPopupEvent::Chosen(id) => {
                let files = popup.read(cx).view().read(cx).selected_files(cx);
                if let Some(path) = files.first().cloned() {
                    this.perform_with_info(id, path, files, window, cx);
                }
            }
        })
        .detach();
        self.line_bookmarks = Some(popup);
    }

    /// `ShowTypeBookmarksAction`.
    pub(super) fn show_sign_bookmarks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(popup) = bookmarks::show_sign_bookmarks(self.root.clone(), &self.editors, window, cx) else { return };
        cx.subscribe_in(&popup, window, |this, _, event, window, cx| {
            if let BookmarksPopupEvent::Go(bookmark) = event {
                this.editors.update(cx, |editors, cx| editors.go_to_bookmark(bookmark, window, cx));
            }
        })
        .detach();
    }
}
