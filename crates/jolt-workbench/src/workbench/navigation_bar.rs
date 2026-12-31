// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/navbar/frontend/src/WorkspaceNavBarService.kt
// - platform/navbar/frontend/src/contextItems.kt
// - platform/navbar/frontend/src/actions/ShowNavBarAction.java
// - platform/navbar/frontend/src/actions/NavBarContextMenuActionGroup.kt

//! The navigation bar's place in the workbench: what it follows, and what its items do.

use std::rc::Rc;

use super::*;
use crate::nav_bar::{BrowsedItem, Item, ItemMenu, NavBar, NavBarEvent, Place, RevisionItem, Target, file};
use jolt_git::{FolderEntry, FolderEntryKind};
use jolt_settings::{AppearanceOptions, NavBarLocation};

fn options(cx: &App) -> AppearanceOptions {
    cx.try_global::<AppearanceOptions>().cloned().unwrap_or_default()
}

/// Whether an option of the bar's (`NavbarLocationGroup`) is on; none for another action.
pub(super) fn nav_bar_option(id: &str, cx: &App) -> Option<bool> {
    let options = options(cx);
    let at = |location| Some(options.navigation_bar && options.navigation_bar_location == location);
    match id {
        "NavBarLocationTop" => at(NavBarLocation::Top),
        "NavBarLocationBottom" => at(NavBarLocation::Bottom),
        "NavBarLocationHide" => Some(!options.navigation_bar),
        "ShowMembersInNavigationBar" => Some(options.members_in_navigation_bar),
        _ => None,
    }
}

/// Performs an option of the bar's (`NavBarLocationAction.setSelected` and the others); false for another action.
pub(super) fn choose_nav_bar_option(id: &str, cx: &mut App) -> bool {
    let mut options = options(cx);
    match id {
        "NavBarLocationTop" | "NavBarLocationBottom" => {
            options.navigation_bar = true;
            options.navigation_bar_location = if id == "NavBarLocationTop" { NavBarLocation::Top } else { NavBarLocation::Bottom };
        }
        "NavBarLocationHide" => options.navigation_bar = false,
        "ShowMembersInNavigationBar" => options.members_in_navigation_bar = !options.members_in_navigation_bar,
        _ => return false,
    }
    cx.set_global(options);
    jolt_settings::save(cx);
    crate::main_menu::rebuild(cx);
    cx.refresh_windows();
    true
}

/// Where the frame's bar is, if it shows (`isNavbarShown`).
fn place(cx: &App) -> Option<Place> {
    let options = options(cx);
    let place = if options.navigation_bar_location == NavBarLocation::Top { Place::Top } else { Place::Bottom };
    (options.navigation_bar && !jolt_ui::ide_scale::is_presentation_mode(cx)).then_some(place)
}

/// `UISettings.showNavigationBar`.
pub(super) fn is_shown(cx: &App) -> bool {
    options(cx).navigation_bar
}

impl Workbench {
    pub(super) fn new_nav_bar(
        root: &MachinePath,
        servers: &Entity<crate::language_servers::LanguageServers>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<NavBar> {
        let (owner, handle) = (cx.weak_entity(), window.window_handle());
        let entries = {
            let owner = owner.clone();
            move |item: &Item, info: &FileInfo, cx: &mut App| {
                owner.update(cx, |this, cx| this.nav_bar_menu(item, info.clone(), cx)).unwrap_or_default()
            }
        };
        let choose = move |item: Item, id: SharedString, cx: &mut App| {
            handle.update(cx, |_, window, cx| owner.update(cx, |this, cx| this.perform_on_nav_bar_item(&id, item, window, cx))).ok();
        };
        let menu: ItemMenu = (Rc::new(entries), Rc::new(choose));
        let nav_bar = cx.new(|cx| NavBar::new(root.to_owned(), servers.clone(), menu, cx));
        nav_bar.update(cx, |bar, cx| bar.watch_dialogs(window, cx));
        cx.observe(&nav_bar, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&nav_bar, window, Self::nav_bar_event).detach();
        nav_bar
    }

    /// `NavBarContext`: the bar follows the view with the focus where that is about a file or a folder.
    pub(super) fn update_nav_bar(&mut self, window: &Window, cx: &mut Context<Self>) {
        let target = self.nav_bar_target(window, cx);
        let members = options(cx).members_in_navigation_bar;
        let place = place(cx);
        self.nav_bar.update(cx, |bar, cx| {
            if let Some(place) = place {
                bar.set_place(place, cx);
            }
            bar.follow(target, members, window, cx)
        });
    }

    /// The bar in the status bar, if it goes there.
    pub(super) fn bottom_nav_bar(&self, cx: &App) -> Option<Entity<NavBar>> {
        (place(cx) == Some(Place::Bottom)).then(|| self.nav_bar.clone())
    }

    /// The height the bar takes under the main toolbar.
    pub(super) fn top_nav_bar_height(&self, cx: &App) -> Pixels {
        if place(cx) == Some(Place::Top) { px(NavBar::height(Place::Top, cx)) } else { px(0.) }
    }

    /// The bar under the main toolbar, if it goes there (`IdeRootPaneNorthExtension`).
    pub(super) fn top_nav_bar(&self, cx: &App) -> Option<gpui::Div> {
        let height = px(NavBar::height(Place::Top, cx));
        (place(cx) == Some(Place::Top)).then(|| div().flex_none().w_full().h(height).child(self.nav_bar.clone()))
    }

    fn nav_bar_target(&self, window: &Window, cx: &mut Context<Self>) -> Option<Target> {
        let files = self.editors.read(cx).project_files().clone();
        let of_path = |path: MachinePathBuf, cx: &mut Context<Self>| match files.update(cx, |files, cx| files.is_folder(&path, cx)) {
            true => Item::Folder(path),
            false => file(path),
        };
        if let Some(tree) = self.focused_changes_tree(window, cx) {
            return Some(Target { item: of_path(tree.read(cx).lead_on_disk(cx)?, cx), caret: None });
        }
        let focused = self.tool_windows.iter().find(|tool| tool.visible && self.is_active(&tool.id, window, cx));
        match focused.map(|tool| tool.id) {
            Some(layout::PROJECT) => {
                let path = self.project_view.read(cx).selection(cx).into_iter().next()?;
                Some(Target { item: of_path(path, cx), caret: None })
            }
            Some("Commit") => {
                let files = self.commit_view.read(cx).selected_files(cx);
                Some(Target { item: file(files.into_iter().next()?), caret: None })
            }
            Some(layout::STRUCTURE) => {
                let (path, start) = self.structure_view.read(cx).selected_place(cx)?;
                Some(Target { item: file(path), caret: Some(start) })
            }
            Some(layout::BOOKMARKS) => {
                let file = self.bookmarks_view.read(cx).selected_files(cx).into_iter().next()?;
                Some(Target { item: of_path(file, cx), caret: None })
            }
            Some(VCS_TOOL_WINDOW) => {
                let path = self.files_of_vcs_tab(window, cx).into_iter().next()?;
                Some(Target { item: of_path(path, cx), caret: None })
            }
            Some(layout::REPOSITORIES) => {
                let browsers = self.repository_browsers.read(cx);
                let browser = browsers.contents().selected()?.view.read(cx);
                let item = BrowsedItem::new(browser.commit().clone(), browser.selected(cx)?);
                Some(Target { item: Item::Browsed(item), caret: None })
            }
            Some(_) => None,
            None => {
                let editors = self.editors.read(cx);
                if let Some((_, revision)) = editors.active_revision()
                    && let Some(commit) = revision.browsed()
                {
                    let path = revision.path().strip_prefix(commit.root()).unwrap_or(revision.path()).to_owned();
                    let item =
                        BrowsedItem::new(commit.clone(), FolderEntry { path: crate::git::plain(&path), kind: FolderEntryKind::File });
                    return Some(Target { item: Item::Browsed(item), caret: None });
                }
                if let Some((path, revision)) = editors.active_revision() {
                    let folder = revision.path().parent().and_then(MachinePath::file_name).unwrap_or_default();
                    let item = RevisionItem {
                        path: path.to_owned(),
                        name: revision.name().into(),
                        folder: folder.to_string_lossy().into_owned().into(),
                        icon: crate::file_type::file_icon_for(revision.path()),
                    };
                    return Some(Target { item: Item::Revision(item.into()), caret: None });
                }
                if let Some(log) = editors.active_log() {
                    return Some(Target { item: Item::Log(log.into()), caret: None });
                }
                let shown = editors.active_file(cx)?;
                let path = self.root.join(&shown.path);
                let caret = editors.active_path().and_then(|_| editors.cached_editor(&path)).map(|editor| editor.read(cx).caret_offset());
                Some(Target { item: Item::File { path, icon: shown.icon, local: shown.local }, caret })
            }
        }
    }

    fn nav_bar_event(&mut self, _: &Entity<NavBar>, event: &NavBarEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            NavBarEvent::Navigate(item) => self.go_to_nav_bar_item(item, window, cx),
            NavBarEvent::FocusEditor => self.editors.update(cx, |editors, cx| editors.focus_active(window, cx)),
            NavBarEvent::Left => {}
        }
    }

    fn nav_bar_menu(&self, item: &Item, info: FileInfo, cx: &App) -> Vec<jolt_ui::popup_menu::MenuEntry> {
        let context = self.file_context(item.path().to_owned(), info, cx);
        let mut entries = context_menus::nav_bar_menu(&context, item.symbol().is_some(), cx);
        self.present_fetch(&mut entries, cx);
        entries
    }

    fn perform_on_nav_bar_item(&mut self, id: &str, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let path = item.path().to_owned();
        match id {
            // `EditSourceAction`.
            "EditSource" => self.go_to_nav_bar_item(&item, window, cx),
            // The item alone, whatever the Project view's selection is.
            "$Delete" => self.confirm_delete(vec![path], window, cx),
            "CopyReferencePopupGroup" | crate::file_path_popup::ACTION => {
                let place = PopupPlace::at(self.nav_bar.read(cx).popup_location().unwrap_or_default());
                self.show_file_popup(id, &FileContext::of(&path), place, window, cx);
            }
            _ => self.perform_with_info(id, path, Vec::new(), window, cx),
        }
    }

    /// `NavBarItem.navigationRequest`.
    fn go_to_nav_bar_item(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        match (item, item.symbol()) {
            (Item::Folder(path), _) => self.select_in_project(path, window, cx),
            (Item::Browsed(browsed), _) if browsed.is_folder() => {}
            (Item::Log(_), _) => self.editors.update(cx, |editors, cx| editors.focus_active(window, cx)),
            (Item::Browsed(browsed), _) => {
                let (commit, path) = (browsed.commit.clone(), browsed.entry.path.clone());
                self.editors.update(cx, |editors, cx| editors.open_browsed(commit, vec![path.into()], window, cx));
            }
            (item, Some(symbol)) => {
                let (path, start) = (item.path().to_owned(), symbol.start);
                self.editors.update(cx, |editors, cx| editors.navigate_to(path, start, true, window, cx))
            }
            (item, None) => self.open_file(item.path().to_owned(), window, cx),
        }
    }

    /// The file or folder selected in the bar while that has the focus (`NavBarBgtDataRule`).
    pub(super) fn nav_bar_selection(&self, window: &Window, cx: &App) -> Option<MachinePathBuf> {
        let bar = self.nav_bar.read(cx);
        let item = bar.focus_handle(cx).is_focused(window).then(|| bar.selection(cx)).flatten()?;
        (item.symbol().is_none() && !matches!(item, Item::Log(_))).then(|| item.path().to_owned())
    }

    /// `ShowNavBarAction`.
    pub(super) fn show_nav_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if place(cx).is_some() {
            return self.nav_bar.update(cx, |bar, cx| bar.select_tail(window, cx));
        }
        // `showHint`, a hint shown as a popup.
        let bar = NavBar::floating(&self.nav_bar, cx);
        cx.subscribe_in(&bar, window, Self::nav_bar_event).detach();
        let size = bar.read(cx).size(window, cx);
        let border = jolt_ui::popup_window::default_content_border(cx);
        let origin = window.bounds().origin + self.floating_nav_bar_place(size, window, cx);
        let origin = jolt_ui::popup_window::fitted(jolt_ui::popup_window::shown_at(origin, border), size, window, cx);
        let popup = jolt_ui::component_popup::ComponentPopup {
            bounds: gpui::Bounds::new(origin, size.map(px)),
            stays_when_inactive: false,
            dismissed: || NavBarEvent::Left,
            closes: |_| true,
        };
        jolt_ui::component_popup::show(bar, popup, window, cx);
    }

    /// `showEditorHint`: a quarter of the editor's height over its middle. `showNonEditorHint`: where a popup of the view goes.
    fn floating_nav_bar_place(&self, size: gpui::Size<f32>, window: &Window, cx: &App) -> gpui::Point<Pixels> {
        let editors = self.editors.read(cx);
        let editor = editors.active_path().and_then(|path| editors.cached_editor(&self.root.join(path)));
        if self.is_active(layout::PROJECT, window, cx)
            && let Some(place) = self.project_view.read(cx).popup_location(cx)
        {
            return place;
        }
        let shown = editor.map_or(gpui::Bounds::new(Default::default(), window.viewport_size()), |editor| editor.read(cx).text_bounds(cx));
        // `UIUtil.getCenterPoint`.
        let middle = |start: Pixels, room: Pixels, size: f32| start + px(((f32::from(room) - size) / 2.).trunc());
        let y = middle(shown.top(), shown.size.height, size.height) - px((f32::from(shown.size.height) / 4.).trunc());
        gpui::point(middle(shown.left(), shown.size.width, size.width), y)
    }
}
