// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/plaf/beg/BegMenuItemUI.java
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/ActionMenu.kt
// - platform/platform-api/src/com/intellij/openapi/ui/JBPopupMenuDragSupport.kt

//! What the mouse does to an open menu, from its own windows and from the window it belongs to, which has the mouse while a button
//! pressed there is held.

use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, DispatchPhase, IntoElement, IsZero as _, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollEvent, Styled as _, WeakEntity, Window,
};

use super::{MenuEntry, MenuItem, POPUP_INSET_X, POPUP_INSET_Y, PopupMenu, entry_height};

/// How far and for how long the mouse is dragged from the press that opened a menu for the release to choose an item, with another
/// button than the left one (`popup.menu.drag.distance.threshold.mac` and `.linux`, `popup.menu.drag.time.threshold`).
const DRAG_DISTANCE: f32 = 10.;
const DRAG_TIME: Duration = Duration::from_millis(100);
/// `UsabilityHelper`: how long the mouse goes elsewhere than to the submenu before the item under it is taken, and how far back from
/// where it was nearest counts as that at once (`MOVING_AWAY_THRESHOLD`).
const AWAY_TIME: Duration = Duration::from_millis(50);
const AWAY_DISTANCE: f32 = 16.;

/// Whether a menu opens as the button is let go, and only the left button chooses.
const IS_WINDOWS: bool = cfg!(target_os = "windows");

/// What a menu knows of the mouse.
#[derive(Default)]
pub(super) struct MenuMouse {
    session: Option<DragSession>,
    ways: Vec<Way>,
    /// The item that a button is held on in the menu's own windows.
    pressed: Option<Option<(usize, usize)>>,
    /// Whether the mouse was dragged over an item (`JMenuItem.isMouseDragged`).
    is_dragged: bool,
    /// Shows once the right button is let go.
    waits: bool,
}

/// Whether the button that asks for menus is held where that opens them once it is let go.
#[cfg(target_os = "windows")]
fn is_right_held() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    // SAFETY: they only read the state of the input.
    unsafe {
        let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_LBUTTON } else { VK_RBUTTON };
        GetAsyncKeyState(button.into()) < 0
    }
}

#[cfg(not(any(target_os = "windows", test)))]
fn is_right_held() -> bool {
    false
}

#[cfg(all(test, not(target_os = "windows")))]
thread_local! {
    static RIGHT_HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, not(target_os = "windows")))]
fn is_right_held() -> bool {
    RIGHT_HELD.get()
}

/// From the press that opened a menu (`MenuDragSession`).
struct DragSession {
    from: Point<Pixels>,
    since: Instant,
    furthest: Option<f32>,
}

/// The mouse's way from an item to its submenu, on which it may cross other items (`ActionMenu`'s `UsabilityHelper`).
struct Way {
    level: usize,
    index: usize,
    start: Point<Pixels>,
    /// The upper and lower end of the submenu's side that is nearer.
    target: Option<[Point<Pixels>; 2]>,
    /// The nearest that the mouse came to that side.
    nearest: f32,
    last: (Point<Pixels>, bool),
    /// While the mouse goes elsewhere.
    away: Option<gpui::Task<()>>,
    is_done: bool,
}

/// Whether the triangle of `corners` contains `at`.
fn triangle_contains(corners: [Point<Pixels>; 3], at: Point<Pixels>) -> bool {
    let side = |from: Point<Pixels>, to: Point<Pixels>| {
        f32::from(to.x - from.x) * f32::from(at.y - from.y) - f32::from(to.y - from.y) * f32::from(at.x - from.x)
    };
    let [a, b, c] = corners;
    let sides = [side(a, b), side(b, c), side(c, a)];
    sides.iter().all(|&side| side >= 0.) || sides.iter().all(|&side| side <= 0.)
}

impl PopupMenu {
    /// Begins a context menu asked for at `from` on the screen (`prepareForMenuDragSession`).
    pub(super) fn begin_drag_session(&mut self, from: Point<Pixels>, cx: &App) {
        if !IS_WINDOWS {
            self.mouse.session = Some(DragSession { from, since: cx.background_executor().now(), furthest: None });
        }
    }

    /// Has a menu asked for by a press on Windows wait for the release, where it shows (`MouseEvent.isPopupTrigger`).
    pub(super) fn wait_for_release(&mut self) {
        self.mouse.waits = is_right_held();
    }

    /// Whether the menu doesn't show yet.
    pub(super) fn waits_for_release(&mut self, window: &Window) -> bool {
        // Let go before the window had the menu to tell of it.
        if self.mouse.waits && !is_right_held() {
            self.position = window.mouse_position();
            self.mouse.waits = false;
        }
        self.mouse.waits
    }

    /// The item at a point on the screen, by its level and its place there.
    pub(super) fn item_at(&self, at: Point<Pixels>, cx: &App) -> Option<(usize, usize)> {
        let level = self.level_at(at)?;
        let place = at - self.windows[level].place.bounds.origin;
        let width = f32::from(self.windows[level].place.bounds.size.width);
        if !(POPUP_INSET_X..width - POPUP_INSET_X).contains(&f32::from(place.x)) {
            return None;
        }
        let mut top = POPUP_INSET_Y - self.shift(level);
        for (index, entry) in self.level_entries(level)?.iter().enumerate() {
            let bottom = top + entry_height(index, entry, self.look, cx);
            if (top..bottom).contains(&f32::from(place.y)) {
                return matches!(entry, MenuEntry::Item(_)).then_some((level, index));
            }
            top = bottom;
        }
        None
    }

    /// The deepest level with a window at a point on the screen.
    fn level_at(&self, at: Point<Pixels>) -> Option<usize> {
        self.windows.iter().rposition(|window| window.place.bounds.contains(&at))
    }

    /// Where an item is on the screen.
    fn item_bounds(&self, level: usize, index: usize, cx: &App) -> Option<Bounds<Pixels>> {
        let window = self.windows.get(level)?.place.bounds;
        let entries = self.level_entries(level)?;
        let above = POPUP_INSET_Y - self.shift(level) + super::rows_height(&entries[..index], self.look, cx);
        let origin = window.origin + gpui::point(gpui::px(POPUP_INSET_X), gpui::px(above));
        let height = entry_height(index, entries.get(index)?, self.look, cx);
        Some(Bounds::new(origin, gpui::size(window.size.width - gpui::px(2. * POPUP_INSET_X), gpui::px(height))))
    }

    fn item(&self, (level, index): (usize, usize)) -> Option<&MenuItem> {
        match self.level_entries(level)?.get(index)? {
            MenuEntry::Item(item) => Some(item),
            _ => None,
        }
    }

    /// The mouse moved to `at` on the screen, with a button held or not.
    pub(super) fn mouse_moved(&mut self, at: Point<Pixels>, dragging: bool, cx: &mut Context<Self>) {
        if self.mouse.waits {
            return;
        }
        match self.level_at(at).filter(|&level| self.max_shift(level, cx) > 0.) {
            Some(level) => self.mouse_at_edge(level, f32::from(at.y - self.windows[level].place.bounds.top()), cx),
            None => self.edge_scroll = None,
        }
        if self.is_on_the_way(at, dragging, cx) {
            return;
        }
        let over = self.item_at(at, cx).and_then(|place| Some((place, self.item(place)?)));
        let over = over.map(|(place, item)| (place, item.submenu.is_some(), item.enabled));
        match over {
            // A disabled submenu's item isn't armed (`BasicMenuUI`), others are.
            Some(((level, index), is_group, enabled)) if !is_group || enabled => {
                if !is_group {
                    self.mouse.is_dragged = dragging;
                    // `onMenuDragged`.
                    if let Some(session) = self.mouse.session.as_mut().filter(|_| dragging) {
                        let from = (at - session.from).map(|by| f32::from(by).abs());
                        session.furthest = Some(session.furthest.unwrap_or(0.).max(from.x).max(from.y));
                    }
                }
                self.hover_item(level, index, dragging, cx);
            }
            // `MenuSelectionManager.processMouseEvent` tells only the item under a dragged mouse.
            _ if dragging => {}
            _ => self.mouse_out(cx),
        }
    }

    /// Whether the mouse goes to an open submenu, and the items on its way are left alone.
    fn is_on_the_way(&mut self, at: Point<Pixels>, dragging: bool, cx: &mut Context<Self>) -> bool {
        let armed = &self.armed;
        self.mouse.ways.retain(|way| armed.get(way.level) == Some(&Some(way.index)));
        for level in 0..self.armed.len() {
            let Some(index) = self.armed[level] else { continue };
            let is_group = self.item((level, index)).is_some_and(|item| item.submenu.is_some() && item.enabled);
            if is_group && !self.mouse.ways.iter().any(|way| way.level == level) {
                let last = (at, dragging);
                self.mouse.ways.push(Way { level, index, start: at, target: None, nearest: 0., last, away: None, is_done: false });
            }
        }
        for number in 0..self.mouse.ways.len() {
            let (level, index) = (self.mouse.ways[number].level, self.mouse.ways[number].index);
            let submenu = self.windows.get(level + 1).map(|window| window.place.bounds);
            let item = self.item_bounds(level, index, cx);
            let way = &mut self.mouse.ways[number];
            if way.is_done {
                continue;
            }
            // `computeTargetPointsIfPossible`: none for a way that starts over or under the submenu.
            if let (None, Some(submenu)) = (way.target, submenu) {
                let side = if way.start.x < submenu.left() {
                    Some(submenu.left())
                } else {
                    (way.start.x > submenu.right()).then_some(submenu.right())
                };
                if let Some(x) = side {
                    way.target = Some([gpui::point(x, submenu.top()), gpui::point(x, submenu.bottom())]);
                    way.nearest = f32::from(x - way.start.x).abs();
                }
            }
            let Some([upper, lower]) = way.target else { continue };
            let is_on_item = item.is_some_and(|item| item.contains(&at));
            let distance = f32::from(upper.x - at.x).abs();
            if !is_on_item {
                way.nearest = way.nearest.min(distance);
            }
            let is_away = distance >= way.nearest + AWAY_DISTANCE;
            way.last = (at, dragging);
            if is_on_item || !is_away && triangle_contains([way.start, upper, lower], at) {
                way.away = None;
            } else if way.away.is_none() {
                way.away = Some(cx.spawn(async move |menu, cx| {
                    cx.background_executor().timer(AWAY_TIME).await;
                    let take = |menu: &mut Self, cx: &mut Context<Self>| {
                        let Some(way) = menu.mouse.ways.iter_mut().find(|way| (way.level, way.index) == (level, index)) else { return };
                        way.is_done = true;
                        let (at, dragging) = way.last;
                        menu.mouse_moved(at, dragging, cx);
                    };
                    menu.update(cx, take).ok();
                }));
            }
            return true;
        }
        false
    }

    /// A button is pressed in one of the menu's windows.
    fn mouse_pressed(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let place = self.item_at(at, cx);
        self.mouse.pressed = Some(place);
        self.mouse.is_dragged = false;
        // `BasicMenuUI`'s `mousePressed`: the submenu waits anew.
        if let Some((level, index)) = place
            && self.armed.len() == level + 1
            && self.armed[level] == Some(index)
            && self.item((level, index)).is_some_and(|item| item.submenu.is_some() && item.enabled)
        {
            self.open_submenu_later(cx);
        }
    }

    /// A button is let go at `at` on the screen, in one of the menu's windows (`is_own`) or in its owner's. Whether it was for an item.
    fn mouse_released(&mut self, at: Point<Pixels>, event: &MouseUpEvent, is_own: bool, cx: &mut Context<Self>) -> bool {
        let pressed = self.mouse.pressed.take();
        let is_dragged = std::mem::take(&mut self.mouse.is_dragged);
        // `RealClickDetector`: what opened the menu may be let go over it.
        let counts = if is_own { pressed.is_some() || IS_WINDOWS } else { is_dragged };
        let place = self.item_at(at, cx);
        let is_group = |place| self.item(place).is_some_and(|item| item.submenu.is_some());
        // `BasicMenuUI`'s `mouseReleased`: from a submenu's item to nothing.
        if pressed.flatten().is_some_and(is_group) && place.is_none() && self.level_at(at).is_none_or(|level| level == 0) {
            cx.emit(super::PopupMenuEvent::Dismissed);
            return false;
        }
        let Some(place) = place.filter(|_| counts) else { return false };
        let is_on = !IS_WINDOWS && crate::advanced_settings::MENU_ITEMS_ON_RELEASE.is_on();
        if !is_group(place) && (event.button == MouseButton::Left || is_on && self.is_click_or_drag(cx)) {
            self.choose(place.0, place.1, Some(event.modifiers), cx);
        }
        true
    }

    /// `MenuDragSession.isClickOrNoticeableDrag`.
    fn is_click_or_drag(&self, cx: &App) -> bool {
        self.mouse.session.as_ref().is_none_or(|session| {
            let time = cx.background_executor().now().duration_since(session.since);
            session.furthest.is_none_or(|distance| distance >= DRAG_DISTANCE && time >= DRAG_TIME)
        })
    }

    /// Whether the menu has an item or a submenu at a point on the screen.
    pub(crate) fn takes(&self, at: Point<Pixels>, cx: &App) -> bool {
        self.item_at(at, cx).is_some() || self.level_at(at).is_some_and(|level| level > 0)
    }
}

/// In a window of the menu's: tells the menu of the mouse there.
pub(super) fn own_mouse(menu: WeakEntity<PopupMenu>) -> impl IntoElement {
    let listen = move |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        let on_screen = |window: &Window, at: Point<Pixels>| window.bounds().origin + at;
        let (moved, left, pressed, released) = (menu.clone(), menu.clone(), menu.clone(), menu);
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture {
                let at = on_screen(window, event.position);
                moved.update(cx, |menu, cx| menu.mouse_moved(at, event.pressed_button.is_some(), cx)).ok();
            }
        });
        window.on_mouse_event(move |event: &MouseExitEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture {
                let at = on_screen(window, event.position);
                left.update(cx, |menu, cx| menu.mouse_moved(at, event.pressed_button.is_some(), cx)).ok();
            }
        });
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture {
                let at = on_screen(window, event.position);
                pressed.update(cx, |menu, cx| menu.mouse_pressed(at, cx)).ok();
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture {
                let at = on_screen(window, event.position);
                released.update(cx, |menu, cx| menu.mouse_released(at, event, true, cx)).ok();
            }
        });
    };
    gpui::canvas(|_, _, _| (), listen).absolute().size_0()
}

/// In the window that an open menu belongs to: a press or a turn of the wheel there closes it with `dismiss`, except for a press
/// where `spares` says so, and is for what is under the mouse as well (`BasicPopupMenuUI`'s `MouseGrabber`; no theme has
/// `PopupMenu.consumeEventOnClose`). The mouse dragged from there on chooses in the menu.
pub(crate) fn owner_mouse(
    menu: Option<WeakEntity<PopupMenu>>,
    spares: impl Fn(Point<Pixels>) -> bool + 'static,
    dismiss: impl Fn(&mut App) + Clone + 'static,
) -> impl IntoElement {
    let listen = move |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        let on_screen = |window: &Window, at: Point<Pixels>| window.bounds().origin + at;
        let turned = dismiss.clone();
        // Once the event is through, for a menu that it opens in the place of this one.
        window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && !spares(event.position) {
                let dismiss = dismiss.clone();
                cx.defer(move |cx| dismiss(cx));
            }
        });
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture && !event.delta.pixel_delta(gpui::px(1.), window.viewport_size()).is_zero() {
                let dismiss = turned.clone();
                cx.defer(move |cx| dismiss(cx));
            }
        });
        let Some(menu) = menu else { return };
        let released = menu.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture {
                let at = on_screen(window, event.position);
                menu.update(cx, |menu, cx| menu.mouse_moved(at, event.pressed_button.is_some(), cx)).ok();
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture {
                let at = on_screen(window, event.position);
                let is_taken = released.update(cx, |menu, cx| match menu.mouse.waits {
                    true => {
                        if event.button == MouseButton::Right {
                            (menu.position, menu.mouse.waits) = (event.position, false);
                            cx.notify();
                        }
                        false
                    }
                    false => menu.mouse_released(at, event, false, cx),
                });
                if is_taken.unwrap_or(false) {
                    cx.stop_propagation();
                }
            }
        });
    };
    gpui::canvas(|_, _, _| (), listen).absolute().size_0()
}

#[cfg(test)]
mod tests {
    use gpui::{
        Entity, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, TestAppContext, VisualTestContext, div,
        point, px,
    };

    use super::*;
    use crate::popup_menu::{ContextMenu, SUBMENU_DELAY};

    /// A window with a context menu, which tells of what was chosen and pressed.
    struct Host {
        menu: ContextMenu,
        log: Vec<String>,
        is_hovered: bool,
    }

    impl gpui::Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .id("host")
                .size_full()
                .on_mouse_down(MouseButton::Left, cx.listener(|host, _, _, _| host.log.push("pressed".into())))
                .on_hover(cx.listener(|host, hovered, _, _| host.is_hovered = *hovered))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|host, event: &MouseDownEvent, window, cx| {
                        let chosen = |host: &mut Self, id: gpui::SharedString, _: &mut Window, _: &mut Context<Self>| {
                            host.log.push(format!("chose {id}"));
                        };
                        ContextMenu::show(host, |host| &mut host.menu, entries(), event.position, chosen, window, cx);
                    }),
                )
                .children(self.menu.render(window))
        }
    }

    fn entries() -> Vec<MenuEntry> {
        let item = |name: &'static str| MenuEntry::Item(MenuItem::new(name, name));
        let group = |name: &'static str, entries| MenuEntry::Item(MenuItem { submenu: Some(entries), ..MenuItem::new(name, name) });
        vec![
            item("One"),
            group("Two", vec![item("Two A"), group("Two B", vec![item("Deep 1"), item("Deep 2")]), item("Two C")]),
            MenuEntry::Item(MenuItem { enabled: false, ..MenuItem::new("Three", "Three") }),
            MenuEntry::Separator,
            item("Four"),
            group("Five", vec![item("Five A"), item("Five B")]),
        ]
    }

    const AT: Point<Pixels> = point(px(40.), px(30.));
    const BESIDE: Point<Pixels> = point(px(10.), px(300.));

    struct Fixture {
        host: Entity<Host>,
        cx: VisualTestContext,
    }

    impl Fixture {
        fn new(cx: &mut TestAppContext) -> Self {
            cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
            let (host, cx) = cx.add_window_view(|_, _| Host { menu: ContextMenu::default(), log: Vec::new(), is_hovered: false });
            Self { host, cx }
        }

        fn menu(&self) -> Option<Entity<PopupMenu>> {
            self.host.read_with(&self.cx, |host, _| host.menu.open.as_ref().and_then(|open| open.menu.clone()))
        }

        /// The armed items of the levels, `+` for an open level without one, and what happened since the last time.
        fn state(&mut self) -> String {
            self.cx.run_until_parked_with_frame();
            let armed = self.menu().map(|menu| {
                menu.read_with(&self.cx, |menu, _| {
                    let name = |(level, index): (usize, &Option<usize>)| match index {
                        Some(index) => menu.item((level, *index)).expect("an item").text.to_string(),
                        None => "+".into(),
                    };
                    menu.armed.iter().enumerate().map(name).collect::<Vec<_>>().join(" > ")
                })
            });
            let windows = self.cx.update(|_, cx| cx.windows().len());
            assert_eq!(windows, 1 + armed.as_ref().map_or(0, |armed| armed.split(" > ").count()));
            let log = self.host.update(&mut self.cx, |host, _| std::mem::take(&mut host.log));
            format!("{}{}", armed.unwrap_or("closed".into()), log.into_iter().map(|line| format!(", {line}")).collect::<String>())
        }

        fn wait(&mut self, time: Duration) {
            self.cx.run_until_parked_with_frame();
            self.cx.advance_clock(time);
            self.cx.run_until_parked_with_frame();
        }

        /// The middle of an item that shows, in the host's window.
        fn item(&mut self, name: &str) -> Point<Pixels> {
            self.cx.run_until_parked_with_frame();
            let menu = self.menu().expect("a menu");
            let on_screen = menu.read_with(&self.cx, |menu, cx| {
                let items = (0..menu.windows.len()).flat_map(|level| {
                    let count = menu.level_entries(level).map_or(0, <[MenuEntry]>::len);
                    (0..count).map(move |index| (level, index))
                });
                let (level, index) = items.into_iter().find(|&at| menu.item(at).is_some_and(|item| item.text == name)).expect(name);
                let bounds = menu.item_bounds(level, index, cx).expect("bounds");
                point(bounds.left() + px(30.), bounds.center().y)
            });
            on_screen - self.cx.update(|window, _| window.bounds().origin)
        }

        fn press(&mut self, button: MouseButton, position: Point<Pixels>) {
            self.cx.simulate_event(MouseDownEvent { button, position, click_count: 1, ..Default::default() });
            self.cx.run_until_parked_with_frame();
        }

        #[cfg(not(target_os = "windows"))]
        fn drag(&mut self, button: MouseButton, position: Point<Pixels>) {
            self.cx.simulate_event(MouseMoveEvent { position, pressed_button: Some(button), modifiers: gpui::Modifiers::none() });
        }

        fn release(&mut self, button: MouseButton, position: Point<Pixels>) {
            self.cx.simulate_event(MouseUpEvent { button, position, click_count: 1, ..Default::default() });
        }

        /// Opens the menu with a click.
        fn open(&mut self) {
            self.press(MouseButton::Right, AT);
            self.release(MouseButton::Right, AT);
            assert_eq!(self.state(), "+");
        }

        /// The mouse moves over the menu's own windows, or over the host's.
        fn hover(&mut self, position: Point<Pixels>) {
            self.own(|menu, at, cx| menu.mouse_moved(at, false, cx), position);
        }

        fn click(&mut self, button: MouseButton, from: Point<Pixels>, to: Point<Pixels>) {
            self.own(|menu, at, cx| menu.mouse_pressed(at, cx), from);
            if from != to {
                self.own(|menu, at, cx| menu.mouse_moved(at, true, cx), to);
            }
            let event = MouseUpEvent { button, ..Default::default() };
            self.own(|menu, at, cx| _ = menu.mouse_released(at, &event, true, cx), to);
        }

        fn own(&mut self, act: impl FnOnce(&mut PopupMenu, Point<Pixels>, &mut Context<PopupMenu>), position: Point<Pixels>) {
            let at = position + self.cx.update(|window, _| window.bounds().origin);
            self.menu().expect("a menu").update(&mut self.cx, |menu, cx| act(menu, at, cx));
            self.cx.run_until_parked_with_frame();
        }
    }

    #[cfg(not(target_os = "windows"))]
    const LONG: Duration = Duration::from_millis(150);

    /// What the reference did with the same input.
    #[gpui::test]
    #[cfg(not(target_os = "windows"))]
    fn the_press_that_opens_a_menu_chooses_by_dragging(cx: &mut TestAppContext) {
        const RIGHT: MouseButton = MouseButton::Right;
        let mut test = Fixture::new(cx);
        test.press(RIGHT, AT);
        test.wait(LONG);
        assert_eq!(test.state(), "+");
        let [one, three, four] = ["One", "Three", "Four"].map(|name| test.item(name));
        for (at, state) in [(one, "One"), (three, "Three"), (four - point(px(0.), px(15.)), "Three"), (four, "Four"), (BESIDE, "Four")] {
            test.drag(RIGHT, at);
            assert_eq!(test.state(), state);
        }
        test.drag(RIGHT, four);
        test.release(RIGHT, four);
        assert_eq!(test.state(), "closed, chose Four");

        // Let go beside the menu, it stays open.
        test.press(RIGHT, AT);
        test.wait(LONG);
        test.drag(RIGHT, one);
        test.drag(RIGHT, BESIDE);
        test.release(RIGHT, BESIDE);
        assert_eq!(test.state(), "One");

        // Over a disabled item, it closes.
        test.press(RIGHT, AT);
        test.wait(LONG);
        test.drag(RIGHT, three);
        test.release(RIGHT, three);
        assert_eq!(test.state(), "closed");

        // A submenu opens at once.
        test.press(RIGHT, AT);
        test.wait(LONG);
        let two = test.item("Two");
        test.drag(RIGHT, two);
        assert_eq!(test.state(), "Two > +");
        let two_a = test.item("Two A");
        test.drag(RIGHT, two_a);
        test.wait(LONG);
        assert_eq!(test.state(), "Two > Two A");
        test.release(RIGHT, two);
        assert_eq!(test.state(), "Two > Two A");

        // Too quick, too near, or without a move.
        test.press(RIGHT, AT);
        test.drag(RIGHT, one);
        test.release(RIGHT, one);
        assert_eq!(test.state(), "One");
        test.press(RIGHT, AT);
        test.wait(LONG);
        test.drag(RIGHT, AT + point(px(5.), px(2.)));
        test.release(RIGHT, AT + point(px(5.), px(2.)));
        assert_eq!(test.state(), "One");
        test.press(RIGHT, AT);
        test.wait(LONG);
        test.release(RIGHT, one);
        assert_eq!(test.state(), "+");
    }

    #[gpui::test]
    fn clicks_choose_and_close(cx: &mut TestAppContext) {
        let mut test = Fixture::new(cx);
        let buttons = if IS_WINDOWS { &[MouseButton::Left][..] } else { &[MouseButton::Left, MouseButton::Middle, MouseButton::Right] };
        for &button in buttons {
            test.open();
            let one = test.item("One");
            test.hover(one);
            assert_eq!(test.state(), "One");
            test.click(button, one, one);
            assert_eq!(test.state(), "closed, chose One");
        }
        test.open();
        let [one, two, three, four] = ["One", "Two", "Three", "Four"].map(|name| test.item(name));
        test.click(MouseButton::Left, one, four);
        assert_eq!(test.state(), "closed, chose Four");
        test.open();
        test.click(MouseButton::Left, one, BESIDE);
        assert_eq!(test.state(), "+");
        test.hover(three);
        assert_eq!(test.state(), "Three");
        test.click(MouseButton::Left, three, three);
        assert_eq!(test.state(), "closed");
        // A separator takes the mouse off the item, and no click.
        test.open();
        let separator = four - point(px(0.), px(15.));
        test.hover(four);
        test.hover(separator);
        assert_eq!(test.state(), "+");
        test.click(MouseButton::Left, separator, separator);
        assert_eq!(test.state(), "+");
        // A submenu opens after its time, a click on its item or not.
        test.hover(two);
        test.click(MouseButton::Left, two, two);
        assert_eq!(test.state(), "Two");
        test.wait(SUBMENU_DELAY);
        assert_eq!(test.state(), "Two > +");
        test.click(MouseButton::Left, two, two);
        assert_eq!(test.state(), "Two > +");
        // Also once the mouse left.
        test.open();
        test.hover(two);
        test.hover(BESIDE);
        test.wait(SUBMENU_DELAY);
        assert_eq!(test.state(), "Two > +");
        // From a submenu's item to nothing.
        test.click(MouseButton::Left, two, BESIDE);
        assert_eq!(test.state(), "closed");
    }

    #[gpui::test]
    fn the_window_under_a_menu_gets_the_mouse_too(cx: &mut TestAppContext) {
        let mut test = Fixture::new(cx);
        test.open();
        test.press(MouseButton::Left, BESIDE);
        assert_eq!(test.state(), "closed, pressed");
        test.open();
        test.press(MouseButton::Middle, BESIDE);
        assert_eq!(test.state(), "closed");
        // Another menu opens in its place.
        test.open();
        let before = test.menu();
        test.press(MouseButton::Right, BESIDE);
        assert_eq!(test.state(), "+");
        assert!(test.menu() != before);
        let turn =
            |by: f32| gpui::ScrollEvent { position: BESIDE, delta: gpui::ScrollDelta::Pixels(point(px(0.), px(by))), ..Default::default() };
        test.cx.simulate_event(turn(0.));
        assert_eq!(test.state(), "+");
        test.cx.simulate_event(turn(-5.));
        assert_eq!(test.state(), "closed");
    }

    #[gpui::test]
    fn nothing_beside_a_menu_is_hovered(cx: &mut TestAppContext) {
        let mut test = Fixture::new(cx);
        let is_hovered = |test: &mut Fixture| {
            test.cx.run_until_parked_with_frame();
            test.host.read_with(&test.cx, |host, _| host.is_hovered)
        };
        let move_to = |test: &mut Fixture, position| {
            test.cx.simulate_mouse_move(position, None, gpui::Modifiers::none());
            is_hovered(test)
        };
        assert!(move_to(&mut test, BESIDE));
        test.open();
        // It ends with the menu, not with the next move.
        assert!(!is_hovered(&mut test));
        assert!(!move_to(&mut test, BESIDE));
        let two = test.item("Two");
        test.hover(two);
        test.wait(SUBMENU_DELAY);
        assert_eq!(test.state(), "Two > +");
        assert!(!move_to(&mut test, BESIDE));
        test.press(MouseButton::Left, BESIDE);
        test.release(MouseButton::Left, BESIDE);
        assert_eq!(test.state(), "closed, pressed");
        assert!(is_hovered(&mut test));
        // Another in its place.
        test.open();
        test.press(MouseButton::Right, BESIDE);
        assert_eq!(test.state(), "+");
        assert!(!move_to(&mut test, AT));
        test.own(|_, _, cx| cx.emit(crate::popup_menu::PopupMenuEvent::Dismissed), AT);
        assert_eq!(test.state(), "closed");
        assert!(is_hovered(&mut test));
    }

    /// What the reference did, 20 ms after each move.
    #[gpui::test]
    fn the_way_to_a_submenu_crosses_other_items(cx: &mut TestAppContext) {
        let mut test = Fixture::new(cx);
        let step = Duration::from_millis(20);
        let begin = |test: &mut Fixture| {
            test.open();
            let two = test.item("Two");
            test.hover(two);
            test.wait(SUBMENU_DELAY);
            assert_eq!(test.state(), "Two > +");
            two
        };
        let two = begin(&mut test);
        let low = test.item("Two C") - point(px(20.), px(0.));
        for number in 1..=8 {
            let part = number as f32 / 8.;
            test.hover(two + point((low.x - two.x) * part, (low.y - two.y) * part));
            test.wait(step);
            assert_eq!(test.state(), "Two > +", "{number} of 8");
        }
        test.wait(3 * step);
        assert_eq!(test.state(), "Two > Two C");

        // Straight down, the mouse doesn't go there.
        let two = begin(&mut test);
        let states = [(12., "Two > +"), (24., "Two > +"), (36., "Two > +"), (48., "Two > +"), (60., "Four")];
        for (down, state) in states {
            test.hover(two + point(px(0.), px(down)));
            assert_eq!(test.state(), state, "{down} down");
            test.wait(step);
        }

        // Nor on the way back.
        let two = begin(&mut test);
        for (x, y) in [(10., 6.), (20., 12.), (30., 18.), (40., 24.), (28., 27.), (16., 30.)] {
            test.hover(two + point(px(x), px(y)));
            test.wait(step);
            assert_eq!(test.state(), "Two > +", "at {x}, {y}");
        }
        test.wait(3 * step);
        assert_eq!(test.state(), "Three");
    }

    #[gpui::test]
    fn back_from_a_submenu(cx: &mut TestAppContext) {
        let mut test = Fixture::new(cx);
        test.open();
        let [one, two] = ["One", "Two"].map(|name| test.item(name));
        test.hover(two);
        test.wait(SUBMENU_DELAY);
        let two_b = test.item("Two B");
        test.hover(two_b);
        test.wait(AWAY_TIME);
        assert_eq!(test.state(), "Two > Two B");
        test.wait(SUBMENU_DELAY);
        assert_eq!(test.state(), "Two > Two B > +");
        let deep = test.item("Deep 1");
        test.hover(deep);
        test.wait(AWAY_TIME);
        assert_eq!(test.state(), "Two > Two B > Deep 1");
        test.hover(two);
        test.wait(SUBMENU_DELAY);
        assert_eq!(test.state(), "Two > Two B > +");
        test.hover(BESIDE);
        assert_eq!(test.state(), "Two > Two B > +");
        test.hover(one);
        assert_eq!(test.state(), "One");
    }

    #[gpui::test]
    #[cfg(not(target_os = "windows"))]
    fn on_windows_a_menu_opens_on_release(cx: &mut TestAppContext) {
        let mut test = Fixture::new(cx);
        RIGHT_HELD.set(true);
        test.press(MouseButton::Right, AT);
        test.wait(LONG);
        let shown = |test: &Fixture| test.menu().expect("a menu").read_with(&test.cx, |menu, _| (menu.windows.len(), menu.position));
        assert_eq!(shown(&test).0, 0);
        test.drag(MouseButton::Right, BESIDE);
        test.release(MouseButton::Right, BESIDE);
        RIGHT_HELD.set(false);
        assert_eq!(test.state(), "+");
        assert_eq!(shown(&test), (1, BESIDE));
    }
}
