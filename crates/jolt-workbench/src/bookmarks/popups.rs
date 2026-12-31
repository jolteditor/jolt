// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/ShowLineBookmarksAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/ShowTypeBookmarksAction.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/extensions.kt (registerBookmarkTypeAction)

//! The popups of the bookmarked lines, with a preview, and of the bookmarks with a digit or letter.

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla, IntoElement, Pixels, Point,
    Render, Size, Task, Window, div, prelude::*, px, size,
};
use jolt_ui::ActiveTheme as _;
use jolt_ui::popup_menu::{ContextMenu, MenuEntry};
use jolt_ui::popup_window::{self, PopupCornerType};
use jolt_ui::speed_search::highlight;
use jolt_ui::title_panel::TitlePanel;
use jolt_ui::tree::{CellState, Tree, TreeEvent, TreeLayout, TreeNode, TreeRow, paint_element};
use jolt_ui::window_mouse::{WindowMouse, resize_zones};
use jolt_util::machine_path::MachinePathBuf;

use super::manager::BUNDLE;
use super::model::{Bookmark, BookmarkType};
use super::tree::{NodeId, Row, Rows};
use super::view::{BookmarksView, BookmarksViewEvent};
use crate::editor_area::EditorArea;
use crate::main_menu::message;
use crate::project_view::ProjectView;

/// `setDimensionServiceKey`.
const DIMENSION_KEY: &str = "ShowBookmarks";
/// `JBUI.DialogSizes.large`.
const SIZE: Size<f32> = size(750., 525.);
/// The most that `MyScrollPane.getPreferredSize` lets the signs' popup be wide.
const MOST_WIDTH: f32 = 640.;

pub(crate) enum BookmarksPopupEvent {
    Go(Bookmark),
    /// The popup menu is asked for at a place in the popup.
    ContextMenu(Point<Pixels>),
    /// An action of that menu on the selected files.
    Chosen(gpui::SharedString),
    Closed,
}

/// The sign that a key without modifiers is, which goes to its bookmark (`registerBookmarkTypeAction`).
fn sign_of(stroke: &gpui::Keystroke) -> Option<BookmarkType> {
    let mut key = stroke.key.chars();
    let sign = key.next().filter(|_| key.next().is_none() && !stroke.modifiers.modified())?;
    Some(BookmarkType::get(sign.to_ascii_uppercase())).filter(|kind| *kind != BookmarkType::DEFAULT)
}

/// `ShowLineBookmarksAction`'s popup.
pub(crate) struct LineBookmarks {
    root: MachinePathBuf,
    view: Entity<BookmarksView>,
    frame: AnyWindowHandle,
    window: Option<AnyWindowHandle>,
    mouse: Entity<WindowMouse>,
    context_menu: ContextMenu,
    border: Option<Hsla>,
    closed: bool,
    _keys: gpui::Subscription,
}

impl EventEmitter<BookmarksPopupEvent> for LineBookmarks {}

pub(crate) fn show_line_bookmarks(
    root: MachinePathBuf,
    area: &Entity<EditorArea>,
    project_view: &Entity<ProjectView>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<LineBookmarks> {
    let frame = window.window_handle();
    let popup = cx.new(|cx| LineBookmarks::new(root.clone(), area, project_view, frame, window, cx));
    let stored = jolt_settings::window_state::restore(&root, DIMENSION_KEY, window, cx);
    let (display, bounds) = match stored {
        Some((display, bounds)) => (Some(display), bounds),
        None => {
            let origin = popup_window::centered(window.bounds(), SIZE, cx);
            (window.display(cx).map(|display| display.id()), Bounds::new(origin, SIZE.map(px)))
        }
    };
    let options = popup_window::resizable_options(window, bounds, display, gpui::size(0., 0.));
    let owned = popup_window::Owned::by(window);
    let content = popup.clone();
    cx.open_window(options, move |window, cx| {
        popup_window::configure(window, PopupCornerType::RoundedWindow, Some(popup_window::default_border(cx)), cx);
        popup_window::normal_level(window);
        content.update(cx, |this, cx| {
            this.window = Some(window.window_handle());
            popup_window::close_on_focus_lost(owned, window, cx, |_, _| false, |this, cx| this.close(cx));
        });
        let focus = content.focus_handle(cx);
        window.focus(&focus, cx);
        content
    })
    .detach();
    popup
}

impl LineBookmarks {
    fn new(
        root: MachinePathBuf,
        area: &Entity<EditorArea>,
        project_view: &Entity<ProjectView>,
        frame: AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = cx.new(|cx| BookmarksView::new(true, root.clone(), area, project_view, window, cx));
        cx.subscribe(&view, |this, _, event: &BookmarksViewEvent, cx| match event {
            BookmarksViewEvent::Go(bookmark) => cx.emit(BookmarksPopupEvent::Go(bookmark.clone())),
            // `addEditSourceListener`.
            BookmarksViewEvent::EditSource => this.close(cx),
            BookmarksViewEvent::ContextMenu(position) => cx.emit(BookmarksPopupEvent::ContextMenu(*position)),
            // It previews what is selected.
            BookmarksViewEvent::Show { .. } | BookmarksViewEvent::SelectInProject(_) => {}
        })
        .detach();
        let this = cx.weak_entity();
        // The shortcuts registered on the view come before the keymap's actions.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            this.update(cx, |this, cx| {
                if this.window == Some(window.window_handle()) && this.key(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            })
            .ok();
        });
        Self {
            root,
            view,
            frame,
            window: None,
            mouse: cx.new(|_| WindowMouse::default()),
            context_menu: ContextMenu::default(),
            border: popup_window::default_content_border(cx),
            closed: false,
            _keys: keys,
        }
    }

    /// Escape, and the signs while nothing is searched for. Returns whether `stroke` is one of them.
    fn key(&mut self, stroke: &gpui::Keystroke, window: &Window, cx: &mut Context<Self>) -> bool {
        if self.context_menu.is_open() {
            return false;
        }
        // `AbstractPopup.dispatchKeyEvent`: whatever has the focus, and also while the tree is searched.
        if stroke.key == "escape" && !stroke.modifiers.modified() {
            self.close(cx);
            return true;
        }
        // Registered on the view, so also from its preview.
        let view = self.view.read(cx);
        if view.tree.read(cx).is_searching() && view.focus_handle(cx).is_focused(window) {
            return false;
        }
        let bookmark = sign_of(stroke).and_then(|sign| view.manager().read(cx).bookmarks().with_sign(sign).cloned());
        let Some(bookmark) = bookmark else { return false };
        self.close(cx);
        cx.emit(BookmarksPopupEvent::Go(bookmark));
        true
    }

    pub(crate) fn view(&self) -> &Entity<BookmarksView> {
        &self.view
    }

    /// Shows the popup menu in the popup.
    pub(crate) fn show_menu(&mut self, entries: Task<Vec<MenuEntry>>, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (Some(own), this) = (self.window, cx.weak_entity()) else { return };
        let choose = |this: &mut Self, id: gpui::SharedString, window: &mut Window, cx: &mut Context<Self>| {
            if !this.view.update(cx, |view, cx| view.perform(&id, window, cx)) {
                cx.emit(BookmarksPopupEvent::Chosen(id));
            }
        };
        let show = move |this: &mut Self, entries, window: &mut Window, cx: &mut Context<Self>| {
            ContextMenu::show(this, |this| &mut this.context_menu, entries, position, choose, window, cx);
        };
        cx.defer(move |cx| {
            own.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    ContextMenu::fill(this, |this| &mut this.context_menu, entries, position, show, window, cx);
                })
                .ok()
            })
            .ok();
        });
    }

    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        cx.emit(BookmarksPopupEvent::Closed);
        let (window, frame, root) = (self.window.take(), self.frame, self.root.clone());
        let Some(window) = window else { return };
        cx.defer(move |cx| {
            frame
                .update(cx, |_, frame, cx| {
                    window.update(cx, |_, window, cx| jolt_settings::window_state::store(&root, DIMENSION_KEY, window, frame, cx)).ok()
                })
                .ok();
            window.update(cx, |_, window, _| window.remove_window()).ok();
        });
    }
}

impl Focusable for LineBookmarks {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view.focus_handle(cx)
    }
}

impl Render for LineBookmarks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(window.viewport_size().width) - 2. * popup_window::border_inset(self.border);
        let title = TitlePanel::new(message(BUNDLE, "popup.title.bookmarks", &[], cx), true).active(window.is_window_active());
        let title = title.render(width, window, cx);
        let this = cx.weak_entity();
        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .child(popup_window::moved_by_title(title.flex_none(), move |_, cx| _ = this.update(cx, |this, cx| this.close(cx))))
            .child(div().flex_1().min_h_0().child(self.view.clone()));
        div()
            .size_full()
            .relative()
            .font(jolt_ui::fonts::ui_font(&cx.theme().ui_font_family))
            .text_size(cx.theme().ui_font_size)
            .child(popup_window::bordered(self.border, content))
            .children(self.context_menu.render(window))
            .child(resize_zones(&self.mouse, gpui::size(0., 0.)))
    }
}

/// `ShowTypeBookmarksAction`'s popup: the bookmarks with a sign, in the signs' order.
pub(crate) struct SignBookmarks {
    title: gpui::SharedString,
    tree: Entity<Tree<NodeId>>,
    signs: Vec<(BookmarkType, Bookmark)>,
}

impl EventEmitter<BookmarksPopupEvent> for SignBookmarks {}

pub(crate) fn show_sign_bookmarks(
    root: MachinePathBuf,
    area: &Entity<EditorArea>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<SignBookmarks>> {
    let manager = area.read(cx).bookmarks().clone();
    let model = manager.read(cx).bookmarks();
    let signs: Vec<_> = BookmarkType::all_signs().filter_map(|sign| Some((sign, model.with_sign(sign)?.clone()))).collect();
    if signs.is_empty() {
        return None;
    }
    // `firstGroupWithDescription`.
    let nodes = signs.iter().filter_map(|(_, bookmark)| {
        let groups = model.groups_of(bookmark);
        let described = groups.iter().find(|group| model.description(**group, bookmark).is_some()).or(groups.first())?;
        Some(TreeNode::leaf(NodeId::Bookmark(*described, bookmark.clone())))
    });
    let nodes: Vec<_> = nodes.collect();
    let rows = Rows { root, manager: manager.clone(), area: area.downgrade(), is_popup: true };
    let first = nodes.first().map(|node| node.id.clone());
    let tree = cx.new(|cx| {
        let (painted, measured, colored) = (rows.clone(), rows.clone(), rows.clone());
        let renderer = move |row: &TreeRow<NodeId>, state: CellState, _: &mut Window, cx: &mut App| {
            let Row { cell, main } = painted.row(&row.id, state.row_height, cx);
            paint_element(highlight(cell, main, state.speed_search.as_deref()))
        };
        let mut tree = Tree::new(TreeLayout::from_theme(cx), renderer, cx).root_handles(false);
        // No bar below it (`HORIZONTAL_SCROLLBAR_NEVER`).
        tree.set_shrinking_rows(move |row, window, cx| measured.row(&row.id, 0., cx).cell.preferred_width(window, cx));
        tree.set_row_background(move |id, cx| colored.background(id, cx));
        tree.set_enter_rows(|_| true);
        tree.set_roots(nodes, cx);
        tree.select(first, cx);
        tree
    });
    let title = message(BUNDLE, "popup.title.type.bookmarks", &[], cx);
    let popup = cx.new(|cx| {
        cx.subscribe(&tree, |this: &mut SignBookmarks, _, event: &TreeEvent<NodeId>, cx| {
            if let TreeEvent::Entered(id) | TreeEvent::Activated(id) = event {
                this.go(id.bookmark().cloned(), cx);
            }
        })
        .detach();
        SignBookmarks { title: title.into(), tree, signs }
    });
    let border = popup_window::default_content_border(cx);
    let content = popup.read(cx).size(window, cx);
    let size = content.map(|side| side + 2. * popup_window::border_inset(border));
    let origin = popup_window::centered(window.bounds(), size, cx);
    let shown = jolt_ui::component_popup::ComponentPopup {
        bounds: Bounds::new(origin, size.map(px)),
        stays_when_inactive: false,
        dismissed: || BookmarksPopupEvent::Closed,
        closes: |event| matches!(event, BookmarksPopupEvent::Closed),
    };
    jolt_ui::component_popup::show(popup.clone(), shown, window, cx);
    Some(popup)
}

impl SignBookmarks {
    fn go(&mut self, bookmark: Option<Bookmark>, cx: &mut Context<Self>) {
        cx.emit(BookmarksPopupEvent::Closed);
        if let Some(bookmark) = bookmark {
            cx.emit(BookmarksPopupEvent::Go(bookmark));
        }
    }

    fn size(&self, window: &Window, cx: &App) -> Size<f32> {
        let tree = self.tree.read(cx).preferred_size(self.signs.len(), window, cx);
        let title = TitlePanel::new(self.title.clone(), true).preferred_width(window, cx);
        size(tree.width.min(MOST_WIDTH).max(title), TitlePanel::height(cx) + tree.height)
    }
}

impl Focusable for SignBookmarks {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

impl Render for SignBookmarks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = popup_window::default_content_border(cx);
        let width = f32::from(window.viewport_size().width) - 2. * popup_window::border_inset(border);
        let title = TitlePanel::new(self.title.clone(), true).active(window.is_window_active()).render(width, window, cx);
        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                let stroke = &event.keystroke;
                if stroke.key == "escape" && !stroke.modifiers.modified() {
                    cx.emit(BookmarksPopupEvent::Closed);
                } else if let Some(sign) = sign_of(stroke)
                    && let Some((_, bookmark)) = this.signs.iter().find(|(own, _)| *own == sign)
                {
                    this.go(Some(bookmark.clone()), cx);
                } else {
                    return;
                }
                cx.stop_propagation();
            }))
            .child(title.flex_none())
            .child(div().flex_1().min_h_0().bg(jolt_ui::current_theme::tree::background(cx.theme())).child(self.tree.clone()));
        popup_window::bordered(border, content).font(jolt_ui::fonts::ui_font(&cx.theme().ui_font_family)).text_size(cx.theme().ui_font_size)
    }
}
