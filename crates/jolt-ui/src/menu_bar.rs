// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/plaf/beg/IdeaMenuUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaMenuItemBorder.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/toolbar/ExpandableMenu.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/toolbar/MainMenuButton.kt
// - platform/platform-impl/src/com/intellij/platform/ide/menu/JMenuBasedIdeMenuBarHelper.kt (WinAltKeyProcessor)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/headertoolbar/MainMenuWithButton.kt (the keys)

//! The menu bar of a window whose system has none (`JMenuBar`, its items painted by `IdeaMenuUI`): the menus' names, the open
//! one's menu under its name, and moving between them with the mouse and the keyboard. The names are in the window's header all
//! the time (`MergedMainMenu`), or the bar unfolds over it from its menu button (`ExpandableMenu`), as it also does for the names
//! that the header has no room for.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, EventEmitter, InteractiveElement, IntoElement, Keystroke, MouseButton,
    MouseUpEvent, ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, point,
    px, size,
};

use crate::current_theme::{main_menu, main_toolbar};
use crate::keep_popup::Toggles;
use crate::mnemonic::Mnemonic;
use crate::popup_menu::{ArmAt, BarStep, MenuEntry, PopupMenu, PopupMenuEvent};
use crate::text_metrics::integer_string_width;
use crate::{ActiveTheme, FontMetrics, UiSettings};

/// What the ids of the actions that change where the main menu is start with (`ChangeMainMenuModeAction`).
pub const CHANGE_MODE: &str = "ChangeMainMenuModeAction.";

/// `DarculaMenuItemBorder.getBorderInsets`: at the sides, and above and below.
fn item_insets(merged: bool) -> (f32, f32) {
    if merged { (4., 0.) } else { (2., 2.) }
}

/// `BasicMenuItemUI.defaultTextIconGap`, at both sides of the text.
const GAP: f32 = 4.;
/// What the panel adds to the menus' width (`HeaderColorfulPanel.getPreferredSize`), and the line at its right side.
const PANEL_ROOM: f32 = 12.;
const PANEL_BORDER: f32 = 1.;
/// How opaque the header's color is over what the menu leaves of it (`ExpandableMenu`'s `ALPHA`, as an integer of 255).
const SHADOW_ALPHA: f32 = 153. / 255.;

/// A menu of the bar.
#[derive(Clone, Debug, PartialEq)]
pub struct BarMenu {
    pub id: SharedString,
    pub text: SharedString,
    pub mnemonic: Option<Mnemonic>,
    pub entries: Vec<MenuEntry>,
}

/// The menus and what they hold now.
pub type MenuSource = Rc<dyn Fn(&mut App) -> Vec<BarMenu>>;

/// What the header has behind the menu, over the whole window's width from its left edge.
pub type Backdrop = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// Where the menu is in its window's header, or unfolds.
#[derive(Clone)]
pub struct Header {
    /// The corner of the header's content, and its size: up to the window's buttons.
    pub bounds: Bounds<Pixels>,
    pub background: gpui::Hsla,
    /// The project's gradient over the background (`ProjectWindowCustomizerService.paint`).
    pub gradient: Option<Backdrop>,
    /// The project's color is in the toolbar (`ProjectWindowCustomizerService.isActive`).
    pub colored: bool,
    /// The menu goes with the toolbar's widgets and looks like them (`ShowMode.isMergedMainMenu`).
    pub merged: bool,
    /// The window is in full screen (`DarculaMenuItemBorder`).
    pub full_screen: bool,
    /// The names that the header has itself; none where they only show unfolded.
    pub names: Option<Names>,
}

/// The menus' names in a header.
#[derive(Clone)]
pub struct Names {
    /// All of them; their entries aren't used.
    pub menus: Rc<Vec<BarMenu>>,
    /// How many of the first ones have room. The menu's button is there for the others.
    pub count: usize,
    /// The header's while its window isn't active.
    pub opacity: f32,
}

impl Names {
    fn has_button(&self) -> bool {
        self.count < self.menus.len()
    }
}

pub enum MenuBarEvent {
    /// The item was chosen. The menu is closed, but for a toggle that leaves it open.
    Chosen(SharedString),
}

pub struct MenuBar {
    source: MenuSource,
    menus: Vec<BarMenu>,
    /// A toggle was chosen since the menus were read.
    is_outdated: bool,
    header: Option<Header>,
    open: Option<Open>,
    /// The name under the pointer, of those in the header.
    hovered: Option<usize>,
    /// While the button is held that was pressed on a menu's name.
    is_pressed: bool,
}

/// The selected menu (`MenuSelectionManager.getSelectedPath`).
struct Open {
    index: usize,
    /// All menus are over the header, rather than the names that it has itself.
    unfolded: bool,
    /// Its popup; none while only its name is selected.
    popup: Option<(Entity<PopupMenu>, Subscription)>,
    _keys: Subscription,
    _activation: Subscription,
}

impl EventEmitter<MenuBarEvent> for MenuBar {}

impl MenuBar {
    pub fn new(source: MenuSource) -> Self {
        Self { source, menus: Vec::new(), is_outdated: false, header: None, open: None, hovered: None, is_pressed: false }
    }

    /// The header the window has now; none without one.
    pub fn set_header(&mut self, header: Option<Header>) {
        self.header = header;
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// The menu's button is in the header: with names there too, only for those that have no room.
    fn has_button(&self) -> bool {
        self.header.as_ref().is_some_and(|header| header.names.as_ref().is_none_or(Names::has_button))
    }

    /// How many of the names the header has itself.
    fn names_in_header(&self) -> usize {
        let names = self.header.as_ref().and_then(|header| header.names.as_ref());
        names.map_or(0, |names| names.count.min(names.menus.len()))
    }

    /// The menu button or its shortcut (`ShowMenuAction`, `ExpandableMenu.switchState`): unfolds the bar with the first menu open
    /// that isn't in the header, or folds it. The shortcut is the button's.
    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.as_ref().is_some_and(|open| open.unfolded) {
            return self.close(cx);
        }
        if self.has_button() {
            let first = self.names_in_header();
            self.show(|_| Some(first), true, true, window, cx);
        }
    }

    /// Selects the first menu's name, in the unfolded bar where the header has the menu's button, or closes the menu
    /// (`JMenuBasedIdeMenuBarHelper.activateMenu`).
    pub fn toggle_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_some() {
            return self.close(cx);
        }
        self.show(|_| Some(0), self.has_button(), false, window, cx);
    }

    /// Alt with a letter: opens the menu it is the mnemonic of, in the unfolded bar where the header has the menu's button
    /// (`ShowSubMenuAction`); whether there is one.
    pub fn open_by_letter(&mut self, letter: char, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.show(|menus| find_letter(menus, letter), self.has_button(), true, window, cx)
    }

    fn show(
        &mut self,
        find: impl Fn(&[BarMenu]) -> Option<usize>,
        unfolded: bool,
        with_popup: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.header.is_none() {
            return false;
        }
        let menus = (self.source)(cx);
        let count = if unfolded { menus.len() } else { self.names_in_header().min(menus.len()) };
        let Some(index) = find(&menus).filter(|&index| index < count) else { return false };
        (self.menus, self.is_outdated, self.open) = (menus, false, None);
        self.select_in(index, unfolded, with_popup.then_some(Some(ArmAt::First)), window, cx);
        true
    }

    /// The menus whose names show: all in the unfolded bar, or those with a name in the header.
    fn shown(&self) -> &[BarMenu] {
        if self.open.as_ref().is_some_and(|open| open.unfolded) {
            return &self.menus;
        }
        let names = self.header.as_ref().and_then(|header| header.names.as_ref());
        let menus = if self.open.is_some() { &self.menus } else { names.map_or(&self.menus, |names| &names.menus) };
        &menus[..self.names_in_header().min(menus.len())]
    }

    /// Selects a menu's name, and opens its popup with an entry armed if asked. One without entries has none.
    fn select(&mut self, index: usize, popup: Option<Option<ArmAt>>, window: &mut Window, cx: &mut Context<Self>) {
        let unfolded = self.open.as_ref().is_some_and(|open| open.unfolded);
        self.select_in(index, unfolded, popup, window, cx);
    }

    fn select_in(&mut self, mut index: usize, unfolded: bool, popup: Option<Option<ArmAt>>, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.is_outdated) {
            let id = self.menus[index].id.clone();
            self.menus = (self.source)(cx);
            let Some(now) = self.menus.iter().position(|menu| menu.id == id) else { return self.close(cx) };
            index = now;
        }
        let entries = self.menus[index].entries.clone();
        let popup = popup.filter(|_| !entries.is_empty()).map(|arm| {
            let item = item_bounds(self.header.as_ref(), &self.menus, window, cx).swap_remove(index);
            self.open_popup(index, item, entries, arm, cx)
        });
        self.hovered = None;
        match &mut self.open {
            Some(open) => (open.index, open.unfolded, open.popup) = (index, unfolded, popup),
            None => {
                let owner = window.window_handle();
                let bar = cx.weak_entity();
                // `MenuKeyboardHelper`: the menu has the keys while the focus stays where it is.
                let keys = cx.intercept_keystrokes(move |event, window, cx| {
                    if window.window_handle() == owner {
                        cx.stop_propagation();
                        bar.update(cx, |bar, cx| bar.key(&event.keystroke, window, cx)).ok();
                    }
                });
                // Leaving the window closes the menu (`UngrabEvent`).
                let activation = cx.observe_window_activation(window, |bar, window, cx| {
                    if !window.is_window_active() {
                        bar.close(cx);
                    }
                });
                self.open = Some(Open { index, unfolded, popup, _keys: keys, _activation: activation });
            }
        }
        cx.notify();
    }

    fn open_popup(
        &self,
        index: usize,
        item: Bounds<Pixels>,
        entries: Vec<MenuEntry>,
        arm: Option<ArmAt>,
        cx: &mut Context<Self>,
    ) -> (Entity<PopupMenu>, Subscription) {
        let popup = cx.new(|cx| PopupMenu::of_bar(entries, item, arm, cx));
        let subscription = cx.subscribe(&popup, |bar, _, event, cx| {
            let chosen = match event {
                PopupMenuEvent::Chosen(id) => Some(id.clone()),
                PopupMenuEvent::Dismissed => None,
            };
            bar.close(cx);
            if let Some(id) = chosen {
                cx.emit(MenuBarEvent::Chosen(id));
            }
        });
        // A toggle leaves its menu open (`KeepPopupOnPerform`), which then shows what it changed.
        let bar = cx.weak_entity();
        let (source, id) = (self.source.clone(), self.menus[index].id.clone());
        let perform = move |id, cx: &mut App| {
            let chosen = |bar: &mut Self, cx: &mut Context<Self>| {
                bar.is_outdated = true;
                cx.emit(MenuBarEvent::Chosen(id));
            };
            bar.update(cx, chosen).ok();
        };
        let entries = move |cx: &mut App| source(cx).into_iter().find(|menu| menu.id == id).map(|menu| menu.entries);
        // The mouse over another name opens that one's menu.
        let spared = self.header.as_ref().map(|header| header.bounds);
        popup.update(cx, |popup, _| (popup.toggles, popup.spared) = (Some(Toggles::new(perform, entries)), spared));
        (popup, subscription)
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.take().is_some() {
            cx.notify();
        }
    }

    /// For the debug port: the names that show and their places, the selected one in brackets, with `+` if its menu is open.
    pub fn debug_state(&self, window: &Window, cx: &App) -> String {
        let Some(header) = &self.header else { return "no header".into() };
        let open = self.open.as_ref();
        let names = self.shown().iter().zip(item_bounds(Some(header), self.shown(), window, cx)).enumerate();
        let names = names.map(|(index, (menu, bounds))| {
            let name = match open.filter(|open| open.index == index) {
                Some(open) => format!("[{}{}]", menu.text, if open.popup.is_some() { "+" } else { "" }),
                None => menu.text.to_string(),
            };
            format!("{name} {},{} {}x{}", bounds.left(), bounds.top(), bounds.size.width, bounds.size.height)
        });
        let names: Vec<_> = names.collect();
        let state = if open.is_some_and(|open| open.unfolded) { "unfolded" } else { "in place" };
        format!("{state}{} | {}", if self.has_button() { ", button" } else { "" }, names.join(" | "))
    }

    /// A key while a menu is selected.
    fn key(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(closes) = modifier_alone(keystroke) {
            if closes {
                self.close(cx);
            }
            return;
        }
        other_pressed();
        let Some(open) = &self.open else { return };
        let (index, popup) = (open.index, open.popup.as_ref().map(|(popup, _)| popup.clone()));
        let letter = single_letter(&keystroke.key).filter(|_| UiSettings::get(cx).mnemonics_in_menus);
        let alone = !keystroke.modifiers.modified();
        // The shortcuts of the menus themselves, or a letter while no menu is open (`BasicMenuUI`'s `menuKeyTyped`).
        if let Some(letter) = letter
            && (only_alt(keystroke) || alone && popup.is_none())
            && let Some(index) = find_letter(&self.menus, letter)
        {
            // The button has the shortcuts of the menus without a name in the header.
            let unfolded = open.unfolded || index >= self.shown().len();
            return self.select_in(index, unfolded, Some(Some(ArmAt::First)), window, cx);
        }
        let Some(popup) = popup else {
            return match keystroke.key.as_str() {
                "right" => self.step(BarStep::Next, window, cx),
                "left" => self.step(BarStep::Previous, window, cx),
                "down" => self.select(index, Some(Some(ArmAt::FirstEnabled)), window, cx),
                "up" => self.select(index, Some(Some(ArmAt::LastEnabled)), window, cx),
                "enter" | "space" => self.select(index, Some(None), window, cx),
                "escape" => self.close(cx),
                _ => {}
            };
        };
        if let Some(step) = popup.update(cx, |popup, cx| popup.key(keystroke, cx)) {
            self.step(step, window, cx);
        }
    }

    /// Goes to the menu beside the selected one, around at the ends (`BasicPopupMenuUI`'s `selectParentChild`): its popup opens
    /// if that one's was. From an entry of the first or last menu in a header that has no room for the others, the bar unfolds
    /// for those (`MenuNavigationAction`).
    fn step(&mut self, step: BarStep, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        let count = self.shown().len();
        let is_at_entry = open.popup.as_ref().is_some_and(|(popup, _)| popup.read(cx).has_armed());
        let unfolds = !open.unfolded && self.has_button() && is_at_entry;
        let (next, unfolds) = beside(step, open.index, count, unfolds.then_some(self.menus.len()));
        if unfolds {
            return self.select_in(next, true, Some(Some(ArmAt::First)), window, cx);
        }
        let popup = open.popup.is_some().then_some(None);
        self.select(next, popup, window, cx);
    }

    /// The pointer over a menu's name (`BasicMenuUI`'s `mouseEntered`): it is selected in place of the one that was.
    fn hover(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open.as_ref().filter(|open| open.index != index) else { return };
        let popup = open.popup.is_some().then_some(None);
        self.select(index, popup, window, cx);
    }

    /// A press on a menu's name (`BasicMenuUI`'s `mousePressed`): opens it, or closes the selected one.
    fn press(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            // One of the names in the header.
            let Some(id) = self.shown().get(index).map(|menu| menu.id.clone()) else { return };
            let menus = (self.source)(cx);
            let Some(index) = menus.iter().position(|menu| menu.id == id) else { return };
            (self.menus, self.is_outdated) = (menus, false);
            return self.select_in(index, false, Some(None), window, cx);
        };
        if open.index == index {
            return self.close(cx);
        }
        self.select(index, Some(None), window, cx);
    }

    /// A press on the name at `position` in the window, if there is one. Its release is another's.
    pub fn press_at(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let names = item_bounds(self.header.as_ref(), self.shown(), window, cx);
        if let Some(index) = names.iter().position(|name| name.contains(&position)) {
            self.press(index, window, cx);
        }
    }

    /// An item, in the header's content.
    fn render_item(&self, index: usize, bounds: Bounds<Pixels>, header: &Header, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let menu = &self.shown()[index];
        let full_screen = header.full_screen;
        let selected = self.open.as_ref().filter(|open| open.index == index);
        // `IdeaMenuUI.MyHoverListener`: the name under the pointer looks selected.
        let hovered = self.open.is_none() && self.hovered == Some(index);
        let foreground = if selected.is_some() || hovered { main_menu::selection_foreground(theme) } else { main_menu::foreground(theme) };
        let font_size = theme.ui_font_size;
        let metrics = FontMetrics::new(&theme.ui_font_family, font_size, gpui::FontWeight::NORMAL, cx);
        let (side, above) = item_insets(header.merged);
        let baseline = metrics.label_baseline(above as i32, f32::from(bounds.size.height) as i32 - 2 * above as i32);
        let text_x = side + GAP;
        let underline = menu.mnemonic.as_ref().filter(|_| UiSettings::get(cx).mnemonics_in_menus).and_then(|mnemonic| {
            let font = crate::fonts::ui_font(&theme.ui_font_family);
            crate::mnemonic::underline(&menu.text, mnemonic.index_in(&menu.text)?, &font, font_size, window)
        });
        let insets = main_menu::selection_insets(theme, full_screen);
        let mark = (selected.is_some() || hovered).then(|| {
            let mark = div()
                .absolute()
                .left(insets.left)
                .right(insets.right)
                .top(insets.top)
                .bottom(insets.bottom)
                .rounded(main_menu::selection_radius(theme, full_screen));
            // `IdeaMenuUI.paintFocusBorder`: a name selected alone, where Alt selects it.
            if selected.is_some_and(|open| open.popup.is_none()) && cfg!(target_os = "windows") {
                let width = px(theme.int("Component.focusWidth", 2) as f32);
                return mark.border(width).border_color(theme.color_or("Component.focusColor", 0x3871E1));
            }
            // `IdeaMenuUI.installDefaults`.
            mark.bg(match header.merged {
                true => main_toolbar::dropdown::hover_background(theme, header.colored),
                false => main_menu::selection_background(theme, header.colored),
            })
        });
        div()
            .id(("menu-bar-item", index))
            .absolute()
            .left(bounds.left())
            .top(bounds.top())
            .w(bounds.size.width)
            .h(bounds.size.height)
            .children(mark)
            .child(
                div()
                    .absolute()
                    .left(px(text_x))
                    .top(metrics.top_for_baseline(baseline))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(foreground)
                    .child(menu.text.clone()),
            )
            .children(underline.map(|(x, width)| {
                div().absolute().left(px(text_x + x)).top(px(baseline as f32 + 1.)).w(px(width)).h(px(1.)).bg(foreground)
            }))
            // Over the header, which moves the window.
            .occlude()
            .on_hover(cx.listener(move |bar, entered, _, cx| {
                let left = bar.hovered == Some(index);
                if *entered || left {
                    bar.hovered = entered.then_some(index);
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(move |bar, _, window, cx| bar.hover(index, window, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |bar, _, window, cx| {
                    cx.stop_propagation();
                    bar.press(index, window, cx);
                    bar.is_pressed = bar.open.is_some();
                }),
            )
            .into_any_element()
    }

    /// The header's part behind the names (`HeaderColorfulPanel`), and the rest of it dimmed (`ShadowComponent`).
    fn render_header(&self, header: &Header, items: &[Bounds<Pixels>], window: &mut Window, cx: &mut App) -> [AnyElement; 2] {
        let Bounds { origin, size } = header.bounds;
        let names = items.last().map_or(px(0.), |last| last.right() - origin.x);
        let width = (names + px(PANEL_ROOM)).min(size.width);
        let gradient = header.gradient.as_ref().map(|gradient| {
            let (left, top) = (-origin.x, -origin.y);
            div().absolute().left(left).top(top).w(window.viewport_size().width).h(size.height).child(gradient(window, cx))
        });
        let at = |at: Point<Pixels>, width: Pixels| div().absolute().left(at.x).top(at.y).w(width).h(size.height);
        let panel = at(origin, width)
            .occlude()
            .overflow_hidden()
            .bg(header.background)
            .children(gradient)
            .child(div().absolute().right_0().top_0().bottom_0().w(px(PANEL_BORDER)).bg(header.background));
        let shadow = at(point(origin.x + width, origin.y), size.width - width).occlude().bg(header.background.opacity(SHADOW_ALPHA));
        [panel.into_any_element(), shadow.into_any_element()]
    }
}

impl Render for MenuBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(header) = self.header.clone() else { return div() };
        let bounds = item_bounds(Some(&header), self.shown(), window, cx);
        if bounds.is_empty() {
            return div();
        }
        let unfolded = self.open.as_ref().filter(|open| open.unfolded).map(|_| self.render_header(&header, &bounds, window, cx));
        let names = bounds.clone();
        let bounds = bounds.into_iter().map(|bounds| bounds - header.bounds.origin).enumerate();
        let items: Vec<_> = bounds.map(|(index, bounds)| self.render_item(index, bounds, &header, window, cx)).collect();
        // A bar wider than the header is cut off there.
        let items = div()
            .absolute()
            .left(header.bounds.left())
            .top(header.bounds.top())
            .w(header.bounds.size.width)
            .h(header.bounds.size.height)
            .overflow_hidden()
            .children(items);
        let theme = cx.theme();
        let content = div()
            // `IdeaMenuUI.paint` sets up the antialiasing itself (`UISettings.setupAntialiasing`).
            .font(crate::fonts::painter_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .children(unfolded.into_iter().flatten())
            .child(items);
        let Some(open) = &self.open else {
            let opacity = header.names.map_or(1., |names| names.opacity);
            // The places are the window's, wherever the bar is in it.
            return div().child(gpui::anchored().position(Point::default()).child(content.opacity(opacity)));
        };
        let popup = open.popup.as_ref().map(|(popup, _)| popup.clone());
        let content = content.size_full().when_some(popup.clone(), |content, popup| content.child(popup));
        let bar = cx.weak_entity();
        let dismiss = move |cx: &mut App| _ = bar.update(cx, |bar, cx| bar.close(cx));
        // A press on a menu's name is the bar's (`press`).
        let spared = names.clone();
        let spares = move |at: Point<Pixels>| spared.iter().any(|name| name.contains(&at));
        let mouse = crate::popup_menu::owner_mouse(popup.as_ref().map(Entity::downgrade), spares, dismiss);
        let bar = cx.weak_entity();
        // `BasicMenuUI`'s `mouseReleased`: dragged from a name to nothing of the menu's.
        let released = move |at: Point<Pixels>, on_screen: Point<Pixels>, cx: &mut App| {
            let is_on_name = names.iter().any(|name| name.contains(&at));
            let is_taken = is_on_name || popup.as_ref().is_some_and(|popup| popup.read(cx).takes(on_screen, cx));
            let release = |bar: &mut Self, cx: &mut Context<Self>| {
                if std::mem::take(&mut bar.is_pressed) && !is_taken {
                    bar.close(cx);
                }
            };
            bar.update(cx, release).ok();
        };
        let listen = move |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Capture && event.button == MouseButton::Left {
                    released(event.position, window.bounds().origin + event.position, cx);
                }
            });
        };
        let release = gpui::canvas(|_, _, _| (), listen).absolute().size_0();
        let viewport = window.viewport_size();
        let content = content.relative().w(viewport.width).h(viewport.height).child(mouse).child(release);
        div().child(gpui::deferred(gpui::anchored().position(Point::default()).child(content)).with_priority(10))
    }
}

/// The menu beside the one at `index` of the `count` whose names show, and whether the bar unfolds for it: with `all` menus past
/// either end, where some have no room.
fn beside(step: BarStep, index: usize, count: usize, all: Option<usize>) -> (usize, bool) {
    match (step, all) {
        (BarStep::Next, Some(_)) if index + 1 == count => (count, true),
        (BarStep::Previous, Some(all)) if index == 0 => (all - 1, true),
        (BarStep::Next, _) => ((index + 1) % count, false),
        (BarStep::Previous, _) => ((index + count - 1) % count, false),
    }
}

/// The menus' items side by side from the start of the header's content, as high as it, in the window.
fn item_bounds(header: Option<&Header>, menus: &[BarMenu], window: &Window, cx: &App) -> Vec<Bounds<Pixels>> {
    let Some(header) = header else { return Vec::new() };
    let mut left = header.bounds.left();
    let item = |menu: &BarMenu| {
        let width = px(item_width(&menu.text, header.merged, window, cx));
        let bounds = Bounds::new(point(left, header.bounds.top()), size(width, header.bounds.size.height));
        left += width;
        bounds
    };
    menus.iter().map(item).collect()
}

/// How high the bar is in a row of its own, without the line under it (`IdeaMenuUI.getPreferredMenuItemSize`).
pub fn row_height(cx: &App) -> Pixels {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    px(odd(metrics.height as f32 + 2. * item_insets(false).1))
}

/// An item's width (`IdeaMenuUI.getPreferredMenuItemSize`, which asks the toolkit for the metrics): odd widths only.
/// `merged` is [`Header::merged`].
pub fn item_width(text: &str, merged: bool, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    odd(f32::from(integer_string_width(text, &font, theme.ui_font_size, window)) + 2. * GAP + 2. * item_insets(merged).0)
}

fn odd(width: f32) -> f32 {
    if width % 2. == 0. { width + 1. } else { width }
}

/// The menu whose mnemonic is `letter`.
fn find_letter(menus: &[BarMenu], letter: char) -> Option<usize> {
    let letter = letter.to_lowercase().next();
    menus.iter().position(|menu| letter.is_some() && menu.mnemonic.as_ref().and_then(Mnemonic::letter) == letter)
}

/// The letter of a key that types one.
fn single_letter(key: &str) -> Option<char> {
    let mut letters = key.chars();
    letters.next().filter(|_| letters.next().is_none())
}

fn only_alt(keystroke: &Keystroke) -> bool {
    let held = keystroke.modifiers;
    held.alt && !held.control && !held.platform && !held.shift && !held.function
}

/// The letter of a menu's shortcut: a key pressed with Alt alone, where menus have mnemonics.
pub fn letter_with_alt(keystroke: &Keystroke, cx: &App) -> Option<char> {
    single_letter(&keystroke.key).filter(|_| only_alt(keystroke) && UiSettings::get(cx).mnemonics_in_menus)
}

thread_local! {
    static ALT: std::cell::RefCell<AltAlone> = const { std::cell::RefCell::new(AltAlone::NEW) };
}

/// The keys held changed, in any window. The platform tells this before the window hears of it.
pub fn modifiers_changed(held: gpui::Modifiers) {
    ALT.with_borrow_mut(|alt| alt.modifiers_changed(held, Instant::now()));
}

/// For a window that hears that the keys held changed: whether Alt was let go and nothing else happened since it was pressed,
/// on Windows (`WinAltKeyProcessor`, `ide.windows.main.menu.focus.on.alt`). Where a menu is open that closes it, and does
/// nothing else.
pub fn alt_alone(cx: &mut App) -> bool {
    alt_let_go() && !crate::popup_menu::dismiss_open(cx)
}

/// For a menu that has the keys: gpui passes on a modifier key that was pressed alone as a keystroke, and the window hears
/// nothing of it. None for another key, else whether the menu closes.
pub(crate) fn modifier_alone(keystroke: &Keystroke) -> Option<bool> {
    matches!(keystroke.key.as_str(), "shift" | "control" | "alt" | "platform" | "function").then(alt_let_go)
}

fn alt_let_go() -> bool {
    ALT.with_borrow_mut(|alt| std::mem::take(&mut alt.let_go)) && cfg!(target_os = "windows")
}

/// A key or a mouse button was pressed.
pub fn other_pressed() {
    ALT.with_borrow_mut(|alt| alt.alone = false);
}

/// A window became the active one, or is no longer.
pub fn activation_changed() {
    ALT.with_borrow_mut(|alt| (alt.is_down, alt.alone) = (false, false));
}

/// gpui is about to bring a window to the front, for which it presses Alt itself on Windows (`WindowsWindow::activate`).
pub fn window_comes_to_front() {
    ALT.with_borrow_mut(|alt| alt.expect_one_of_gpui(Instant::now()));
}

/// By when gpui's own Alt has come, unless another program got it.
const GPUI_ALT: Duration = Duration::from_millis(500);

/// Alt pressed and let go by itself.
struct AltAlone {
    is_down: bool,
    alone: bool,
    /// It was just let go, alone.
    let_go: bool,
    /// How many times gpui will still press it, and until when that counts.
    of_gpui: (u32, Option<Instant>),
}

impl AltAlone {
    const NEW: Self = Self { is_down: false, alone: false, let_go: false, of_gpui: (0, None) };

    fn expect_one_of_gpui(&mut self, now: Instant) {
        let before = if self.of_gpui.1.is_some_and(|until| now < until) { self.of_gpui.0 } else { 0 };
        self.of_gpui = (before + 1, Some(now + GPUI_ALT));
    }

    fn modifiers_changed(&mut self, held: gpui::Modifiers, now: Instant) {
        self.let_go = false;
        let others = held.shift || held.control || held.platform;
        if !held.alt {
            self.let_go = std::mem::take(&mut self.is_down) && std::mem::take(&mut self.alone) && !others;
        } else if self.is_down {
            // Another key changed the while.
            self.alone = false;
        } else {
            let (count, until) = self.of_gpui;
            let is_of_gpui = count > 0 && until.is_some_and(|until| now < until);
            if is_of_gpui {
                self.of_gpui.0 -= 1;
            }
            (self.is_down, self.alone) = (true, !others && !is_of_gpui);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_open_their_menus() {
        let menu = |text: &str, index| BarMenu {
            id: text.to_owned().into(),
            text: text.to_owned().into(),
            mnemonic: Some(Mnemonic::new(text.to_owned(), index)),
            entries: Vec::new(),
        };
        let menus = [menu("File", 0), menu("Refactor", 0), menu("Run", 1)];
        assert_eq!(find_letter(&menus, 'f'), Some(0));
        assert_eq!(find_letter(&menus, 'U'), Some(2));
        assert_eq!(find_letter(&menus, 'x'), None);
        assert_eq!((single_letter("f"), single_letter("f5")), (Some('f'), None));
    }

    #[test]
    fn left_and_right_go_around_or_unfold_the_bar() {
        assert_eq!(beside(BarStep::Next, 0, 3, None), (1, false));
        assert_eq!(beside(BarStep::Next, 2, 3, None), (0, false));
        assert_eq!(beside(BarStep::Previous, 0, 3, None), (2, false));
        // Three of ten menus have their names in the header.
        assert_eq!(beside(BarStep::Next, 1, 3, Some(10)), (2, false));
        assert_eq!(beside(BarStep::Next, 2, 3, Some(10)), (3, true));
        assert_eq!(beside(BarStep::Previous, 0, 3, Some(10)), (9, true));
        assert_eq!(beside(BarStep::Previous, 1, 3, Some(10)), (0, false));
    }

    #[test]
    fn alt_alone_selects_the_menu() {
        let held = |alt, shift| gpui::Modifiers { alt, shift, ..Default::default() };
        let now = Instant::now();
        let mut alt = AltAlone::NEW;
        let press = |alt: &mut AltAlone, now| {
            alt.modifiers_changed(held(true, false), now);
            assert!(!alt.let_go);
            alt.modifiers_changed(held(false, false), now);
            alt.let_go
        };
        assert!(press(&mut alt, now));
        // With a key or a click.
        alt.modifiers_changed(held(true, false), now);
        alt.alone = false;
        alt.modifiers_changed(held(false, false), now);
        assert!(!alt.let_go);
        // With another modifier.
        for held in [held(true, false), held(true, true), held(true, false), held(false, false), held(false, true), held(false, false)] {
            alt.modifiers_changed(held, now);
            assert!(!alt.let_go);
        }
        // gpui's own, for each window that it brings to the front, and the user's right after them.
        alt.expect_one_of_gpui(now);
        alt.expect_one_of_gpui(now);
        assert!(!press(&mut alt, now));
        assert!(!press(&mut alt, now));
        assert!(press(&mut alt, now));
        // One that another program got.
        alt.expect_one_of_gpui(now);
        assert!(press(&mut alt, now + GPUI_ALT));
        alt.expect_one_of_gpui(now + GPUI_ALT);
        assert_eq!(alt.of_gpui.0, 1);
    }

    #[test]
    fn widths_are_odd() {
        // "File" is 23 wide, and IntelliJ's item 35.
        assert_eq!(odd(23. + 2. * GAP + 2. * item_insets(false).0), 35.);
        assert_eq!(odd(24. + 2. * GAP + 2. * item_insets(false).0), 37.);
    }

    /// As `BasicMenuUI` has it; the menus' own part is in `popup_menu/mouse.rs`.
    #[gpui::test]
    fn a_name_is_dragged_from_to_an_entry(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let menus = || -> Vec<BarMenu> {
            let menu = |name: &str, entries: &[&str]| BarMenu {
                id: name.to_owned().into(),
                text: name.to_owned().into(),
                mnemonic: None,
                entries: entries
                    .iter()
                    .map(|entry| MenuEntry::Item(crate::popup_menu::MenuItem::new(entry.to_string(), entry.to_string())))
                    .collect(),
            };
            vec![menu("File", &["Open", "Save"]), menu("Edit", &["Undo", "Redo"])]
        };
        let names = Rc::new(menus());
        let (bar, mut cx) = cx.add_window_view(|_, cx| {
            let mut bar = MenuBar::new(Rc::new(move |_| menus()));
            let bounds = Bounds::new(Point::default(), size(px(400.), px(40.)));
            let names = Some(Names { menus: names, count: 2, opacity: 1. });
            let background = cx.theme().color_or("List.background", 0x191A1C);
            bar.set_header(Some(Header { bounds, background, gradient: None, colored: false, merged: false, full_screen: false, names }));
            bar
        });
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let chosen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = chosen.clone();
        let _events = cx.update(|_, cx| cx.subscribe(&bar, move |_, MenuBarEvent::Chosen(id), _| log.borrow_mut().push(id.to_string())));
        let places = cx.update(|window, cx| {
            let bar = bar.read(cx);
            item_bounds(bar.header.as_ref(), bar.shown(), window, cx).into_iter().map(|name| name.center()).collect::<Vec<_>>()
        });
        let [file, edit] = [places[0], places[1]];
        let nothing = point(px(300.), px(400.));
        let left = MouseButton::Left;
        let press = |position, cx: &mut gpui::VisualTestContext| {
            cx.simulate_event(gpui::MouseDownEvent { button: left, position, click_count: 1, ..Default::default() });
            cx.run_until_parked_with_frame();
        };
        let drag = |position, cx: &mut gpui::VisualTestContext| {
            cx.simulate_event(gpui::MouseMoveEvent { position, pressed_button: Some(left), ..Default::default() });
            cx.run_until_parked_with_frame();
        };
        let release = |position, cx: &mut gpui::VisualTestContext| {
            cx.simulate_event(MouseUpEvent { button: left, position, click_count: 1, ..Default::default() });
            cx.run_until_parked_with_frame();
        };
        // The open menu, with its window, and whether an entry is armed.
        let state = |cx: &mut gpui::VisualTestContext| {
            let windows = cx.update(|_, cx| cx.windows().len()) - 1;
            bar.read_with(cx, |bar, cx| {
                let open = bar.open.as_ref()?;
                Some((open.index, windows, open.popup.as_ref().is_some_and(|(popup, _)| popup.read(cx).has_armed())))
            })
        };
        // The first entry of the open menu: under its name.
        let entry = |name: Point<Pixels>| point(name.x, px(40. + 6. + 10.));

        press(file, cx);
        assert_eq!(state(cx), Some((0, 1, false)));
        drag(edit, cx);
        assert_eq!(state(cx), Some((1, 1, false)));
        drag(entry(edit), cx);
        assert_eq!(state(cx), Some((1, 1, true)));
        release(entry(edit), cx);
        assert_eq!((state(cx), chosen.take()), (None, vec!["Undo".to_owned()]));
        // A click leaves the menu open, and another one closes it.
        press(file, cx);
        release(file, cx);
        assert_eq!(state(cx), Some((0, 1, false)));
        press(file, cx);
        release(file, cx);
        assert_eq!(state(cx), None);
        // Let go beside the menus.
        press(file, cx);
        drag(nothing, cx);
        assert_eq!(state(cx), Some((0, 1, false)));
        release(nothing, cx);
        assert_eq!(state(cx), None);
        // Another name under the mouse opens its menu.
        press(file, cx);
        release(file, cx);
        cx.simulate_mouse_move(edit, None, Default::default());
        cx.run_until_parked_with_frame();
        assert_eq!(state(cx), Some((1, 1, false)));
        cx.update(|_, cx| bar.update(cx, |bar, cx| bar.close(cx)));
        // A press elsewhere, once it is open.
        press(file, cx);
        release(file, cx);
        press(nothing, cx);
        assert_eq!((state(cx), chosen.take()), (None, Vec::new()));
    }
}
