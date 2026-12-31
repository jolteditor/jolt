// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/actions/SelectInAction.java
// - platform/lang-impl/src/com/intellij/ide/actions/SelectInTargetAction.kt
// - platform/lang-impl/src/com/intellij/ide/impl/ProjectViewSelectInGroupTarget.java
// - platform/lang-impl/src/com/intellij/ide/impl/ProjectViewSelectInExplorerTarget.java
// - platform/lang-impl/src/com/intellij/ide/scopeView/ScopePaneSelectInTarget.java
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/SelectInProjectViewImpl.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/ui/BookmarksSelectInTarget.kt
// - platform/structure-view-impl/src/com/intellij/ide/impl/StructureViewSelectInTarget.java
// - platform/navbar/frontend/src/actions/SelectInNavBarTarget.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/SelectInChangesViewTarget.java
// - platform/platform-impl/src/com/intellij/ide/browsers/actions/SelectInDefaultBrowserTarget.kt
// - plugins/terminal/frontend/src/com/intellij/terminal/frontend/toolwindow/impl/SelectInTerminal.java

//! Navigate | Select In…: a popup of the places that can show the current file.

use super::*;
use crate::editor_area::SaveReason;
use crate::file_statuses::{FileStatuses, PathStatus};
use crate::project_view::Pane;
use jolt_ui::list_popup::{InlineButton, ListEntry, ListItem, ListStyle, Numbering};

pub(super) const ACTION: &str = "SelectIn";

// The targets' ids.
pub(super) const PROJECT_VIEW: &str = "ProjectView";
/// Before the names of the Project view's panes.
const PANE: &str = "Pane:";
const SCOPE: &str = "Scope";
const NAV_BAR: &str = "NavBar";
const BROWSER: &str = "WebBrowser";
const FILE_MANAGER: &str = "FileManager";
const TERMINAL: &str = "Terminal";
const COMMIT: &str = "Commit";

/// `EmptyIcon.ICON_13`, which targets without a tool window have.
const EMPTY_ICON: f32 = 13.;

fn message(key: &str, cx: &App) -> String {
    crate::main_menu::message("messages.IdeBundle", key, &[], cx)
}

/// Whether a pane is one of the Scope view's (`ScopeViewPane`).
fn is_scope(pane: &Pane) -> bool {
    !matches!(pane, Pane::Project | Pane::Packages)
}

fn pane_item(pane: Pane, shows_it: &[Pane]) -> ListItem {
    ListItem::new(format!("{PANE}{}", pane.name()), pane.name()).enabled(shows_it.contains(&pane))
}

/// The Project view's own targets (`ProjectViewSelectInGroupTarget.getSubTargets`), the scopes one step further.
fn project_view_items(shows_it: &[Pane], cx: &App) -> Vec<ListEntry> {
    let scopes = Pane::ALL.into_iter().filter(is_scope).map(|pane| ListEntry::Item(pane_item(pane, shows_it))).collect();
    let scope = group(ListItem::new(SCOPE, message("select.in.scope", cx)).enabled(shows_it.iter().any(is_scope)), scopes, cx);
    [pane_item(Pane::Project, shows_it), pane_item(Pane::Packages, shows_it), scope].map(ListEntry::Item).into()
}

/// `SelectInTargetActionGroup`: chosen itself, or one of its targets from the next step.
fn group(mut item: ListItem, targets: Vec<ListEntry>, cx: &App) -> ListItem {
    if item.enabled {
        item.buttons = vec![InlineButton::more(targets, cx)];
    }
    item
}

impl Workbench {
    /// `SelectInTargetActionImpl.getIcon`: the tool window's, small.
    fn with_tool_window_icon(&self, item: ListItem, id: &str) -> ListItem {
        match self.tool_windows.iter().find(|tool| tool.id == id) {
            Some(tool) => item.icon(tool.icon.replace("@20x20", "")),
            None => item,
        }
    }

    /// What can show the file or folder at `path`, in the order of `StandardTargetWeights`. `is_plain` says that nothing but
    /// its path is known (`FileSelectInContext` without an editor).
    fn select_in_targets(&self, path: &MachinePath, is_plain: bool, cx: &mut App) -> Vec<ListEntry> {
        let is_file = crate::files::is_file(path, cx);
        self.project_view.update(cx, |view, cx| view.look_up(path, cx));
        let shows_it = self.project_view.read(cx).panes_with(path, self.editors.read(cx).tab_paths(), cx);
        let project =
            ListItem::new(PROJECT_VIEW, crate::main_menu::message("messages.ProjectConceptBundle", "select.in.item.project.view", &[], cx));
        let project = group(project.enabled(!shows_it.is_empty()), project_view_items(&shows_it, cx), cx);
        let bookmarks =
            ListItem::new(layout::BOOKMARKS, crate::main_menu::message("messages.BookmarkBundle", "select.in.target.name", &[], cx));
        let bookmarks = bookmarks.enabled(self.bookmarks_view.read(cx).has_file(path));
        // Jolt has no terminal yet.
        let terminal = ListItem::new(TERMINAL, "Terminal");
        // `ChangeListManager.getStatus`: anything but an unchanged file.
        let is_changed = || FileStatuses::of(path, cx).is_some_and(|status| is_file || status != PathStatus::Ignored);
        // VcsBundle `tab.title.commit`.
        let commit = ListItem::new(COMMIT, "Commit").enabled(self.trusted && is_changed());
        [
            self.with_tool_window_icon(project, layout::PROJECT),
            self.with_tool_window_icon(bookmarks, layout::BOOKMARKS),
            self.with_tool_window_icon(
                ListItem::new(layout::STRUCTURE, message("select.in.file.structure", cx)).enabled(!is_plain),
                layout::STRUCTURE,
            ),
            ListItem::new(NAV_BAR, message("navigation.bar", cx)).enabled(navigation_bar::is_shown(cx)),
            self.with_tool_window_icon(commit, COMMIT),
            ListItem::new(BROWSER, message("browser.select.in.default.name", cx)).enabled(is_file && !is_plain),
            ListItem::new(FILE_MANAGER, context_menus::reveal_text()).enabled(path.as_local().is_some()),
            self.with_tool_window_icon(terminal.enabled(false).unported(), TERMINAL),
        ]
        .map(ListEntry::Item)
        .into()
    }

    pub(super) fn show_select_in(&mut self, path: MachinePathBuf, place: PopupPlace, window: &mut Window, cx: &mut Context<Self>) {
        let is_plain = self.commit_view.focus_handle(cx).contains_focused(window, cx);
        let entries = self.select_in_targets(&path, is_plain, cx);
        let style =
            ListStyle { numbering: Numbering::DigitsAndLetters, empty_icon: Some(EMPTY_ICON), above: place.above, ..ListStyle::actions() };
        let choose =
            move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| this.select_in(&id, &path, window, cx);
        let title = Some(message("title.popup.select.target", cx).into());
        jolt_ui::popup_menu::ContextMenu::show_list_with(
            self,
            |this| &mut this.context_menu,
            title,
            entries,
            place.position,
            style,
            choose,
            window,
            cx,
        );
    }

    pub(super) fn select_in(&mut self, target: &str, path: &MachinePath, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            PROJECT_VIEW => self.select_in_first_pane(path, |_| true, window, cx),
            SCOPE => self.select_in_first_pane(path, is_scope, window, cx),
            layout::STRUCTURE => {
                // `FileEditorProvider.openFileEditor`, which has none for a folder.
                if crate::files::is_file(path, cx)
                    && self.editors.read(cx).active_path().map(|active| self.root.join(active)).as_deref() != Some(path)
                {
                    self.open_file(path.to_path_buf(), window, cx);
                }
                self.show_tool_window(layout::STRUCTURE, window, cx);
                self.structure_view.update(cx, |view, cx| view.show_current(path, cx));
            }
            // `BookmarksSelectInTarget`.
            layout::BOOKMARKS => {
                self.show_tool_window(layout::BOOKMARKS, window, cx);
                self.bookmarks_view.update(cx, |view, cx| view.select_file(path, cx));
            }
            NAV_BAR => self.nav_bar.update(cx, |bar, cx| bar.select_last(window, cx)),
            COMMIT => {
                self.show_commit_tool_window(window, cx);
                self.commit_view.update(cx, |view, cx| view.select_file(path, cx));
            }
            BROWSER => {
                // `BaseOpenInBrowserAction.Handler.openInBrowser`: the documents are saved first.
                let path = path.to_owned();
                let open =
                    move |_: &mut EditorArea, _: bool, _: &mut Window, cx: &mut Context<EditorArea>| match jolt_lsp::path_to_uri(&path) {
                        Ok(uri) => cx.open_url(uri.as_str()),
                        Err(error) => log::warn!("{error:#}"),
                    };
                self.editors.update(cx, |editors, cx| editors.save_all_then(SaveReason::Asked, window, cx, open));
            }
            FILE_MANAGER => context_menus::reveal(path, cx),
            _ => {
                if let Some(pane) = target.strip_prefix(PANE).and_then(|name| Pane::ALL.into_iter().find(|pane| pane.name() == name)) {
                    self.select_in_pane(pane, path, window, cx);
                }
            }
        }
    }

    /// Selects in the first pane that has the file, of those `is_wanted`: the one that shows, then for a scope the other scopes
    /// (`SelectInProjectViewImpl.doSelectInScopeViewPane`), then the others in their order
    /// (`LegacyProjectViewSelectInTargetProvider`, `selectInAnyTarget`).
    fn select_in_first_pane(&mut self, path: &MachinePath, is_wanted: fn(&Pane) -> bool, window: &mut Window, cx: &mut Context<Self>) {
        self.project_view.update(cx, |view, cx| view.look_up(path, cx));
        let view = self.project_view.read(cx);
        let (shown, shows_it) = (view.pane(), view.panes_with(path, self.editors.read(cx).tab_paths(), cx));
        let scopes = Pane::ALL.into_iter().filter(|pane| is_scope(&shown) && is_scope(pane));
        let mut panes = [shown].into_iter().chain(scopes).chain(Pane::ALL);
        if let Some(pane) = panes.find(|pane| is_wanted(pane) && shows_it.contains(pane)) {
            self.select_in_pane(pane, path, window, cx);
        }
    }

    /// `ProjectViewImpl.selectOpenedFile`: selects the editor's file in the pane that shows, or in another scope for one.
    pub(super) fn select_opened_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.editors.read(cx).active_path().map(|path| self.root.join(path)) else { return };
        match self.project_view.read(cx).pane() {
            Pane::Project => self.select_in_first_pane(&path, |pane| *pane == Pane::Project, window, cx),
            Pane::Packages => self.select_in_first_pane(&path, |pane| *pane == Pane::Packages, window, cx),
            _ => self.select_in_first_pane(&path, is_scope, window, cx),
        }
    }

    /// `ProjectViewSelectInTarget.select`.
    fn select_in_pane(&mut self, pane: Pane, path: &MachinePath, window: &mut Window, cx: &mut Context<Self>) {
        self.show_tool_window(layout::PROJECT, window, cx);
        let tabs = self.editors.read(cx).tab_paths();
        self.project_view.update(cx, |view, cx| {
            view.switch(pane, tabs, cx);
            view.select(path, cx);
        });
    }

    /// Where a popup about the current file goes (`PopupFactoryImpl.guessBestPopupLocation`): at what is selected where the
    /// focus is, else at the editor's caret.
    pub(super) fn file_popup_place(&self, window: &Window, cx: &App) -> PopupPlace {
        let has_focus = |handle: FocusHandle| handle.contains_focused(window, cx);
        let selected = if has_focus(self.project_view.focus_handle(cx)) {
            self.project_view.read(cx).popup_location(cx)
        } else if has_focus(self.nav_bar.focus_handle(cx)) {
            self.nav_bar.read(cx).popup_location()
        } else if has_focus(self.structure_view.focus_handle(cx)) {
            self.structure_view.read(cx).popup_location(cx)
        } else if has_focus(self.commit_view.focus_handle(cx)) {
            self.commit_view.read(cx).changes_popup_location(cx)
        } else if has_focus(self.bookmarks_view.focus_handle(cx)) {
            self.bookmarks_view.read(cx).popup_location(cx)
        } else if let Some(view) = self.usage_views.read(cx).contents().selected().filter(|tab| has_focus(tab.view.focus_handle(cx))) {
            view.view.read(cx).popup_location(cx)
        } else {
            let editors = self.editors.read(cx);
            let path = editors.active_path().map(|path| self.root.join(path));
            if let Some(editor) = path.and_then(|path| editors.cached_editor(&path)) {
                return PopupPlace::at_caret(editor.read(cx), cx);
            }
            None
        };
        PopupPlace::at(selected.unwrap_or_else(|| gpui::Bounds::new(Default::default(), window.viewport_size()).center()))
    }

    /// Shows a popup about a file from a menu; false for another action.
    pub(super) fn show_file_popup(
        &mut self,
        id: &str,
        context: &FileContext,
        place: PopupPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match id {
            "CopyReferencePopupGroup" => self.show_copy_reference(context, place.position, window, cx),
            crate::file_path_popup::ACTION => crate::file_path_popup::show(
                self,
                |this| &mut this.context_menu,
                &context.path,
                context.tab_name.as_ref(),
                place,
                window,
                cx,
            ),
            ACTION => self.show_select_in(context.path.clone(), place, window, cx),
            _ => return false,
        }
        true
    }
}
