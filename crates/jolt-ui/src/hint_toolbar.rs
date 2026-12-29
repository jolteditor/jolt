// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/FloatingToolbar.kt
// - platform/platform-impl/src/com/intellij/ui/codeFloatingToolbar/CodeFloatingToolbar.kt
// - platform/platform-impl/src/com/intellij/ui/codeFloatingToolbar/FloatingToolbarTabActions.kt

//! A toolbar in a popup window of its own, which leaves the focus where it is. Its buttons with menus open them when the mouse
//! rests on them, under the toolbar and at least as wide as it.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, IntoElement, ParentElement as _, Pixels, Point, Render, SharedString,
    Size, Styled as _, Task, Window, div, point, px, size,
};

use crate::action_button::ActionButton;
use crate::action_button_with_text::ActionButtonWithText;
use crate::action_toolbar::ActionToolbar;
use crate::help_tooltip::HelpTooltip;
use crate::list_popup::{ListEntry, ListItem, ListPopup, ListPopupEvent, ListStyle, PopupChain};
use crate::popup_menu::ActionKeystrokes;
use crate::popup_window::{self, PopupHost};
use crate::{ActiveTheme as _, current_theme};

/// How long the mouse is on a button before its menu opens, and with another menu open (`showMenuPopupOnMouseHover`).
const MENU_DELAY: Duration = Duration::from_millis(300);
const NEXT_MENU_DELAY: Duration = Duration::from_millis(40);
/// `alignButtonPopup`'s gap between the toolbar and a menu, and how far the menu then moves right and down.
const MENU_GAP: f32 = 1.;
const MENU_SHIFT: f32 = 1.;
/// `AbstractPopup.showUnderneathOf`: how far a popup under a component is right of its left edge.
const UNDERNEATH_SHIFT: f32 = 2.;

pub const NEXT_MENU: &str = "CodeFloatingToolbar.GotoNextMenu";
pub const PREVIOUS_MENU: &str = "CodeFloatingToolbar.GotoPrevMenu";

/// A button of the toolbar: an action, or a group that opens as a menu.
#[derive(Clone, Debug, PartialEq)]
pub struct HintButton {
    pub id: SharedString,
    /// What it says without an icon, and its tooltip with one.
    pub text: SharedString,
    pub icon: Option<SharedString>,
    pub menu: bool,
    pub enabled: bool,
    /// A toggle that is on (`Toggleable`).
    pub selected: bool,
    /// The arrow after a text that opens a menu (`Presentation.isPopupGroup` in an `ActionButtonWithText`).
    pub arrow: bool,
    /// A separator is before it.
    pub separated: bool,
    /// The tooltip has `text`, which isn't the action's own (`Presentation.setText` in its `update`).
    pub renamed: bool,
}

impl HintButton {
    pub fn new(id: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            icon: None,
            menu: false,
            enabled: true,
            selected: false,
            arrow: false,
            separated: false,
            renamed: false,
        }
    }

    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// It opens a menu (`Presentation.isPopupGroup`).
    pub fn menu(mut self) -> Self {
        self.menu = true;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn arrow(mut self) -> Self {
        self.arrow = true;
        self
    }

    pub fn separated(mut self) -> Self {
        self.separated = true;
        self
    }

    pub fn renamed(mut self) -> Self {
        self.renamed = true;
        self
    }
}

/// Performs a button's action, or opens its menu, in the owner's window.
type Press = Rc<dyn Fn(&Entity<HintToolbar>, SharedString, &mut Window, &mut App)>;

pub struct HintToolbar {
    buttons: Vec<HintButton>,
    /// The place its actions are shown at, for the texts and shortcuts of the tooltips (`ActionPlaces`).
    place: &'static str,
    owner: AnyWindowHandle,
    host: Option<PopupHost>,
    /// With the popup's border.
    size: Size<f32>,
    press: Press,
    /// The button whose menu shows, and the menu.
    open: Option<(SharedString, PopupChain)>,
    /// How many menus have shown. Each selects its button, which gives it a new tooltip (`ActionButton.updateToolTipText`).
    menus_shown: usize,
    /// The button under the mouse, and what comes of it in a while.
    hovering: Option<(SharedString, Task<()>)>,
    /// Menus open under a resting mouse, as `CodeFloatingToolbar`'s do and a plain `FloatingToolbar`'s don't.
    opens_on_hover: bool,
    /// Where the button pressed last is in the window.
    pressed: Bounds<Pixels>,
}

impl HintToolbar {
    /// Shows it with its top left where `origin` says on the screen for its size without the popup's border.
    pub fn open(
        buttons: Vec<HintButton>,
        place: &'static str,
        origin: impl FnOnce(Size<f32>) -> Point<Pixels>,
        press: impl Fn(&Entity<Self>, SharedString, &mut Window, &mut App) + 'static,
        window: &Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let owner = window.window_handle();
        let press: Press = Rc::new(press);
        let toolbar = cx.new(|_| Self {
            buttons,
            place,
            owner,
            host: None,
            size: Size::default(),
            press,
            open: None,
            menus_shown: 0,
            hovering: None,
            opens_on_hover: true,
            pressed: Bounds::default(),
        });
        let content = toolbar.read(cx).layout(None, window, cx).preferred_size(cx.theme());
        let border = 2. * popup_window::border_inset(popup_window::default_content_border(cx));
        let size = size(content.width + border, content.height + border);
        let bounds = Self::bounds_at(origin(content), size, window, cx);
        let host = PopupHost::open(toolbar.clone(), bounds, Some(owner), cx);
        toolbar.update(cx, |toolbar, _| (toolbar.size, toolbar.host) = (size, Some(host)));
        toolbar
    }

    fn bounds_at(origin: Point<Pixels>, size: Size<f32>, window: &Window, cx: &App) -> Bounds<Pixels> {
        let origin = popup_window::fitted(origin, size, window, cx);
        Bounds::new(popup_window::shown_at(origin, popup_window::default_content_border(cx)), size.map(px))
    }

    /// Its size without the popup's border.
    pub fn content_size(&self, cx: &App) -> Size<f32> {
        let border = 2. * popup_window::border_inset(popup_window::default_content_border(cx));
        size(self.size.width - border, self.size.height - border)
    }

    /// Where it is on the screen.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.host.as_ref().map(PopupHost::bounds).unwrap_or_default()
    }

    /// Where its content is on the screen, inside the popup's border.
    pub fn origin(&self, cx: &App) -> Point<Pixels> {
        let border = px(popup_window::border_inset(popup_window::default_content_border(cx)));
        self.bounds().origin + point(border, border)
    }

    /// Moves it, and the menu that shows, to another place on the screen.
    pub fn move_to(&mut self, origin: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let bounds = Self::bounds_at(origin, self.size, window, cx);
        let Some(host) = self.host.as_ref().filter(|host| host.bounds() != bounds) else { return };
        host.place(bounds, cx);
        if let Some((_, menu)) = &self.open {
            let Some(shown) = menu.first_bounds(cx) else { return };
            menu.move_first(self.menu_origin(shown.size.map(f32::from), cx), cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.hovering = None;
        self.close_menu(cx);
        if let Some(host) = &self.host {
            host.close(cx);
        }
    }

    pub fn window(&self) -> Option<AnyWindowHandle> {
        self.host.as_ref().and_then(PopupHost::window)
    }

    pub fn buttons(&self) -> &[HintButton] {
        &self.buttons
    }

    /// Its menus open by a click only.
    pub fn open_menus_by_click(&mut self) {
        self.opens_on_hover = false;
    }

    /// Shows the buttons as they are now. The window grows with them, but keeps its size when they get smaller
    /// (`ActionToolbarImpl.adjustContainerWindowSize`).
    pub fn set_buttons(&mut self, buttons: Vec<HintButton>, window: &Window, cx: &mut Context<Self>) {
        if self.buttons == buttons {
            return;
        }
        self.buttons = buttons;
        let border = 2. * popup_window::border_inset(popup_window::default_content_border(cx));
        let wanted = self.layout(None, window, cx).preferred_size(cx.theme());
        let grown = size(self.size.width.max(wanted.width + border), self.size.height.max(wanted.height + border));
        if grown != self.size {
            self.size = grown;
            let bounds = Self::bounds_at(self.origin(cx), grown, window, cx);
            if let Some(host) = &self.host {
                host.place(bounds, cx);
            }
        }
        cx.notify();
    }

    /// The bottom left corner on the screen of the button pressed last.
    pub fn pressed_corner(&self) -> Point<Pixels> {
        self.bounds().origin + self.pressed.bottom_left()
    }

    /// The button whose menu shows.
    pub fn open_menu(&self) -> Option<&SharedString> {
        self.open.as_ref().filter(|(_, menu)| menu.is_open()).map(|(id, _)| id)
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if let Some((_, menu)) = self.open.take() {
            // It tells this toolbar.
            cx.defer(move |cx| menu.close(cx));
            cx.notify();
        }
    }

    /// The least width of a menu's list, which makes its window as wide as the toolbar's.
    pub fn menu_width(&self, cx: &App) -> f32 {
        self.content_size(cx).width
    }

    /// `alignButtonPopup`: under the toolbar, or with its right end on the toolbar's and over it where the screen ends.
    pub fn menu_origin(&self, menu: Size<f32>, cx: &App) -> Point<Pixels> {
        let toolbar = self.bounds();
        let below = point(toolbar.left(), toolbar.bottom() + px(MENU_GAP));
        let screen = popup_window::allowed_bounds_at(below, cx);
        menu_place(toolbar.map(f32::from), menu, screen.map(|screen| screen.map(f32::from))).map(px)
    }

    /// Shows `menu` for the button `id`, in place of the menu that shows (`attachPopupToButton`). `perform` performs what is
    /// chosen in it; `on_closed` hears once it has closed.
    pub fn show_menu(
        toolbar: &Entity<Self>,
        id: SharedString,
        menu: Entity<ListPopup>,
        perform: impl Fn(SharedString, &mut Window, &mut App) + 'static,
        on_closed: impl FnOnce(&mut App) + 'static,
        window: &Window,
        cx: &mut App,
    ) {
        let size = menu.read(cx).size_for_window(window, cx);
        let origin = toolbar.read(cx).menu_origin(size, cx);
        Self::show_menu_at(toolbar, id, menu, origin, perform, on_closed, window, cx);
    }

    /// The same right under the button (`ActionButton.showActionGroupPopup`, `showUnderneathOf`).
    pub fn show_menu_under_button(
        toolbar: &Entity<Self>,
        id: SharedString,
        menu: Entity<ListPopup>,
        perform: impl Fn(SharedString, &mut Window, &mut App) + 'static,
        window: &Window,
        cx: &mut App,
    ) {
        let origin = toolbar.read(cx).pressed_corner() + point(px(UNDERNEATH_SHIFT), px(0.));
        Self::show_menu_at(toolbar, id, menu, origin, perform, |_| {}, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn show_menu_at(
        toolbar: &Entity<Self>,
        id: SharedString,
        menu: Entity<ListPopup>,
        origin: Point<Pixels>,
        perform: impl Fn(SharedString, &mut Window, &mut App) + 'static,
        on_closed: impl FnOnce(&mut App) + 'static,
        window: &Window,
        cx: &mut App,
    ) {
        toolbar.update(cx, |toolbar, cx| toolbar.close_menu(cx));
        let size = menu.read(cx).size_for_window(window, cx);
        let origin = popup_window::fitted(origin, size, window, cx);
        let owner = window.window_handle();
        let on_event = move |menu: &PopupChain, _: usize, event: &ListPopupEvent, cx: &mut App| {
            if let ListPopupEvent::Chosen(id) = event {
                menu.close(cx);
                owner.update(cx, |_, window, cx| perform(id.clone(), window, cx)).ok();
            }
        };
        let closed = toolbar.downgrade();
        let on_closed = move |cx: &mut App| {
            on_closed(cx);
            // The toolbar may be what closes it.
            cx.defer(move |cx| _ = closed.update(cx, |_, cx| cx.notify()));
        };
        let menu = PopupChain::open(menu, origin, window, on_event, on_closed, cx);
        toolbar.update(cx, |toolbar, cx| {
            toolbar.open = Some((id, menu));
            toolbar.menus_shown += 1;
            cx.notify();
        });
    }

    /// A key in a menu that is one of the toolbar's: whether it was.
    pub fn menu_key(toolbar: &Entity<Self>, keystroke: &gpui::Keystroke, cx: &mut App) -> bool {
        let mut ways = [(NEXT_MENU, true), (PREVIOUS_MENU, false)].into_iter();
        let Some((_, forward)) = ways.find(|(id, _)| ActionKeystrokes::matches(id, keystroke, cx)) else { return false };
        let toolbar = toolbar.clone();
        cx.defer(move |cx| Self::go_to_menu(&toolbar, forward, cx));
        true
    }

    /// `showNextMenu`: the menu of the button after or before the one whose menu shows; an action alone shows as a menu of one.
    fn go_to_menu(toolbar: &Entity<Self>, forward: bool, cx: &mut App) {
        let this = toolbar.read(cx);
        let buttons: Vec<_> = this.buttons.iter().filter(|button| button.enabled).cloned().collect();
        let Some(open) = this.open_menu().and_then(|open| buttons.iter().position(|button| button.id == *open)) else { return };
        let next = if forward { open + 1 } else { open + buttons.len() - 1 } % buttons.len();
        let button = buttons[next].clone();
        let (owner, press, toolbar) = (this.owner, this.press.clone(), toolbar.clone());
        let show = move |_: gpui::AnyView, window: &mut Window, cx: &mut App| {
            if button.menu {
                return press(&toolbar, button.id, window, cx);
            }
            let mut item = ListItem::new(button.id.clone(), button.text.clone());
            item.icon = button.icon.clone();
            item.shortcut = crate::popup_menu::ActionShortcuts::text(&button.id, cx);
            let menu = Self::menu(&toolbar, vec![ListEntry::Item(item)], |_, _| false, cx);
            let performed = toolbar.clone();
            let perform = move |id: SharedString, window: &mut Window, cx: &mut App| press(&performed, id, window, cx);
            Self::show_menu(&toolbar, button.id.clone(), menu, perform, |_| {}, window, cx);
        };
        owner.update(cx, show).ok();
    }

    /// The popup of a group's items. `on_key` gets the keys that aren't the toolbar's own.
    pub fn menu(
        toolbar: &Entity<Self>,
        entries: Vec<ListEntry>,
        on_key: impl Fn(&gpui::Keystroke, &mut App) -> bool + 'static,
        cx: &mut App,
    ) -> Entity<ListPopup> {
        let style = ListStyle { min_width: toolbar.read(cx).menu_width(cx), ..ListStyle::actions() };
        let toolbar = toolbar.downgrade();
        let keys = move |keystroke: &gpui::Keystroke, cx: &mut App| {
            toolbar.upgrade().is_some_and(|toolbar| Self::menu_key(&toolbar, keystroke, cx)) || on_key(keystroke, cx)
        };
        cx.new(|cx| ListPopup::new(None, entries, cx).with_style(style).with_on_key(keys))
    }

    /// Presses a button in the owner's window.
    fn press(&self, id: SharedString, cx: &mut Context<Self>) {
        let (owner, press, this) = (self.owner, self.press.clone(), cx.entity());
        cx.defer(move |cx| _ = owner.update(cx, |_, window, cx| press(&this, id, window, cx)));
    }

    /// A click on a button: of one whose menu shows it only closes that (`needStopFurtherEventProcessing`).
    fn click(&mut self, id: &SharedString, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.hovering = None;
        self.pressed = bounds;
        let closes = self.open_menu() == Some(id);
        self.close_menu(cx);
        if !closes {
            self.press(id.clone(), cx);
        }
    }

    /// `showMenuPopupOnMouseHover`.
    fn hover(&mut self, id: &SharedString, inside: bool, cx: &mut Context<Self>) {
        if !inside {
            // The mouse may be on the next button already.
            self.hovering.take_if(|(hovered, _)| hovered == id);
            return;
        }
        if !self.opens_on_hover {
            return;
        }
        let Some(button) = self.buttons.iter().find(|button| button.id == *id).cloned() else { return };
        let delay = if button.menu && self.open_menu().is_some() { NEXT_MENU_DELAY } else { MENU_DELAY };
        let waiting = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                if !button.menu {
                    this.close_menu(cx);
                } else if button.enabled && this.open_menu() != Some(&button.id) {
                    this.press(button.id, cx);
                }
            })
            .ok();
        });
        self.hovering = Some((id.clone(), waiting));
    }

    /// The toolbar itself, its buttons with their handlers if it is `shown`.
    fn layout(&self, shown: Option<&Entity<Self>>, window: &Window, cx: &App) -> ActionToolbar {
        let pressed = current_theme::action_button::pressed_background(cx.theme());
        let mut toolbar = ActionToolbar::new("hint-toolbar");
        for button in &self.buttons {
            let selected = button.selected || self.open_menu() == Some(&button.id);
            if button.separated {
                toolbar = toolbar.separator();
            }
            let id = SharedString::from(format!("hint-toolbar-{}", button.id));
            let on_click = shown.map(|shown| {
                let (shown, id) = (shown.clone(), button.id.clone());
                move |bounds: &Bounds<Pixels>, _: &mut Window, cx: &mut App| shown.update(cx, |this, cx| this.click(&id, *bounds, cx))
            });
            let on_hover = shown.map(|shown| {
                let (shown, id) = (shown.clone(), button.id.clone());
                move |inside: &bool, _: &mut Window, cx: &mut App| shown.update(cx, |this, cx| this.hover(&id, *inside, cx))
            });
            toolbar = match &button.icon {
                Some(icon) => {
                    let mut look = ActionButton::new(id, icon.clone()).selected(selected, pressed, None).disabled(!button.enabled);
                    if let Some((width, _)) = jolt_icons::size(icon) {
                        look = look.icon_size(px(width));
                    }
                    look = match crate::popup_menu::ActionTexts::text(&button.id, Some(self.place), cx) {
                        _ if button.renamed => look.help(
                            HelpTooltip::new(button.text.clone())
                                .shortcut(crate::popup_menu::ActionShortcuts::text(&button.id, cx))
                                .renewed(self.menus_shown),
                        ),
                        Some(_) => look
                            .action(button.id.clone(), Some(self.place))
                            .help(HelpTooltip::for_action(&button.id, Some(self.place), cx).renewed(self.menus_shown)),
                        None => look.help(HelpTooltip::new(button.text.clone()).renewed(self.menus_shown)),
                    };
                    let look = on_click.into_iter().fold(look, |look, on_click| look.on_click_bounds(on_click));
                    toolbar.button(on_hover.into_iter().fold(look, |look, on_hover| look.on_hover(on_hover)))
                }
                None => {
                    let look = ActionButtonWithText::new(id, button.text.clone()).selected(selected).disabled(!button.enabled);
                    let look = if button.arrow { look.arrow() } else { look };
                    let look = on_click.into_iter().fold(look, |look, on_click| look.on_click_bounds(on_click));
                    let look = on_hover.into_iter().fold(look, |look, on_hover| look.on_hover(on_hover));
                    toolbar.text_button(look, window, cx)
                }
            };
        }
        toolbar
    }
}

/// Where a menu of this size goes for a toolbar with these bounds.
fn menu_place(toolbar: Bounds<f32>, menu: Size<f32>, screen: Option<Bounds<f32>>) -> Point<f32> {
    let mut at = point(toolbar.left(), toolbar.bottom() + MENU_GAP);
    if let Some(screen) = screen {
        if at.x + menu.width > screen.right() {
            at.x += toolbar.size.width - menu.width;
        }
        if at.y + menu.height > screen.bottom() {
            at.y = toolbar.top() - MENU_GAP - menu.height;
        }
    }
    at + point(MENU_SHIFT, MENU_SHIFT)
}

impl Render for HintToolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let toolbar = self.layout(Some(&this), window, cx);
        let content = div().size_full().flex().bg(cx.theme().color_or("Panel.background", 0x191A1C)).child(toolbar);
        popup_window::bordered(popup_window::default_content_border(cx), content).size_full()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext, bounds};

    use super::*;

    struct Owner;

    impl Render for Owner {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            gpui::div()
        }
    }

    /// A toolbar of a menu, another menu, an action and one that can't be performed, and what was pressed on it.
    fn shown(cx: &mut TestAppContext) -> (Entity<HintToolbar>, Rc<std::cell::RefCell<Vec<SharedString>>>, VisualTestContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (_, mut cx) = cx.add_window_view(|_, _| Owner);
        let pressed = Rc::new(std::cell::RefCell::new(Vec::new()));
        let press = {
            let pressed = pressed.clone();
            move |toolbar: &Entity<HintToolbar>, id: SharedString, window: &mut Window, cx: &mut App| {
                pressed.borrow_mut().push(id.clone());
                if id.ends_with("Menu") {
                    let rows = ["One", "Two"].map(|name| ListEntry::Item(ListItem::new(format!("{id}{name}"), name)));
                    let menu = HintToolbar::menu(toolbar, rows.into(), |_, _| false, cx);
                    let pressed = pressed.clone();
                    let perform = move |id: SharedString, _: &mut Window, _: &mut App| pressed.borrow_mut().push(id);
                    HintToolbar::show_menu(toolbar, id, menu, perform, |_| {}, window, cx);
                }
            }
        };
        let buttons = vec![
            HintButton::new("FirstMenu", "First").icon("expui/codeInsight/intentionBulb.svg").menu(),
            HintButton::new("SecondMenu", "Second").menu(),
            HintButton::new("Act", "Act").icon("expui/actions/reformatCode.svg"),
            HintButton::new("Off", "Off").icon("expui/actions/reformatCode.svg").enabled(false),
        ];
        let toolbar = cx.update(|window, cx| HintToolbar::open(buttons, "Test", |_| gpui::point(px(300.), px(200.)), press, window, cx));
        cx.run_until_parked();
        let handle = toolbar.read_with(&cx, |toolbar, _| toolbar.window()).expect("the toolbar's window");
        let mut inside = VisualTestContext::from_window(handle, &mut cx);
        inside.simulate_mouse_move(gpui::point(px(2.), px(2.)), None, Modifiers::none());
        (toolbar, pressed, inside)
    }

    /// The middle of a button; that with a text is as wide as the others leave it.
    fn middle(toolbar: &Entity<HintToolbar>, button: usize, cx: &mut VisualTestContext) -> Point<Pixels> {
        let width = toolbar.read_with(cx, |toolbar, _| toolbar.size.width);
        gpui::point(px([20., width / 2. - 13., width - 46., width - 20.][button]), px(17.))
    }

    fn over(toolbar: &Entity<HintToolbar>, button: usize, cx: &mut VisualTestContext) {
        let at = middle(toolbar, button, cx);
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.run_until_parked_with_frame();
    }

    fn after(milliseconds: u64, cx: &mut VisualTestContext) {
        cx.advance_clock(Duration::from_millis(milliseconds));
        cx.run_until_parked_with_frame();
    }

    fn open(toolbar: &Entity<HintToolbar>, cx: &mut VisualTestContext) -> Option<SharedString> {
        toolbar.read_with(cx, |toolbar, _| toolbar.open_menu().cloned())
    }

    #[gpui::test]
    fn a_menu_opens_under_a_resting_mouse_and_its_button_has_no_tooltip_until_the_mouse_moves(cx: &mut TestAppContext) {
        let (toolbar, _, mut cx) = shown(cx);
        over(&toolbar, 0, &mut cx);
        after(290, &mut cx);
        assert_eq!(open(&toolbar, &mut cx), None);
        after(20, &mut cx);
        assert_eq!(open(&toolbar, &mut cx).as_deref(), Some("FirstMenu"));
        after(1000, &mut cx);
        assert_eq!(cx.update(|_, cx| crate::help_tooltip::describe_shown(cx)), Vec::<String>::new());
        cx.simulate_mouse_move(gpui::point(px(22.), px(17.)), None, Modifiers::none());
        after(1000, &mut cx);
        assert_eq!(cx.update(|_, cx| crate::help_tooltip::describe_shown(cx)).len(), 1);
        // The next one opens sooner.
        over(&toolbar, 1, &mut cx);
        after(30, &mut cx);
        assert_eq!(open(&toolbar, &mut cx).as_deref(), Some("FirstMenu"));
        after(20, &mut cx);
        assert_eq!(open(&toolbar, &mut cx).as_deref(), Some("SecondMenu"));
    }

    #[gpui::test]
    fn an_action_closes_the_menu_and_a_click_on_its_button_too(cx: &mut TestAppContext) {
        let (toolbar, pressed, mut cx) = shown(cx);
        over(&toolbar, 0, &mut cx);
        after(310, &mut cx);
        over(&toolbar, 2, &mut cx);
        after(290, &mut cx);
        assert!(open(&toolbar, &mut cx).is_some());
        after(20, &mut cx);
        assert_eq!(open(&toolbar, &mut cx), None);
        assert_eq!(*pressed.borrow(), ["FirstMenu"]);

        let [first, act, off] = [0, 2, 3].map(|button| middle(&toolbar, button, &mut cx));
        cx.simulate_click(first, Modifiers::none());
        assert_eq!(open(&toolbar, &mut cx).as_deref(), Some("FirstMenu"));
        cx.simulate_click(first, Modifiers::none());
        assert_eq!(open(&toolbar, &mut cx), None);
        cx.simulate_click(act, Modifiers::none());
        cx.simulate_click(off, Modifiers::none());
        assert_eq!(*pressed.borrow(), ["FirstMenu", "FirstMenu", "Act"]);
    }

    #[gpui::test]
    fn tab_goes_through_the_buttons_that_are_enabled(cx: &mut TestAppContext) {
        let (toolbar, pressed, mut cx) = shown(cx);
        cx.simulate_click(gpui::point(px(20.), px(17.)), Modifiers::none());
        let mut go = |forward: bool| {
            cx.update(|_, cx| HintToolbar::go_to_menu(&toolbar, forward, cx));
            cx.run_until_parked();
            open(&toolbar, &mut cx).map(String::from)
        };
        let forward: Vec<_> = (0..3).filter_map(|_| go(true)).collect();
        assert_eq!(forward, ["SecondMenu", "Act", "FirstMenu"]);
        assert_eq!([go(false), go(false)], ["Act", "SecondMenu"].map(|id| Some(id.to_owned())));
        assert!(!pressed.borrow().iter().any(|id| id == "Act"));
    }

    #[gpui::test]
    fn its_menu_moves_and_closes_with_it(cx: &mut TestAppContext) {
        let (toolbar, _, mut cx) = shown(cx);
        cx.simulate_click(gpui::point(px(20.), px(17.)), Modifiers::none());
        let menu = |cx: &mut VisualTestContext| {
            toolbar.read_with(cx, |toolbar, cx| toolbar.open.as_ref().and_then(|(_, menu)| menu.first_bounds(cx))).map(|menu| menu.origin)
        };
        let before = (toolbar.read_with(&cx, |toolbar, _| toolbar.bounds()).origin, menu(&mut cx).expect("the menu"));
        cx.update(|window, cx| {
            let to = before.0 + gpui::point(px(0.), px(44.));
            toolbar.update(cx, |toolbar, cx| toolbar.move_to(to, window, cx));
        });
        let after = (toolbar.read_with(&cx, |toolbar, _| toolbar.bounds()).origin, menu(&mut cx).expect("the menu"));
        assert_eq!(after.0 - before.0, after.1 - before.1);
        assert_ne!(after.0, before.0);
        cx.update(|_, cx| toolbar.update(cx, |toolbar, cx| toolbar.close(cx)));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
    }

    #[test]
    fn a_menu_goes_under_the_toolbar_unless_the_screen_ends_there() {
        let toolbar = bounds(point(100., 100.), size(244., 34.));
        let screen = Some(bounds(point(0., 0.), size(1000., 600.)));
        assert_eq!(menu_place(toolbar, size(300., 100.), screen), point(101., 136.));
        let right = bounds(point(740., 100.), size(244., 34.));
        assert_eq!(menu_place(right, size(300., 100.), screen), point(685., 136.));
        let low = bounds(point(100., 550.), size(244., 34.));
        assert_eq!(menu_place(low, size(300., 100.), screen), point(101., 450.));
        assert_eq!(menu_place(low, size(300., 100.), None), point(101., 586.));
    }

    #[gpui::test]
    fn it_grows_with_its_buttons_and_keeps_its_size_when_they_get_smaller(cx: &mut TestAppContext) {
        let (toolbar, _, mut cx) = shown(cx);
        let before = toolbar.read_with(&cx, |toolbar, _| toolbar.bounds());
        let mut set = |name: &'static str| {
            cx.update(|window, cx| {
                let buttons = vec![HintButton::new("SecondMenu", name).menu().arrow().selected(true)];
                toolbar.update(cx, |toolbar, cx| toolbar.set_buttons(buttons, window, cx));
            });
            cx.run_until_parked_with_frame();
            toolbar.read_with(&cx, |toolbar, _| toolbar.bounds())
        };
        let grown = set("A name that is far longer than all of the buttons there were before");
        assert!(grown.size.width > before.size.width);
        assert_eq!((grown.origin, grown.size.height), (before.origin, before.size.height));
        assert_eq!(set("Short"), grown);
    }

    #[gpui::test]
    fn menus_may_open_by_a_click_only(cx: &mut TestAppContext) {
        let (toolbar, pressed, mut cx) = shown(cx);
        toolbar.update(&mut cx, |toolbar, _| toolbar.open_menus_by_click());
        over(&toolbar, 0, &mut cx);
        after(1000, &mut cx);
        assert_eq!(open(&toolbar, &mut cx), None);
        let at = middle(&toolbar, 0, &mut cx);
        cx.simulate_click(at, Modifiers::none());
        assert_eq!(open(&toolbar, &mut cx).as_deref(), Some("FirstMenu"));
        assert_eq!(*pressed.borrow(), ["FirstMenu"]);
        // Its button's left bottom corner.
        let (corner, bounds) = toolbar.read_with(&cx, |toolbar, _| (toolbar.pressed_corner(), toolbar.bounds()));
        assert!(bounds.contains(&corner) && corner.y > bounds.center().y);
    }
}
