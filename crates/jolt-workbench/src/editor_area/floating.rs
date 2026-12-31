// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/docking/impl/DockWindow.kt
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowLeftToolbar.kt
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowRightToolbar.kt
// - platform/platform-impl/src/com/intellij/ide/actions/EditSourceInNewWindowAction.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorTabbedContainer.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/DockableEditorTabbedContainer.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileEditorManagerImpl.kt

use super::*;
use crate::bookmarks::{Bookmark, BookmarkContext};
use crate::context_menus::FileInfo;
use gpui::{AsyncWindowContext, TitlebarOptions, WeakEntity, WindowBounds, WindowOptions};

/// A satellite is a view on the project's file state. Saving, conflict
/// resolution, and crash recovery stay with the original editor area.
pub(super) struct Satellite {
    owner: WeakEntity<EditorArea>,
    side: usize,
    source: usize,
    title: SharedString,
    status_bar: Entity<crate::status_bar::StatusBar>,
}

impl Satellite {
    fn perform(&mut self, event: &jolt_ui::PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.side;
        let _ = self.owner.update(cx, |area, cx| {
            let Some(i) = area.selected(side) else { return };
            match event.id.as_ref() {
                "CloseContent" | "CloseAllEditors" => {
                    area.close_floating(side, window, cx);
                }
                "CloseAllUnmodifiedEditors" => area.close_unmodified(Some(side), window, cx),
                "ReopenClosedTab" => area.reopen_closed_in(side, window, cx),
                "BookmarkOpenTabs" => {
                    area.navigation_action(&event.id, window, cx);
                }
                "SaveAll" => {
                    area.save_all(SaveReason::Asked, window, cx);
                }
                "SaveDocument" => {
                    let path = area.tabs[i].path.clone();
                    area.save_again(&path, window, cx);
                }
                "ChangeFileEncodingAction" => area.show_encodings_of_window(None, window, cx),
                "PinActiveEditorTab" | "ConfigureEditorTabs" => {
                    area.tab_action(&event.id, i, window, cx);
                }
                "MoveEditorToOppositeTabGroup" => area.dock(side, self.source, cx),
                "GotoLine"
                | "GotoCustomRegion"
                | "PasteMultiple"
                | "RevealIn"
                | crate::context_menus::OPEN_IN_TERMINAL
                | crate::file_path_popup::ACTION
                | "OpenInAssociatedApplication"
                | "CopyReference"
                | "$SearchWeb" => area.perform(event, window, cx),
                id if crate::bookmarks::is_action(id) => area.perform(event, window, cx),
                id => {
                    if !area.go_to_bookmark_action(id, window, cx) {
                        cx.propagate()
                    }
                }
            }
        });
    }
}
impl Render for Satellite {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let side = self.side;
        let source = self.source;
        let frame = self.owner.upgrade().and_then(|owner| {
            owner.update(cx, |area, cx| {
                let i = area.selected(side)?;
                area.prepare_groups(cx);
                let title = area.tab_title(i, cx);
                if self.title != title {
                    self.title = title;
                    window.set_window_title(&self.title);
                }
                let blocker = jolt_ui::dialog::input_blocker(window, cx);
                let theme = cx.theme();
                // DockWindow.centerPanel uses BorderLayout(0, 2) with the empty north panel.
                // ToolWindowLeftToolbar and ToolWindowRightToolbar.createBorder:
                // empty toolbars still have a one-pixel custom line facing the editor.
                let border = theme.color_chain(&["ToolWindow.borderColor", "Borders.color"], 0x393B40);
                let widgets = area.status_widgets(Some(side), cx);
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .size_full()
                        .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
                        .text_size(theme.ui_font_size)
                        .text_color(jolt_ui::current_theme::window::foreground(theme))
                        .bg(editor_tabs::background(theme))
                        .pt(px(2.))
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .relative()
                                .border_x_1()
                                .border_color(border)
                                .bg(jolt_ui::current_theme::window::background(theme))
                                .child(div().size_full().bg(editor_tabs::background(theme)).child(area.pane(side, window, cx))),
                        )
                        .child(crate::status_bar::render(None, widgets, &owner, None, &self.status_bar, window, cx))
                        .children(area.context_menu.render(window))
                        .children(blocker)
                        .child(tab_drag::listener(cx.weak_entity(), Some(source))),
                )
            })
        });
        if frame.is_none() {
            window.defer(cx, |window, _| window.remove_window());
        }
        let header = jolt_ui::window_header::titled(self.title.clone(), true, window, cx);
        let resize = jolt_ui::window_header::resize_handler(Default::default(), window, cx);
        let theme = cx.theme();
        div()
            .size_full()
            .overflow_hidden()
            .on_action(cx.listener(Self::perform))
            .flex()
            .flex_col()
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .map(|frame| jolt_ui::window_header::bordered(frame, window, cx))
            .children(header)
            .child(div().flex_1().min_h_0().children(frame))
            .children(resize)
    }
}

/// `WeakEntity::update_in` in the window that `cx` is of. That one takes the window that drew the area last, which may be any
/// of those that its tabs were moved to.
pub(super) fn update_here<R>(
    area: &WeakEntity<EditorArea>,
    cx: &mut AsyncWindowContext,
    update: impl FnOnce(&mut EditorArea, &mut Window, &mut Context<EditorArea>) -> R,
) -> gpui::Result<R> {
    cx.update(|window, cx| area.update(cx, |area, cx| update(area, window, cx)))?
}

impl EditorArea {
    pub(super) fn floating_side(&self, window: &Window) -> Option<usize> {
        self.groups.floating.iter().find_map(|(&side, &handle)| (handle == window.window_handle()).then_some(side))
    }
    /// Brings a tab to the front, or the window that it was moved to.
    pub(super) fn show_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.groups.floating.get(&self.tabs[index].side) {
            Some(own) => _ = own.update(cx, |_, window, _| window.activate_window()),
            None => self.activate(index, window, cx),
        }
    }
    pub(super) fn window_index(&self, window: &Window) -> Option<usize> {
        match self.floating_side(window) {
            Some(side) => self.selected(side),
            None => self.active,
        }
    }
    pub(super) fn focus_side(&self, side: usize, window: &mut Window, cx: &mut App) {
        if let Some(i) = self.selected(side) {
            let tab = &self.tabs[i];
            if let TabContent::Editor(editor) = tab.mirrors.get(&side).unwrap_or(&tab.content) {
                window.focus(&editor.focus_handle(cx), cx);
            }
        }
    }
    // DockWindow.installListeners closes the container's editors on native
    // close. A failed save keeps the frame and document alive.
    /// Whether the window can close now. It is closed later once a text that isn't saved is.
    pub(super) fn close_floating(&mut self, side: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(i) = self.selected(side) else { return true };
        if self.tabs[i].mirrors.is_empty() {
            let path = self.tabs[i].path.clone();
            return crate::closing::closes_after(window, |close, window| {
                self.once_saved(path.clone(), window, cx, move |this, is_saved, window, cx| {
                    if is_saved {
                        if let Some(i) = this.tabs.iter().position(|tab| tab.path == path) {
                            this.close(i, cx);
                        }
                        this.groups.floating.remove(&side);
                    }
                    close(is_saved, window);
                });
            });
        }
        self.remove_view(i, side);
        self.normalize_groups();
        cx.notify();
        self.groups.floating.remove(&side);
        true
    }
    pub(super) fn dock(&mut self, side: usize, source: usize, cx: &mut Context<Self>) {
        let Some(i) = self.selected(side) else { return };
        self.groups.floating.remove(&side);
        let dest = self.groups.in_place_of(source);
        self.choose_side(i, side);
        self.move_to_group(i, dest, cx);
        self.select_group(i);
        self.normalize_groups();
        cx.notify();
    }
    /// Where a popup of tab `index`'s menu goes, the menu having been asked for at `position`: the
    /// middle of the tab's visible part (`PopupFactoryImpl.guessBestPopupLocation` for the
    /// `TabLabel`).
    pub(crate) fn tab_popup_location(&self, index: usize, position: gpui::Point<Pixels>) -> gpui::Point<Pixels> {
        let bounds = self.tab_bounds.borrow();
        let tab = bounds.iter().find(|((tab, _), bounds)| *tab == index && bounds.contains(&position));
        tab.map_or(position, |(_, bounds)| bounds.origin + gpui::point((bounds.size.width / 2.).floor(), (bounds.size.height / 2.).floor()))
    }
    pub(super) fn tab_popup(&mut self, index: usize, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(side) = self.floating_side(window) else {
            cx.emit(EditorAreaEvent::TabContextMenu { index, position });
            return;
        };
        let info = self.info_at(index, cx);
        let show = move |this: &mut Self, info: FileInfo, window: &mut Window, cx: &mut Context<Self>| {
            this.show_floating_tab_menu(side, index, info, position, window, cx);
        };
        ContextMenu::fill(self, |this| &mut this.context_menu, info, position, show, window, cx);
    }

    fn show_floating_tab_menu(
        &mut self,
        side: usize,
        index: usize,
        info: FileInfo,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(context) = self.tab_context(index, info, cx) else { return };
        let entries = present(crate::context_menus::editor_tab_menu(&context, cx), &|item| {
            match item.id.as_ref() {
                "CloseContent"
                | "CloseAllEditors"
                | "PinActiveEditorTab"
                | "ConfigureEditorTabs"
                | "RevealIn"
                | crate::context_menus::OPEN_IN_TERMINAL
                | crate::file_path_popup::ACTION
                | "OpenInAssociatedApplication"
                | "popup@ExpandableBookmarkContextMenu"
                | "CopyReferencePopupGroup" => {}
                id if crate::bookmarks::is_action(id) => {}
                _ => item.set_enabled(false),
            }
            true
        });
        ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            entries,
            position,
            move |area, id, window, cx| {
                if area.selected(side).is_none() {
                    return;
                }
                if id == "CopyReferencePopupGroup" {
                    let position = area.tab_popup_location(index, position);
                    crate::context_menus::show_copy_reference(
                        area,
                        |this| &mut this.context_menu,
                        if context.file.tab_name.is_some() { &[] } else { std::slice::from_ref(&context.file.path) },
                        area.root.clone(),
                        None,
                        position,
                        window,
                        cx,
                    );
                } else if crate::bookmarks::is_action(&id) {
                    let bookmark = Some(BookmarkContext::One(Bookmark::File(context.file.path.clone())));
                    let place = crate::file_path_popup::PopupPlace::at(area.tab_popup_location(index, position));
                    area.perform_on_bookmark(&id, bookmark, None, place, window, cx);
                } else if id == crate::file_path_popup::ACTION {
                    let place = crate::file_path_popup::PopupPlace::at(area.tab_popup_location(index, position));
                    let (path, name) = (&context.file.path, context.file.tab_name.as_ref());
                    crate::file_path_popup::show(area, |this| &mut this.context_menu, path, name, place, window, cx);
                } else {
                    window.dispatch_action(Box::new(jolt_ui::PerformAction { id }), cx);
                }
            },
            window,
            cx,
        );
    }
    pub(super) fn detach(&mut self, index: usize, position: Option<gpui::Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else { return };
        let source = tab.side;
        if !self.groups.layout.contains(source) {
            return;
        }
        let path = tab.path.clone();
        let title = self.tab_title(index, cx);
        // EditorTabbedContainerDragOutDelegate passes the editor window size.
        let preferred = self
            .groups
            .panes
            .get(&source)
            .map(|pane| pane.get().size)
            .filter(|s| s.width > px(0.) && s.height > px(0.))
            .unwrap_or(window.viewport_size());
        let pointer = position.unwrap_or_else(|| Bounds::new(gpui::Point::default(), window.viewport_size()).center());
        let (display_id, bounds) = jolt_ui::drag_image::detached_bounds(window, pointer, preferred, cx);
        let options = WindowOptions {
            display_id,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // `DefaultFrameHeader` on Windows.
            titlebar: Some(TitlebarOptions {
                title: Some(title.clone()),
                appears_transparent: cfg!(target_os = "windows"),
                ..Default::default()
            }),
            ..Default::default()
        };
        self.groups.next += 1;
        let side = self.groups.next;
        let owner = cx.weak_entity();
        let task = cx.open_window(options, move |window, cx| {
            jolt_ui::owned_window::decorate_window_header(window, cx);
            cx.new(|cx: &mut Context<Satellite>| {
                if let Some(area) = owner.upgrade() {
                    // DockWindow.closeIfEmpty runs even when a covered frame
                    // isn't being repainted.
                    cx.observe_in(&area, window, move |_, area, window, cx| {
                        if area.read(cx).selected(side).is_none() {
                            window.remove_window();
                        } else {
                            cx.notify();
                        }
                    })
                    .detach();
                    cx.observe_release_in(&area, window, |_, _, window, _| window.remove_window()).detach();
                    area.update(cx, |area, cx| {
                        let Some(i) = area.tabs.iter().position(|t| t.path == path && t.in_side(source)) else { return };
                        area.choose_side(i, source);
                        area.select_neighbor(i, source, cx);
                        area.move_to_group(i, side, cx);
                        let tab = &mut area.tabs[i];
                        tab.preview = false;
                        if let TabContent::Editor(ed) = &tab.content {
                            window.focus(&ed.focus_handle(cx), cx)
                        }
                        area.groups.floating.insert(side, window.window_handle());
                        let was_active = area.active.take_if(|active| *active == i).is_some();
                        area.normalize_groups();
                        if was_active {
                            let dest = area.groups.in_place_of(source);
                            if let Some(j) = area.selected(dest) {
                                area.choose_side(j, dest);
                                area.select_group(j)
                            }
                        }
                        cx.notify();
                    });
                }
                let weak = owner.clone();
                jolt_ui::window_header::on_close(window, cx, move |window, cx| {
                    weak.update(cx, |area, cx| area.close_floating(side, window, cx)).unwrap_or(true)
                });
                let status_bar = cx.new(crate::status_bar::StatusBar::new);
                cx.observe(&status_bar, |_, _, cx| cx.notify()).detach();
                let bar_focus = status_bar.read(cx).focus.clone();
                cx.subscribe_in(&bar_focus, window, |this: &mut Satellite, _, _: &crate::bar_focus::FocusEditor, window, cx| {
                    _ = this.owner.update(cx, |area, cx| area.focus_active(window, cx));
                })
                .detach();
                Satellite { owner, side, source, title, status_bar }
            })
        });
        cx.spawn(async move |_, _| {
            if let Err(e) = task.await {
                log::error!("Cannot open editor window: {e}");
            }
        })
        .detach();
    }
}
