// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/navbar/frontend/src/ui/NewNavBarPanel.kt
// - platform/navbar/frontend/src/ui/NavBarItemComponent.kt
// - platform/navbar/frontend/src/ui/AbstractNavBarUI.java (paintHighlight)
// - platform/navbar/frontend/src/ui/popup.kt
// - platform/navbar/frontend/src/ui/NavBarPopupListCellRenderer.kt
// - platform/navbar/frontend/src/ui/NavBarListWrapper.java
// - platform/navbar/frontend/src/ui/ui.kt
// - platform/navbar/frontend/src/ui/NavBarBorder.java
// - platform/navbar/frontend/src/ui/NavBarDialogFocusListener.kt
// - platform/navbar/frontend/src/ui/FloatingModeHelper.kt
// - platform/navbar/frontend/src/vm/impl/NavBarVmImpl.kt
// - platform/navbar/frontend/src/actions/NavBarActions.java
// - platform/navbar/frontend/src/NavBarRootPaneExtension.kt (the scroll pane)

//! The navigation bar: the folders, the file and the symbols around the caret, each opening a list of what is in it.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, WeakEntity, Window, canvas, div, point, px,
};
use jolt_ui::current_theme::status_bar::{self as look, Breadcrumb};
use jolt_ui::icons::{general, nodes};
use jolt_ui::list_popup::{Cells, ListEntry, ListItem, ListPopup, ListPopupEvent, ListStyle, PopupWindow, RowMenu};
use jolt_ui::popup_menu::{ActionKeystrokes, ContextMenu};
use jolt_ui::scrollbar::TabsScrollBar;
use jolt_ui::text_metrics::java_text_width;
use jolt_ui::{ActiveTheme as _, FontMetrics, Insets, icon};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::context_menus::FileInfo;
use crate::language_servers::LanguageServers;
use crate::project_files::Reader;
use crate::status_bar::{font, text_at_baseline};
use crate::workers;

mod items;

pub(crate) use items::{BrowsedItem, Item, LogItem, RevisionItem, file};
use items::{Expanded, Members};
#[cfg(test)]
pub(crate) use items::{children, trail};

const ICON: i32 = 16;
/// `NavBarItemComponent.iconTextGap`.
const ICON_TEXT_GAP: f32 = 4.;
/// `AbstractNavBarUI.paintHighlight`'s arc.
const HIGHLIGHT_ARC: f32 = 4.;
/// `navBarPopupOffset`: a popup starts this far before its item, but for the first one's.
const POPUP_OFFSET: f32 = 5.;
/// `navBarPopupList`'s border.
const LIST_BORDER: f32 = 5.;
/// `navBarPopupItemInsets`' sides.
const POPUP_ITEM_INSET: f32 = 2.;
/// `NavBarListWrapper.MAX_SIZE`.
const MAX_ROWS: usize = 20;
/// The actions of `NavbarPopupMenu` that a popup's keys run on its selected item.
const FILE_ACTIONS: [&str; 8] = ["$Cut", "$Copy", "$Paste", "EditSource", "RenameElement", "CopyElement", "Move", "$Delete"];
/// How long after an edit a file's symbols are asked for again.
const MEMBERS_DELAY: Duration = Duration::from_millis(300);

/// How many seconds after no answer to ask again, each time.
const RETRY_DELAYS: [u64; 6] = [1, 2, 4, 8, 16, 32];

pub(crate) enum NavBarEvent {
    /// `NavBarVm.activationRequests`: goes to an item.
    Navigate(Item),
    /// Escape on the bar (`ACTIVATE_EDITOR_ON_ESCAPE_HANDLER`).
    FocusEditor,
    /// The floating bar has lost the focus.
    Left,
}

/// Where a bar is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// Under the main toolbar (`NavBarLocation.TOP`).
    Top,
    /// In the status bar (`NavBarLocation.BOTTOM`).
    Bottom,
    /// In a popup, where the frame shows none (`NewNavBarPanel.isFloating`).
    Floating,
}

/// The measures of a bar's items (`NavBarItemComponent.getPreferredSize`).
struct Measures {
    font: gpui::Font,
    font_size: Pixels,
    metrics: FontMetrics,
    /// Around the items (`NavBarBorder`, `wrapNavbarPanel`).
    insets: Insets,
    /// `navBarItemPadding`.
    padding: Insets,
    /// `navBarItemInsets`.
    ipad: Insets,
    chevron_inset: i32,
}

impl Measures {
    fn of(place: Place, cx: &gpui::App) -> Self {
        let (font_size, metrics) = font(cx);
        let theme = cx.theme();
        let insets = |key: &str, usual: Insets| theme.defaults().insets(key).unwrap_or(usual);
        Self {
            font: jolt_ui::fonts::ui_font(&theme.ui_font_family),
            font_size,
            metrics,
            insets: match place {
                Place::Top => insets("NavBar.Breadcrumbs.itemInsets", Insets::new(4, 2, 4, 2)),
                Place::Bottom => insets("StatusBar.Breadcrumbs.navBarInsets", Insets::new(3, 0, 4, 4)),
                Place::Floating => insets("StatusBar.Breadcrumbs.floatingToolbarInsets", Insets::new(8, 12, 8, 12)),
            },
            padding: match place {
                Place::Floating => insets("StatusBar.Breadcrumbs.floatingItemInsets", Insets::all(1)),
                _ => insets("StatusBar.Breadcrumbs.itemInsets", Insets::all(0)),
            },
            ipad: insets("StatusBar.Breadcrumbs.itemBackgroundInsets", Insets::new(2, 4, 2, 4)),
            chevron_inset: theme.int("StatusBar.Breadcrumbs.chevronInset", 0),
        }
    }

    /// An item's height within its padding (`SimpleColoredComponent.computePreferredHeight`): the `ipad` and the larger of
    /// the icon and the font's height.
    fn item_height(&self) -> i32 {
        self.ipad.top + self.ipad.bottom + ICON.max(self.metrics.height)
    }

    fn height(&self) -> f32 {
        (self.insets.top + self.insets.bottom + self.padding.top + self.padding.bottom + self.item_height()) as f32
    }

    /// `SimpleColoredComponent.computePreferredSize` rounds up.
    fn text_width(&self, text: &str, window: &Window) -> f32 {
        java_text_width(text, &self.font, self.font_size, window).ceil()
    }
}

/// What the view with the focus is about.
pub(crate) struct Target {
    pub item: Item,
    /// Where in the file.
    pub caret: Option<usize>,
}

/// The popup menu of an item in a popup: its entries, given what git has of its file, and what runs the chosen one.
pub(crate) type ItemMenu =
    (Rc<dyn Fn(&Item, &FileInfo, &mut gpui::App) -> Vec<jolt_ui::popup_menu::MenuEntry>>, Rc<dyn Fn(Item, SharedString, &mut gpui::App)>);

/// The list of what is in an item, once the item is laid out (`NavBarPopupVm`).
struct Pending {
    index: usize,
    children: Vec<Item>,
    selected: usize,
}

struct Popup {
    children: Vec<Item>,
    list: WeakEntity<ListPopup>,
    /// Which of the popups it is: one that closes after the next has opened says nothing.
    number: usize,
    _window: PopupWindow,
}

/// What a file declares, as of a version of its text.
struct Declared {
    path: MachinePathBuf,
    version: Option<i32>,
    members: Option<Rc<Members>>,
}

pub(crate) struct NavBar {
    root: MachinePathBuf,
    place: Place,
    servers: Entity<LanguageServers>,
    menu: ItemMenu,
    context_menu: ContextMenu,
    items: Vec<Item>,
    /// What the bar followed last: it goes elsewhere through its popups, and stays there until this changes.
    followed: Vec<Item>,
    selected: Option<usize>,
    hovered: Option<usize>,
    pending: Option<Pending>,
    popup: Option<Popup>,
    popups: usize,
    declared: Option<Declared>,
    request: Option<Task<()>>,
    /// Finds out what is in an item.
    listing: Option<Task<()>>,
    /// Where the items are in the window, their chevrons included.
    bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    scroll: ScrollHandle,
    scroll_bar: TabsScrollBar,
    focus_handle: FocusHandle,
}

impl EventEmitter<NavBarEvent> for NavBar {}

impl Focusable for NavBar {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl NavBar {
    pub fn new(root: MachinePathBuf, servers: Entity<LanguageServers>, menu: ItemMenu, cx: &mut Context<Self>) -> Self {
        let scroll = ScrollHandle::new();
        Self {
            place: Place::Bottom,
            servers,
            menu,
            context_menu: Default::default(),
            items: vec![Item::Folder(root.clone())],
            root,
            followed: Vec::new(),
            selected: None,
            hovered: None,
            pending: None,
            popup: None,
            popups: 0,
            declared: None,
            request: None,
            listing: None,
            bounds: Rc::default(),
            scroll_bar: TabsScrollBar::thin(&scroll, true, cx),
            scroll,
            focus_handle: cx.focus_handle(),
        }
    }

    /// The bar that shows in a popup, about what `bar` is about (`WorkspaceNavBarService.showFloatingNavbar`).
    pub fn floating(bar: &Entity<Self>, cx: &mut gpui::App) -> Entity<Self> {
        let of = bar.read(cx);
        let (root, servers, menu, items) = (of.root.clone(), of.servers.clone(), of.menu.clone(), of.items.clone());
        let declared = of.declared.as_ref().map(|of| Declared { path: of.path.clone(), version: of.version, members: of.members.clone() });
        cx.new(|cx| {
            let mut bar =
                Self { place: Place::Floating, selected: Some(tail(&items)), items, declared, ..Self::new(root, servers, menu, cx) };
            bar.show_popup(cx);
            bar
        })
    }

    pub fn set_place(&mut self, place: Place, cx: &mut Context<Self>) {
        if self.place != place {
            self.place = place;
            // `updateScrollBarFlippedState`.
            self.scroll_bar = TabsScrollBar::thin(&self.scroll, place == Place::Bottom, cx);
            cx.notify();
        }
    }

    /// `NavBarDialogFocusListener`: the bar follows nothing while it has the focus, so that goes to the editor after a dialog
    /// which has changed something.
    pub fn watch_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_activation(window, |this, window, cx| {
            let completed = jolt_ui::dialog::take_completed();
            if completed && window.is_window_active() && this.focus_handle.is_focused(window) {
                cx.emit(NavBarEvent::FocusEditor);
            }
        })
        .detach();
    }

    /// The bar's height in the frame.
    pub fn height(place: Place, cx: &gpui::App) -> f32 {
        Measures::of(place, cx).height()
    }

    /// The bar's preferred size, as wide as all its items.
    pub fn size(&self, window: &Window, cx: &gpui::App) -> gpui::Size<f32> {
        let measures = Measures::of(self.place, cx);
        let own = measures.padding.left + measures.padding.right + measures.ipad.left + measures.ipad.right;
        let items = (0..self.items.len()).map(|index| {
            let chevron = if index == 0 { 0 } else { ICON + measures.chevron_inset };
            let icon = self.item_icon(index).map_or(0., |(_, size)| size as f32 + ICON_TEXT_GAP);
            (own + chevron) as f32 + icon + measures.text_width(&self.item_text(index), window)
        });
        gpui::size((measures.insets.left + measures.insets.right) as f32 + items.sum::<f32>(), measures.height())
    }

    /// An item's text. The folder of the scratch files has the name that it opens with as a project does.
    fn item_text(&self, index: usize) -> SharedString {
        let item = &self.items[index];
        let is_place = item.is_content_root(&self.root) && crate::scratches::is_place(&self.root);
        if is_place { crate::scratches::PLACE.into() } else { item.text() }
    }

    /// `effectiveIcon`: an item's icon and its size. The last item and those in a file have one.
    fn item_icon(&self, index: usize) -> Option<(&'static str, i32)> {
        match &self.items[index] {
            item if item.is_content_root(&self.root) => Some((nodes::MODULE_8X8, 8)),
            item if item.is_folder() && index + 1 != self.items.len() => None,
            item => Some((item.icon(), ICON)),
        }
    }

    /// Whether the bar is in use: it follows nothing then.
    fn is_engaged(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window) || self.popup.is_some() || self.pending.is_some() || self.context_menu.is_open()
    }

    /// Shows where the focus is (`contextItems`), if it is somewhere the bar can show; `show_members` is whether symbols are
    /// among that.
    pub fn follow(&mut self, target: Option<Target>, show_members: bool, window: &Window, cx: &mut Context<Self>) {
        if self.is_engaged(window) {
            return;
        }
        // `clearSelectionOnFocusMove`.
        if self.selected.take().is_some() {
            cx.notify();
        }
        let Some(Target { item, caret }) = target else { return };
        let members = match (&item, caret) {
            (Item::File { path, local: true, .. }, Some(caret)) if show_members => self.members(path, cx).map(|members| (members, caret)),
            _ => None,
        };
        let trail = items::trail(item, &self.root, members.as_ref().map(|(members, caret)| (members, *caret)));
        // The same items may have moved in their file since.
        let followed = std::mem::replace(&mut self.followed, trail.clone());
        if self.items == followed && followed == trail {
            self.items = trail;
        } else if followed != trail {
            self.items = trail;
            self.hovered = None;
            self.scroll_to_end(cx);
        }
    }

    /// What `path` declares, as far as it is known; asks for it where that is out of date.
    fn members(&mut self, path: &MachinePath, cx: &mut Context<Self>) -> Option<Rc<Members>> {
        let client = self.servers.read(cx).clients_of(path).find(|client| client.finds_file_symbols()).cloned()?;
        let version = client.version(path);
        let known = self.declared.as_ref().filter(|declared| declared.path == path);
        let members = known.and_then(|declared| declared.members.clone());
        if known.is_none_or(|declared| declared.version != version) {
            let delay = if known.is_some() { MEMBERS_DELAY } else { Duration::ZERO };
            self.declared = Some(Declared { path: path.to_owned(), version, members: members.clone() });
            let path = path.to_owned();
            self.request = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                // A server that is still starting has no answer yet.
                let mut waits = RETRY_DELAYS.into_iter();
                let symbols = loop {
                    let Some(answer) = client.file_symbols(&path) else { return };
                    if let Some(symbols) = answer.await {
                        break symbols;
                    }
                    let Some(wait) = waits.next() else { return };
                    cx.background_executor().timer(Duration::from_secs(wait)).await;
                };
                this.update(cx, |this, cx| {
                    if let Some(declared) = this.declared.as_mut().filter(|declared| declared.path == path) {
                        declared.members = Some(Members::new(symbols));
                        // The workbench has it follow again.
                        cx.notify();
                    }
                })
                .ok();
            }));
        }
        members
    }

    fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        self.scroll.scroll_to_item(self.items.len().saturating_sub(1));
        cx.notify();
    }

    /// What tells what is in an item.
    fn children(&self, cx: &mut gpui::App) -> impl AsyncFn(&Item) -> Vec<Item> + 'static {
        let declared = self.declared.as_ref().and_then(|declared| Some((declared.path.clone(), declared.members.clone()?)));
        let reader = Reader::new(&self.root, cx);
        async move |item: &Item| {
            let members = declared.as_ref().filter(|(path, _)| path == item.path()).map(|(_, members)| members);
            items::children(item, &reader, members).await
        }
    }

    /// The selected items (`NavBarVm.selection`): the popup's, or else the bar's.
    pub fn selection(&self, cx: &gpui::App) -> Option<Item> {
        match &self.popup {
            Some(popup) => {
                popup.list.upgrade()?.read(cx).selected_id()?.parse::<usize>().ok().and_then(|at| popup.children.get(at).cloned())
            }
            None => self.items.get(self.selected?).cloned(),
        }
    }

    /// `getBestPopupPosition`: where a popup for the selected item goes, in the window.
    pub fn popup_location(&self) -> Option<Point<Pixels>> {
        self.bounds.borrow().get(self.selected?).map(|item| item.bottom_left())
    }

    /// Performs an action on the popup's selected item.
    fn perform(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let bar = cx.weak_entity();
        // The popup may be the one that is being updated.
        cx.defer(move |cx| {
            let found = bar.read_with(cx, |bar, cx| bar.selection(cx).map(|item| (item, bar.menu.1.clone())));
            if let Ok(Some((item, choose))) = found {
                choose(item, id.into(), cx)
            }
        });
    }

    /// `selectTail(true)`: selects the item before the last, and shows what is in it.
    pub fn select_tail(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select(tail(&self.items), window, cx);
        self.show_popup(cx);
    }

    /// `selectTail(false)`: selects the last item.
    pub fn select_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select(self.items.len().saturating_sub(1), window, cx);
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        self.selected = Some(index);
        self.scroll.scroll_to_item(index);
        cx.notify();
    }

    /// `showPopup`: the popup of the selected item, in place of the one there is. Without anything in it there is none.
    fn show_popup(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected else { return };
        let (item, children) = (self.items[index].clone(), self.children(cx));
        let inside = async move { children(&item).await };
        self.listing = workers::then(inside, self, cx, move |this, children, cx| this.show_popup_with(index, children, cx));
    }

    fn show_popup_with(&mut self, index: usize, children: Vec<Item>, cx: &mut Context<Self>) {
        if self.selected != Some(index) {
            return;
        }
        if children.is_empty() {
            self.pending = None;
            self.close_popup(cx);
            return;
        }
        let next = self.items.get(index + 1);
        let selected = children.iter().position(|child| Some(child) == next).unwrap_or(0);
        self.pending = Some(Pending { index, children, selected });
        cx.notify();
    }

    fn close_popup(&mut self, cx: &mut Context<Self>) {
        if let Some(popup) = self.popup.take() {
            close(popup, cx);
        }
        cx.notify();
    }

    /// `shiftSelectionTo`: an open popup goes along.
    fn shift(&mut self, to: Shift, cx: &mut Context<Self>) {
        let (count, at) = (self.items.len() as isize, self.selected.map_or(-1, |at| at as isize));
        let index = match to {
            Shift::First => 0,
            Shift::Previous => (at - 1).rem_euclid(count),
            Shift::Next => (at + 1).rem_euclid(count),
            Shift::Last => count - 1,
        };
        self.selected = Some(index as usize);
        self.scroll.scroll_to_item(index as usize);
        if self.popup.is_some() {
            self.show_popup(cx);
        }
        cx.notify();
    }

    /// The bar's keys (`NavBarActions`).
    fn key(&mut self, event: &gpui::KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let pressed = |id: &str| ActionKeystrokes::matches(id, &event.keystroke, cx);
        if let Some(shift) = Shift::of(&event.keystroke, cx) {
            self.shift(shift, cx);
        } else if pressed("EditorUp") || pressed("EditorDown") || pressed("EditorEnter") {
            self.show_popup(cx);
        } else if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
            cx.emit(NavBarEvent::FocusEditor);
        } else {
            return;
        }
        cx.stop_propagation();
    }

    /// `ItemPopupHandler`: the item's popup menu.
    fn show_menu(&mut self, index: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.select(index, window, cx);
        let Some(item) = self.items.get(index).cloned() else { return };
        let info = FileInfo::read_in(&self.root, item.path(), cx);
        let show = move |this: &mut Self, info: FileInfo, window: &mut Window, cx: &mut Context<Self>| {
            this.show_menu_with(item, info, position, window, cx);
        };
        ContextMenu::fill(self, |this| &mut this.context_menu, info, position, show, window, cx);
    }

    fn show_menu_with(&mut self, item: Item, info: FileInfo, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let (entries, choose) = self.menu.clone();
        // The workbench may be the one that is being updated.
        let handle = window.window_handle();
        let bar = cx.weak_entity();
        cx.defer(move |cx| {
            let shown = entries(&item, &info, cx);
            let of = item.clone();
            let toggles = jolt_ui::keep_popup::Toggles::new(
                {
                    let (choose, item) = (choose.clone(), item.clone());
                    move |id, cx| choose(item.clone(), id, cx)
                },
                move |cx| Some(entries(&of, &info, cx)),
            );
            let show = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                let choose = move |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
                    let (choose, item) = (choose.clone(), item.clone());
                    cx.defer(move |cx| choose(item, id, cx));
                };
                ContextMenu::show(this, |this| &mut this.context_menu, shown, position, choose, window, cx);
                this.context_menu.set_toggles(toggles, cx);
            };
            handle.update(cx, |_, window, cx| bar.update(cx, |bar, cx| show(bar, window, cx))).ok();
        });
    }

    /// `ItemMouseListener.click`: a press on an item selects it and shows what is in it; the second one goes to it.
    fn clicked(&mut self, index: usize, button: MouseButton, clicks: usize, window: &mut Window, cx: &mut Context<Self>) {
        // The press has focused the bar itself.
        cx.stop_propagation();
        match clicks {
            1 => {
                self.select(index, window, cx);
                self.show_popup(cx);
            }
            2 if button == MouseButton::Left => {
                self.pending = None;
                self.close_popup(cx);
                if let Some(item) = self.items.get(index).cloned() {
                    cx.emit(NavBarEvent::Navigate(item));
                }
            }
            _ => {}
        }
    }

    /// `NewNavBarPanel.showPopup`, once the item it belongs to has its place.
    fn open_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Pending { index, children, selected }) = self.pending.take() else { return };
        let Some(item) = self.bounds.borrow().get(index).copied() else { return };
        let theme = cx.theme();
        let rows = children.iter().enumerate().map(|(at, child)| {
            let color = match child {
                Item::Folder(_) => None,
                _ => crate::file_statuses::FileStatuses::color(child.path(), cx),
            };
            ListEntry::Item(ListItem::new(at.to_string(), child.text()).icon(child.icon()).color(color))
        });
        let focused = Breadcrumb { selected: true, focused: true, ..Default::default() };
        let style = ListStyle {
            max_rows: Some(MAX_ROWS),
            cells: Some(Cells {
                border: LIST_BORDER,
                ipad: POPUP_ITEM_INSET,
                selection_foreground: look::breadcrumb_foreground(theme, focused),
            }),
            // `ListWithFilter`, which keeps its height over a bar at the bottom.
            chooser: true,
            keeps_size: self.place == Place::Bottom,
            empty_text: Some("No matches found"), // message.noMatchesFound
            ..Default::default()
        };
        self.popups += 1;
        let number = self.popups;
        let bar = cx.weak_entity();
        let (rows, row_menu, keys) = (rows.collect(), self.row_menu(&children), bar.clone());
        let on_key = move |keystroke: &gpui::Keystroke, cx: &mut gpui::App| {
            // The list's own come first.
            let plain = matches!(keystroke.key.as_str(), "home" | "end");
            if let Some(shift) = Shift::of(keystroke, cx).filter(|_| !plain) {
                keys.update(cx, |bar, cx| bar.shift(shift, cx)).ok();
                return true;
            }
            // A Backspace takes back what has been typed; IntelliJ's deletes the file (docs/fork-candidates.md).
            let typed = keystroke.key == "backspace" && !keystroke.modifiers.modified();
            let Some(id) = FILE_ACTIONS.iter().find(|id| !typed && ActionKeystrokes::matches(id, keystroke, cx)) else { return false };
            keys.update(cx, |bar, cx| bar.perform(id, cx)).ok();
            true
        };
        let list = cx.new(|cx| {
            let list = ListPopup::new(None, rows, cx).with_style(style).with_speed_search().with_selected(&selected.to_string());
            list.with_row_menu(row_menu).with_on_key(on_key)
        });
        let size = list.read(cx).size_for_window(window, cx);
        let x = item.left() - if index == 0 { px(0.) } else { px(POPUP_OFFSET) };
        // `getItemPopupLocation`: over a bar at the bottom.
        let y = if self.place == Place::Bottom { item.top() - px(size.height) } else { item.bottom() };
        let origin = window.bounds().origin + point(x, y);
        let floating = (self.place == Place::Floating).then(|| window.window_handle());
        let on_close = move |chosen: Option<SharedString>, cx: &mut gpui::App| {
            // The bar's own window has the focus next, not the frame, unless another has taken it.
            if let Some(window) = floating.filter(|_| bar.read_with(cx, |bar, cx| bar.is_shown(number, cx)).unwrap_or(false)) {
                window.update(cx, |_, window, _| window.activate_window()).ok();
            }
            bar.update(cx, |bar, cx| bar.popup_closed(number, chosen, cx)).ok();
        };
        let shown = PopupWindow::open_popup(list.clone(), origin, window, on_close, cx);
        let before = self.popup.replace(Popup { children, list: list.downgrade(), number, _window: shown });
        if let Some(before) = before {
            close(before, cx);
        }
        cx.notify();
    }

    /// Whether `number` is the popup that shows, and the focus hasn't gone elsewhere.
    fn is_shown(&self, number: usize, cx: &gpui::App) -> bool {
        let popup = self.popup.as_ref().filter(|popup| popup.number == number).and_then(|popup| popup.list.upgrade());
        popup.is_some_and(|list| !list.read(cx).is_left())
    }

    fn row_menu(&self, children: &[Item]) -> RowMenu {
        let (entries, choose) = self.menu.clone();
        let (listed, chosen, root) = (children.to_vec(), children.to_vec(), self.root.clone());
        let item = |items: &[Item], id: &SharedString| id.parse::<usize>().ok().and_then(|at| items.get(at).cloned());
        RowMenu {
            entries: Rc::new(move |id, cx| {
                let Some(item) = item(&listed, id) else { return Task::ready(Vec::new()) };
                let (entries, info) = (entries.clone(), FileInfo::read_in(&root, item.path(), cx));
                cx.spawn(async move |cx| {
                    let info = info.await;
                    cx.update(|cx| entries(&item, &info, cx))
                })
            }),
            choose: Rc::new(move |id, action, cx| {
                if let Some(item) = item(&chosen, &id) {
                    choose(item, action, cx)
                }
            }),
        }
    }

    /// `popupLoop`: the chosen item is gone to, or the bar goes on to it and shows what is in it.
    fn popup_closed(&mut self, number: usize, chosen: Option<SharedString>, cx: &mut Context<Self>) {
        let Some(popup) = self.popup.take_if(|popup| popup.number == number) else { return };
        cx.notify();
        let Some(chosen) = chosen.and_then(|id| popup.children.get(id.parse::<usize>().ok()?).cloned()) else { return };
        let children = self.children(cx);
        let expanded = async move { items::auto_expand(chosen, children).await };
        self.listing = workers::then(expanded, self, cx, |this, expanded, cx| this.go_on(expanded, cx));
    }

    fn go_on(&mut self, expanded: Expanded, cx: &mut Context<Self>) {
        match expanded {
            Expanded::Navigate(item) => cx.emit(NavBarEvent::Navigate(item)),
            Expanded::Next { trail, children } => {
                self.items.truncate(self.selected.map_or(0, |at| at + 1));
                self.items.extend(trail);
                let last = self.items.len() - 1;
                self.selected = Some(last);
                self.hovered = None;
                self.pending = Some(Pending { index: last, children, selected: 0 });
                self.scroll_to_end(cx);
            }
        }
    }

    /// The items as text, for the debug port: the selected one in brackets, then those of the popup.
    pub fn describe(&self) -> String {
        let text = |(at, _): (usize, &Item)| {
            if self.selected == Some(at) { format!("[{}]", self.item_text(at)) } else { self.item_text(at).to_string() }
        };
        let items = self.items.iter().enumerate().map(text).collect::<Vec<_>>().join(" > ");
        let children = |popup: &Popup| popup.children.iter().map(|child| child.text().to_string()).collect::<Vec<_>>().join(", ");
        self.popup.as_ref().map_or(items.clone(), |popup| format!("{items}: {}", children(popup)))
    }
}

/// The item `selectTail` selects: the one before the last.
fn tail(items: &[Item]) -> usize {
    items.len().saturating_sub(2)
}

fn close(popup: Popup, cx: &mut Context<NavBar>) {
    cx.defer(move |cx| {
        popup.list.update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed)).ok();
    });
}

/// `NavBarVm.SelectionShift`.
#[derive(Clone, Copy)]
enum Shift {
    First,
    Previous,
    Next,
    Last,
}

impl Shift {
    /// The keys are those of the editor's actions (`use-shortcut-of`).
    fn of(keystroke: &gpui::Keystroke, cx: &gpui::App) -> Option<Self> {
        let keys =
            [("EditorLineStart", Self::First), ("EditorLeft", Self::Previous), ("EditorRight", Self::Next), ("EditorLineEnd", Self::Last)];
        keys.into_iter().find_map(|(id, shift)| ActionKeystrokes::matches(id, keystroke, cx).then_some(shift))
    }
}

impl Render for NavBar {
    /// A row within its insets, its items at their preferred height at its top.
    ///
    /// Each item is a chevron unless it is the first, then `StatusBar.Breadcrumbs.chevronInset`, the icon, `iconTextGap` and
    /// the text, inside the item's `ipad`. Icons and chevrons are centered on its height and the text baseline follows
    /// `getTextBaseLine` within the item less its `ipad`.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let place = self.place;
        let floating = place == Place::Floating;
        if floating {
            // `onSizeChange`.
            let size = self.size(window, cx).map(px);
            if window.viewport_size() != size {
                window.defer(cx, move |window, _| window.resize(size));
            }
        }
        let theme = cx.theme();
        let measures = Measures::of(place, cx);
        let Measures { metrics, insets, padding, ipad, chevron_inset, .. } = &measures;
        let item_height = measures.item_height();
        let baseline = ipad.top + metrics.colored_component_baseline(item_height - ipad.top - ipad.bottom);
        // `isItemFocused`: not while a popup shows.
        let focused = self.popup.is_none() && window.is_window_active() && self.focus_handle.is_focused(window);
        self.bounds.borrow_mut().resize(self.items.len(), Bounds::default());

        let crumbs: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .map(|(index, _)| {
                let state = Breadcrumb { hovered: self.hovered == Some(index), selected: self.selected == Some(index), focused, floating };
                let bounds = self.bounds.clone();
                let crumb = div()
                    .id(("nav-bar-item", index))
                    .relative()
                    .flex()
                    .flex_none()
                    .items_start()
                    .pt(px(padding.top as f32))
                    .pl(px(padding.left as f32))
                    .pb(px(padding.bottom as f32))
                    .pr(px(padding.right as f32))
                    .text_color(look::breadcrumb_foreground(theme, state))
                    .child(canvas(move |at, _, _| bounds.borrow_mut()[index] = at, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                    .when(index > 0, |crumb| {
                        crumb
                            .child(div().flex_none().mt(px(((item_height - ICON) / 2) as f32)).child(icon(general::CHEVRON_RIGHT)))
                            .child(div().flex_none().w(px(*chevron_inset as f32)))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_start()
                            .h(px(item_height as f32))
                            .pl(px(ipad.left as f32))
                            .pr(px(ipad.right as f32))
                            .rounded(px(HIGHLIGHT_ARC / 2.))
                            .when_some(look::breadcrumb_highlight(theme, state), |crumb, color| crumb.bg(color))
                            .when_some(self.item_icon(index), |crumb, (path, size)| {
                                // The 8x8 icon is drawn one pixel below the center.
                                let icon_top = (item_height - size) / 2 + if path == nodes::MODULE_8X8 { 1 } else { 0 };
                                crumb
                                    .child(div().flex_none().mt(px(icon_top as f32)).child(icon(path).size(px(size as f32))))
                                    .child(div().flex_none().w(px(ICON_TEXT_GAP)))
                            })
                            .child(div().flex_none().w(px(measures.text_width(&self.item_text(index), window))).child(text_at_baseline(
                                self.item_text(index),
                                baseline,
                                metrics,
                            ))),
                    )
                    .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                        if *on {
                            this.hovered = Some(index);
                        } else if this.hovered == Some(index) {
                            this.hovered = None;
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.show_menu(index, event.position, window, cx);
                        }),
                    );
                [MouseButton::Left, MouseButton::Middle].into_iter().fold(crumb, |crumb, button| {
                    // Windows acts on the release.
                    if cfg!(target_os = "windows") {
                        crumb.on_mouse_up(
                            button,
                            cx.listener(move |this, event: &MouseUpEvent, window, cx| {
                                this.clicked(index, button, event.click_count, window, cx)
                            }),
                        )
                    } else {
                        crumb.on_mouse_down(
                            button,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                this.clicked(index, button, event.click_count, window, cx)
                            }),
                        )
                    }
                })
            })
            .collect();

        let bar = cx.weak_entity();
        let has_pending = self.pending.is_some();
        // After the items: they have their places when it is laid out.
        let opener = canvas(
            move |_, window, cx| {
                if has_pending {
                    window.defer(cx, move |window, cx| {
                        bar.update(cx, |bar, cx| bar.open_pending(window, cx)).ok();
                    });
                }
            },
            |_, _, _, _| {},
        );
        let row = div()
            .id("nav-bar")
            .relative()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|this, action: &jolt_ui::PerformAction, window, cx| match (this.selected, this.popup_location()) {
                // `ShowPopupMenuAction` at `getBestPopupPosition`.
                (Some(index), Some(position)) if action.id == jolt_ui::SHOW_CONTEXT_MENU => this.show_menu(index, position, window, cx),
                _ => cx.propagate(),
            }))
            .child(
                div().id("nav-bar-items").size_full().flex().items_start().overflow_x_scroll().track_scroll(&self.scroll).children(crumbs),
            )
            .child(opener.absolute().size_0());
        let line = theme.int("NavBar.borderWidth", 1) as f32;
        let line_color = theme.color_or("NavBar.borderColor", 0x515151);
        div()
            .relative()
            .size_full()
            .pt(px(insets.top as f32))
            .pl(px(insets.left as f32))
            .pb(px(insets.bottom as f32))
            .pr(px(insets.right as f32))
            .font(measures.font.clone())
            .text_size(measures.font_size)
            .when(floating, |bar| bar.bg(theme.color_chain(&["StatusBar.Breadcrumbs.floatingBackground", "List.background"], 0x2B2D30)))
            // `NavBarBorder.paintBorder`.
            .when(place == Place::Top && line > 0., |bar| bar.child(div().absolute().top_0().left_0().w_full().h(px(line)).bg(line_color)))
            .child(self.scroll_bar.decorate(row, &self.scroll, cx))
            .children(self.context_menu.render(window))
    }
}
