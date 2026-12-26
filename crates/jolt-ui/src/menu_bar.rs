// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/plaf/beg/IdeaMenuUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaMenuItemBorder.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/toolbar/ExpandableMenu.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/toolbar/MainMenuButton.kt
// - platform/platform-impl/src/com/intellij/platform/ide/menu/JMenuBasedIdeMenuBarHelper.kt (WinAltKeyProcessor)

//! The menu bar of a window whose system has none (`JMenuBar`, its items painted by `IdeaMenuUI`), unfolded over the window's
//! header from its menu button (`ExpandableMenu`): the menus' names, the open one's menu under its name, and moving
//! between them with the mouse and the keyboard.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, EventEmitter, InteractiveElement, IntoElement, Keystroke, MouseButton,
    ParentElement, Pixels, Point, Render, SharedString, Styled, Subscription, Window, div, point, px, size,
};

use crate::current_theme::main_menu;
use crate::keep_popup::Toggles;
use crate::mnemonic::Mnemonic;
use crate::popup_menu::{ArmAt, BarStep, MenuEntry, PopupMenu, PopupMenuEvent};
use crate::text_metrics::integer_string_width;
use crate::{ActiveTheme, FontMetrics, UiSettings};

/// `DarculaMenuItemBorder.menuBarItemInnerInsets`.
const ITEM_INSET: f32 = 2.;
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

/// Where the menu unfolds in its window's header.
#[derive(Clone)]
pub struct Header {
    /// The corner of the header's content, and its size: up to the window's buttons.
    pub bounds: Bounds<Pixels>,
    pub background: gpui::Hsla,
    /// The project's gradient over the background (`ProjectWindowCustomizerService.paint`).
    pub gradient: Option<Backdrop>,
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
}

/// The selected menu (`MenuSelectionManager.getSelectedPath`).
struct Open {
    index: usize,
    /// Its popup; none while only its name is selected.
    popup: Option<(Entity<PopupMenu>, Subscription)>,
    _keys: Subscription,
    _activation: Subscription,
}

impl EventEmitter<MenuBarEvent> for MenuBar {}

impl MenuBar {
    pub fn new(source: MenuSource) -> Self {
        Self { source, menus: Vec::new(), is_outdated: false, header: None, open: None }
    }

    /// The header the window has now; none without one.
    pub fn set_header(&mut self, header: Option<Header>) {
        self.header = header;
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// The menu button or its shortcut (`ShowMenuAction`, `ExpandableMenu.switchState`): unfolds the bar with its first menu
    /// open, or folds it.
    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_some() {
            return self.close(cx);
        }
        self.unfold(|_| Some(0), true, window, cx);
    }

    /// Unfolds the bar with its first menu's name selected, or folds it (`activateTopLevelMenu`).
    pub fn toggle_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_some() {
            return self.close(cx);
        }
        self.unfold(|_| Some(0), false, window, cx);
    }

    /// Alt with a letter (`ShowSubMenuAction`): opens the menu it is the mnemonic of; whether there is one.
    pub fn open_by_letter(&mut self, letter: char, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.unfold(|menus| find_letter(menus, letter), true, window, cx)
    }

    fn unfold(
        &mut self,
        find: impl Fn(&[BarMenu]) -> Option<usize>,
        with_popup: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.header.is_none() {
            return false;
        }
        let menus = (self.source)(cx);
        let Some(index) = find(&menus).filter(|&index| index < menus.len()) else { return false };
        (self.menus, self.is_outdated) = (menus, false);
        self.select(index, with_popup.then_some(Some(ArmAt::First)), window, cx);
        true
    }

    /// Selects a menu's name, and opens its popup with an entry armed if asked. One without entries has none.
    fn select(&mut self, mut index: usize, popup: Option<Option<ArmAt>>, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.is_outdated) {
            let id = self.menus[index].id.clone();
            self.menus = (self.source)(cx);
            let Some(now) = self.menus.iter().position(|menu| menu.id == id) else { return self.close(cx) };
            index = now;
        }
        let entries = self.menus[index].entries.clone();
        let popup = popup.filter(|_| !entries.is_empty()).map(|arm| self.open_popup(index, entries, arm, window, cx));
        match &mut self.open {
            Some(open) => (open.index, open.popup) = (index, popup),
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
                self.open = Some(Open { index, popup, _keys: keys, _activation: activation });
            }
        }
        cx.notify();
    }

    fn open_popup(
        &self,
        index: usize,
        entries: Vec<MenuEntry>,
        arm: Option<ArmAt>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<PopupMenu>, Subscription) {
        let item = self.item_bounds(window, cx).swap_remove(index);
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
        popup.update(cx, |popup, _| popup.toggles = Some(Toggles::new(perform, entries)));
        (popup, subscription)
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.take().is_some() {
            cx.notify();
        }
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
            return self.select(index, Some(Some(ArmAt::First)), window, cx);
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
    /// if that one's was.
    fn step(&mut self, step: BarStep, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else { return };
        let count = self.menus.len();
        let next = match step {
            BarStep::Next => (open.index + 1) % count,
            BarStep::Previous => (open.index + count - 1) % count,
        };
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
        if self.open.as_ref().is_some_and(|open| open.index == index) {
            return self.close(cx);
        }
        self.select(index, Some(None), window, cx);
    }

    /// The items side by side, as high as the header, in the window.
    fn item_bounds(&self, window: &Window, cx: &App) -> Vec<Bounds<Pixels>> {
        let Some(header) = &self.header else { return Vec::new() };
        let mut left = header.bounds.left();
        self.menus
            .iter()
            .map(|menu| {
                let width = px(item_width(&menu.text, window, cx));
                let bounds = Bounds::new(point(left, header.bounds.top()), size(width, header.bounds.size.height));
                left += width;
                bounds
            })
            .collect()
    }

    /// An item, in the header's content.
    fn render_item(&self, index: usize, bounds: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let menu = &self.menus[index];
        let full_screen = window.is_fullscreen();
        let selected = self.open.as_ref().filter(|open| open.index == index);
        let foreground = if selected.is_some() { main_menu::selection_foreground(theme) } else { main_menu::foreground(theme) };
        let font_size = theme.ui_font_size;
        let metrics = FontMetrics::new(&theme.ui_font_family, font_size, gpui::FontWeight::NORMAL, cx);
        let baseline = metrics.label_baseline(ITEM_INSET as i32, f32::from(bounds.size.height) as i32 - 2 * ITEM_INSET as i32);
        let text_x = ITEM_INSET + GAP;
        let underline = menu.mnemonic.as_ref().filter(|_| UiSettings::get(cx).mnemonics_in_menus).and_then(|mnemonic| {
            let font = crate::fonts::ui_font(&theme.ui_font_family);
            crate::mnemonic::underline(&menu.text, mnemonic.index_in(&menu.text)?, &font, font_size, window)
        });
        let insets = main_menu::selection_insets(theme, full_screen);
        let mark = selected.map(|open| {
            let mark = div()
                .absolute()
                .left(insets.left)
                .right(insets.right)
                .top(insets.top)
                .bottom(insets.bottom)
                .rounded(main_menu::selection_radius(theme, full_screen));
            // `IdeaMenuUI.paintFocusBorder`: a name selected alone, where Alt selects it.
            if open.popup.is_none() && cfg!(target_os = "windows") {
                let width = px(theme.int("Component.focusWidth", 2) as f32);
                mark.border(width).border_color(theme.color_or("Component.focusColor", 0x3871E1))
            } else {
                let has_gradient = self.header.as_ref().is_some_and(|header| header.gradient.is_some());
                mark.bg(main_menu::selection_background(theme, has_gradient))
            }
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
            .on_mouse_move(cx.listener(move |bar, _, window, cx| bar.hover(index, window, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |bar, _, window, cx| {
                    cx.stop_propagation();
                    bar.press(index, window, cx);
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
            .overflow_hidden()
            .bg(header.background)
            .children(gradient)
            .child(div().absolute().right_0().top_0().bottom_0().w(px(PANEL_BORDER)).bg(header.background));
        let shadow = at(point(origin.x + width, origin.y), size.width - width).bg(header.background.opacity(SHADOW_ALPHA));
        [panel.into_any_element(), shadow.into_any_element()]
    }
}

impl Render for MenuBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (Some(open), Some(header)) = (&self.open, self.header.clone()) else { return div() };
        let popup = open.popup.as_ref().map(|(popup, _)| popup.clone());
        let bounds = self.item_bounds(window, cx);
        let [panel, shadow] = self.render_header(&header, &bounds, window, cx);
        let bounds = bounds.into_iter().map(|bounds| bounds - header.bounds.origin).enumerate();
        let items: Vec<_> = bounds.map(|(index, bounds)| self.render_item(index, bounds, window, cx)).collect();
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
            .size_full()
            // `IdeaMenuUI.paint` sets up the antialiasing itself (`UISettings.setupAntialiasing`).
            .font(crate::fonts::painter_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .child(panel)
            .child(shadow)
            .child(items)
            .when_some(popup.clone(), |content, popup| content.child(popup));
        let bar = cx.weak_entity();
        let dismiss = move |cx: &mut App| _ = bar.update(cx, |bar, cx| bar.close(cx));
        let mouse_out = move |cx: &mut App| {
            if let Some(popup) = &popup {
                popup.update(cx, |popup, cx| popup.mouse_out(cx));
            }
        };
        div().child(crate::popup_menu::window_overlay(content.into_any_element(), dismiss, mouse_out, window))
    }
}

/// An item's width (`IdeaMenuUI.getPreferredMenuItemSize`, which asks the toolkit for the metrics): odd widths only.
fn item_width(text: &str, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    odd(f32::from(integer_string_width(text, &font, theme.ui_font_size, window)) + 2. * GAP + 2. * ITEM_INSET)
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
        assert_eq!(odd(23. + 2. * GAP + 2. * ITEM_INSET), 35.);
        assert_eq!(odd(24. + 2. * GAP + 2. * ITEM_INSET), 37.);
    }
}
