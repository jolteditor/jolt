// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/platform/ide/menu/FloatingMenuBarFlavor.kt
// - platform/platform-impl/src/com/intellij/platform/ide/menu/IdeJMenuBar.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/ClockPanel.java

//! The menu bar of a window in full screen whose system has none: a thin strip at the top edge that unfolds while the mouse is over
//! it or one of its menus is open, with a clock and a button to leave full screen at its right.

use std::f32::consts::{FRAC_1_SQRT_2, PI};
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, DispatchPhase, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, MouseDownEvent, MouseExitEvent, MouseMoveEvent, ParentElement as _, Pixels, Render, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, canvas, div, point, px, size,
};

use crate::java2d::{self, Paint, Segment, Stroke, StrokeControl};
use crate::menu_bar::{self, Header, MenuBar, MenuBarEvent, MenuSource, Names};
use crate::window_header;
use crate::{ActiveTheme as _, Theme};

/// `COLLAPSED_HEIGHT`.
const COLLAPSED_HEIGHT: f32 = 2.;
/// `MyAnimator`: from one state to the next, and from one frame to the next.
const ANIMATION: Duration = Duration::from_millis(300);
const FRAME: Duration = Duration::from_millis(16);
/// The row under the names (`DarculaMenuBarBorder.getBorderInsets`), whether a line is there or not.
const BORDER: f32 = 1.;

/// `IdeMenuBarState`, but for the one outside of full screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Collapsing,
    Collapsed,
    Expanding,
    Expanded,
}

pub enum FloatingMenuBarEvent {
    /// An item of a menu was chosen.
    Chosen(gpui::SharedString),
    /// The button to leave full screen was pressed.
    ExitFullScreen,
}

/// A time of the day for the clock, from 0 to 23 hours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockTime {
    pub hours: u32,
    pub minutes: u32,
    /// The clock goes to 24, rather than twice to 12 (`DateTimeFormatManager.isUse24HourTime`).
    pub to_24: bool,
}

pub struct FloatingMenuBar {
    bar: Entity<MenuBar>,
    source: MenuSource,
    state: State,
    /// How far the change to the next state is.
    progress: f32,
    animation: Option<Task<()>>,
    /// Stays as it is, whatever the mouse does.
    is_held: bool,
    /// One of its menus is open, or was until just now.
    activated: bool,
    /// While a button is held: whether it was pressed on the bar.
    pressed_inside: Option<bool>,
    /// Where it was drawn last, in the window.
    area: Bounds<Pixels>,
    /// What the clock shows in place of the time.
    time: Option<ClockTime>,
    /// The clock's next minute.
    tick: Option<Task<()>>,
    button_hovered: bool,
    button_pressed: bool,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<FloatingMenuBarEvent> for FloatingMenuBar {}

impl FloatingMenuBar {
    /// One that folds, as when its window has just gone to full screen.
    pub fn new(source: MenuSource, cx: &mut Context<Self>) -> Self {
        let bar = cx.new(|_| MenuBar::new(source.clone()));
        let chosen = cx.subscribe(&bar, |_, _, event, cx| {
            let MenuBarEvent::Chosen(id) = event;
            cx.emit(FloatingMenuBarEvent::Chosen(id.clone()));
        });
        let opened = cx.observe(&bar, |this, _, cx| this.activation_changed(cx));
        let mut this = Self {
            bar,
            source,
            state: State::Collapsing,
            progress: 0.,
            animation: None,
            is_held: false,
            activated: false,
            pressed_inside: None,
            area: Bounds::default(),
            time: None,
            tick: None,
            button_hovered: false,
            button_pressed: false,
            _subscriptions: [chosen, opened],
        };
        this.go_to(State::Collapsing, cx);
        this
    }

    /// Its menus, for the keys that open them.
    pub fn bar(&self) -> &Entity<MenuBar> {
        &self.bar
    }

    /// Has the clock stand still.
    pub fn stop_clock(&mut self, at: ClockTime, cx: &mut Context<Self>) {
        self.time = Some(at);
        cx.notify();
    }

    /// Stays unfolded, folded or on its way between, whatever the mouse does.
    pub fn hold_at(&mut self, progress: f32, cx: &mut Context<Self>) {
        self.is_held = true;
        match progress {
            p if p <= 0. => self.stay(State::Collapsed, 0., cx),
            p if p >= 1. => self.stay(State::Expanded, 1., cx),
            p => self.stay(State::Expanding, p, cx),
        }
    }

    fn stay(&mut self, state: State, progress: f32, cx: &mut Context<Self>) {
        (self.state, self.progress, self.animation) = (state, progress, None);
        cx.notify();
    }

    /// For the debug port: its state and how high it is, and [`MenuBar::debug_state`].
    pub fn debug_state(&self, window: &Window, cx: &App) -> String {
        format!("{:?} {} high | {}", self.state, self.height(cx), self.bar.read(cx).debug_state(window, cx))
    }

    fn is_in_progress(&self) -> bool {
        matches!(self.state, State::Collapsing | State::Expanding)
    }

    /// How high it is now (`FloatingMenuBarFlavor.getPreferredSize`).
    pub fn height(&self, cx: &App) -> Pixels {
        let full = full_height(cx);
        px(match self.state {
            State::Collapsed => COLLAPSED_HEIGHT,
            State::Expanded => full,
            State::Collapsing => COLLAPSED_HEIGHT + ((1. - self.progress) * (full - COLLAPSED_HEIGHT)).floor(),
            State::Expanding => COLLAPSED_HEIGHT + (self.progress * (full - COLLAPSED_HEIGHT)).floor(),
        })
    }

    /// Starts the way to a state that has one (`restartAnimator`).
    fn go_to(&mut self, state: State, cx: &mut Context<Self>) {
        if self.is_held {
            return;
        }
        (self.state, self.progress) = (state, 0.);
        let frames = (ANIMATION.as_millis() / FRAME.as_millis()) as u32;
        self.animation = Some(cx.spawn(async move |this, cx| {
            for frame in 1..=frames {
                cx.background_executor().timer(ANIMATION / frames).await;
                let step = |this: &mut Self, cx: &mut Context<Self>| {
                    this.progress = (1. - (PI * frame as f32 / frames as f32).cos()) / 2.;
                    if frame == frames {
                        this.state = if this.state == State::Collapsing { State::Collapsed } else { State::Expanded };
                        this.activation_changed(cx);
                    }
                    cx.notify();
                };
                if this.update(cx, step).is_err() {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// `jMenuSelectionChanged`, `MyActionListener`: a menu's name was selected, or none is any more, for which it folds. While
    /// it unfolds that waits.
    fn activation_changed(&mut self, cx: &mut Context<Self>) {
        let is_open = self.bar.read(cx).is_open();
        if is_open {
            self.activated = true;
        } else if self.activated && self.state != State::Expanding {
            self.activated = false;
            if self.state == State::Expanded {
                self.go_to(State::Collapsing, cx);
            }
        }
    }

    /// Opens a menu with the keys, for which it is unfolded at once (`jMenuSelectionChanged`); `open` tells whether there is one.
    fn open_with_keys(&mut self, open: impl FnOnce(&mut MenuBar, &mut Context<MenuBar>) -> bool, cx: &mut Context<Self>) -> bool {
        let before = (self.state, self.progress);
        if self.state == State::Collapsed {
            self.stay(State::Expanded, 1., cx);
        }
        let header = self.header(cx);
        let is_open = self.bar.update(cx, |bar, cx| {
            bar.set_header(Some(header));
            open(bar, cx)
        });
        if !is_open && before.0 == State::Collapsed {
            (self.state, self.progress) = before;
        }
        is_open
    }

    /// [`MenuBar::toggle_first`].
    pub fn toggle_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let toggle = |bar: &mut MenuBar, cx: &mut Context<MenuBar>| {
            bar.toggle_first(window, cx);
            bar.is_open()
        };
        self.open_with_keys(toggle, cx);
    }

    /// [`MenuBar::open_by_letter`].
    pub fn open_by_letter(&mut self, letter: char, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.open_with_keys(|bar, cx| bar.open_by_letter(letter, window, cx), cx)
    }

    /// Where the names are: on its way as high as it is now, and further up (`IdeJMenuBar.paintChildren`).
    fn header(&self, cx: &mut Context<Self>) -> Header {
        let height = f32::from(self.height(cx));
        let top = if self.is_in_progress() { height - full_height(cx) } else { 0. };
        let menus = std::rc::Rc::new((self.source)(cx));
        Header {
            bounds: Bounds::new(self.area.origin + point(px(0.), px(top)), size(self.area.size.width, px((height - BORDER).max(0.)))),
            background: background(cx.theme()),
            gradient: None,
            colored: false,
            merged: false,
            full_screen: true,
            names: Some(Names { count: menus.len(), menus, opacity: 1. }),
        }
    }

    /// `considerRestartingAnimator`: the mouse is somewhere in the window, or has left it.
    fn mouse_moved(&mut self, is_inside: bool, cx: &mut Context<Self>) {
        let is_inside = is_inside || self.activated;
        match self.state {
            State::Collapsed if is_inside => self.go_to(State::Expanding, cx),
            State::Expanding | State::Expanded if !is_inside => self.go_to(State::Collapsing, cx),
            _ => {}
        }
    }

    /// The time, having the clock drawn again when the next minute starts (`ClockPanel.scheduleNextRepaint`).
    fn now(&mut self, cx: &mut Context<Self>) -> ClockTime {
        use chrono::Timelike as _;
        if let Some(time) = self.time {
            return time;
        }
        let now = chrono::Local::now();
        let left = Duration::from_secs(60 - u64::from(now.second().min(59)));
        self.tick = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(left).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        }));
        ClockTime { hours: now.hour(), minutes: now.minute(), to_24: crate::date_format::TIME_FORMAT.contains("%H") }
    }

    /// `FloatingMenuBarExitFullScreenButton`, a square.
    fn render_button(&self, side: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (background, foreground) = (label_background(theme), label_foreground(theme));
        let hover = self.button_hovered || self.button_pressed;
        let paint = move |area: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
            window.paint_quad(gpui::fill(area, background));
            paint_exit_icon(area, foreground, hover, window, cx);
        };
        div()
            .id("exit-full-screen")
            .size(px(side))
            .flex_none()
            .child(canvas(|_, _, _| {}, paint).size_full())
            .on_hover(cx.listener(|this, hovered, _, cx| {
                this.button_hovered = *hovered;
                cx.notify();
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.button_pressed = true;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.button_pressed = false;
                    cx.notify();
                }),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.button_pressed = false;
                cx.emit(FloatingMenuBarEvent::ExitFullScreen);
                cx.notify();
            }))
            .into_any_element()
    }
}

impl Render for FloatingMenuBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = f32::from(self.height(cx));
        let this = cx.weak_entity();
        let place = move |area: Bounds<Pixels>, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                if this.area != area {
                    this.area = area;
                    cx.notify();
                }
            })
            .ok();
        };
        let this = cx.weak_entity();
        let listen = move |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            let (moved, pressed) = (this.clone(), this.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    pressed.update(cx, |this, _| this.pressed_inside = Some(this.area.contains(&event.position))).ok();
                }
            });
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let is_held = event.pressed_button.is_some();
                    let moved_to = |this: &mut Self, cx: &mut Context<Self>| {
                        // While a button is held the event is for what it was pressed on.
                        this.pressed_inside = this.pressed_inside.filter(|_| is_held);
                        let is_inside = this.pressed_inside.unwrap_or_else(|| this.area.contains(&event.position));
                        this.mouse_moved(is_inside, cx);
                    };
                    moved.update(cx, moved_to).ok();
                }
            });
            window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    this.update(cx, |this, cx| this.mouse_moved(false, cx)).ok();
                }
            });
        };
        let mouse = canvas(place, listen).absolute().size_full();
        let content = div().id("floating-menu-bar").relative().w_full().h(px(height)).flex_none().overflow_hidden();
        if self.state == State::Collapsed {
            self.bar.update(cx, |bar, _| bar.set_header(None));
            return content.child(mouse);
        }
        let inner = (height - BORDER).max(0.);
        let header = self.header(cx);
        let top = header.bounds.top() - self.area.top();
        self.bar.update(cx, |bar, _| bar.set_header(Some(header)));
        let theme = cx.theme();
        // `IdeJMenuBar.getBorder`: none on its way, nor where the windows draw their title bars themselves.
        let line = (!self.is_in_progress() && !window_header::is_custom(cx)).then(|| {
            // `Gray._75`.
            if theme.is_dark() { gpui::rgb(0x4B4B4B).into() } else { theme.color_or("MenuBar.borderColor", 0xCDCDCD) }
        });
        let background = background(theme);
        let (time, foreground) = (self.now(cx), label_foreground(cx.theme()));
        let paint_clock = move |area: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| paint_clock(area, time, foreground, window, cx);
        // `ClockPanel.getPreferredSize`.
        let clock = div().w(px((inner * 2.5).floor())).h(px(inner)).flex_none().child(canvas(|_, _, _| {}, paint_clock).size_full());
        // A press on the row under the names is for the one over it (`MyMouseListener`).
        let border = div().id("border").absolute().left_0().bottom_0().w_full().h(px(BORDER)).on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                this.bar.update(cx, |bar, cx| bar.press_at(event.position - point(px(0.), px(BORDER)), window, cx));
            }),
        );
        content
            .bg(background)
            .child(mouse)
            .child(self.bar.clone())
            .child(div().absolute().right_0().top(top).flex().child(clock).child(self.render_button(inner, cx)))
            .child(border.children(line.map(|line| div().size_full().bg(line))))
    }
}

/// As high as it is unfolded (`JMenuBar.getPreferredSize`).
fn full_height(cx: &App) -> f32 {
    f32::from(menu_bar::row_height(cx)) + BORDER
}

/// `IdeaMenuUI.getMenuBackgroundColor`.
fn background(theme: &Theme) -> gpui::Hsla {
    theme.color_chain(&["MainMenu.background", "Menu.background"], 0x2B2D30)
}

fn label_foreground(theme: &Theme) -> gpui::Hsla {
    theme.color_or("Label.foreground", if theme.is_dark() { 0xBBBBBB } else { 0x000000 })
}

fn label_background(theme: &Theme) -> gpui::Hsla {
    theme.color_or("Label.background", if theme.is_dark() { 0x3C3F41 } else { 0xF2F2F2 })
}

/// The arrows to the middle on a plate (`FloatingMenuBarExitFullScreenButton.paint`).
fn paint_exit_icon(area: Bounds<Pixels>, color: gpui::Hsla, hover: bool, window: &mut Window, cx: &mut App) {
    let s = f32::from(area.size.height) / 13.;
    let (left, top) = (f32::from(area.left()) + s, f32::from(area.top()) + s);
    let at = |x: f32, y: f32| (left + s * x, top + s * y);
    let shade = |usual: f32, hovered: f32| color.opacity(if hover { hovered } else { usual });
    let mut paint = |path: &[Segment], fill: gpui::Hsla, line: gpui::Hsla| {
        let paint = |fill, stroke| Paint { fill, stroke, normalize: StrokeControl::Normalize };
        java2d::paint_path(path, paint(Some(fill), None), area, window, cx);
        java2d::paint_path(path, paint(None, Some(Stroke::new(line, 1.))), area, window, cx);
    };
    paint(&java2d::round_rectangle(left, top, s * 11., s * 11., s, s), shade(0.18, 0.25), shade(0.33, 0.4));
    // Two of them, the second one turned around the middle.
    let corner = FRAC_1_SQRT_2;
    let first = [(5., 6.), (5., 9.), (4., 8.), (2., 10.), (2. - corner, 9. + corner), (1., 9.), (3., 7.), (2., 6.)];
    for (start, points) in [((2., 6.), first), ((6., 2.), first.map(|(x, y)| (y, x)))] {
        let points = points.map(|(x, y)| at(x, y));
        let start = at(start.0, start.1);
        let line = |(x, y): (f32, f32)| Segment::Line(x, y);
        let path = [
            Segment::Move(start.0, start.1),
            line(points[0]),
            line(points[1]),
            line(points[2]),
            line(points[3]),
            java2d::quad(points[3], points[4], points[5]),
            line(points[6]),
            line(points[7]),
            Segment::Close,
        ];
        paint(&path, shade(0.66, 0.7), shade(0.66, 0.7));
    }
}

/// Which digits have a segment, the lowest bit for 0 (`ClockPanel`).
const TOP: u32 = 0b1111101101;
const TOP_LEFT: u32 = 0b1101110001;
const TOP_RIGHT: u32 = 0b1110011111;
const MIDDLE: u32 = 0b1101111100;
const BOTTOM_LEFT: u32 = 0b0101000101;
const BOTTOM_RIGHT: u32 = 0b1111111011;
const BOTTOM: u32 = 0b1101101101;

/// The digits of the clock as lines, and the dots, each as from where to where (`ClockPanel.paint`): in a box of `height`, without
/// the slant. The last one is the dot of the afternoon, which is thicker.
fn clock_lines(time: ClockTime, height: f32) -> (Vec<[f32; 4]>, Option<[f32; 4]>) {
    let h = (height * 0.8).floor();
    let (w, t) = ((h / 2.).floor(), h * 0.1);
    let hours = if time.to_24 { time.hours } else { (time.hours + 11) % 12 + 1 };
    let y = ((height - h) / 2.).floor();
    let mut lines = Vec::new();
    let mut digit = |x: f32, digit: u32| {
        // The places are whole pixels (`paintDigit`'s parameters).
        let (half, has) = ((h / 2.).floor(), |segment: u32| segment & (1 << digit) != 0);
        let across = |at: f32| [x + t * 1.25, y + at, x + w - t * 1.25, y + at];
        let upper = |at: f32| [x + at, y + t * 1.25, x + at, y + half - t * 0.75];
        let lower = |at: f32| [x + at, y + half + t * 0.75, x + at, y + h - t * 1.25];
        let segments = [
            (TOP, across(t / 2.)),
            (TOP_LEFT, upper(t / 2.)),
            (TOP_RIGHT, upper(w - t / 2.)),
            (MIDDLE, across(half)),
            (BOTTOM_LEFT, lower(t / 2.)),
            (BOTTOM_RIGHT, lower(w - t / 2.)),
            (BOTTOM, across(h - t / 2.)),
        ];
        lines.extend(segments.into_iter().filter(|(segment, _)| has(*segment)).map(|(_, line)| line));
    };
    // `x` is an `int`, so each step is cut off.
    let next = |x: f32, by: f32| (x + by).floor();
    let mut x = 0.;
    if hours >= 10 {
        digit(x, hours / 10);
    }
    x = next(x, w + t * 2.);
    digit(x, hours % 10);
    let dots = next(x, w + t * 2.);
    x = next(dots, t * 2.);
    digit(x, time.minutes / 10);
    x = next(x, w + t * 2.);
    digit(x, time.minutes % 10);
    let middle = y + (h / 2.).floor();
    for from in [middle - t * 2., middle + t * 2.] {
        lines.push([dots, from, dots, from + t / 20.]);
    }
    let afternoon = (!time.to_24 && time.hours > 11).then(|| [t, y + t, t, y + t + t / 20.]);
    (lines, afternoon)
}

fn paint_clock(area: Bounds<Pixels>, time: ClockTime, color: gpui::Hsla, window: &mut Window, cx: &mut App) {
    let height = f32::from(area.size.height);
    let h = (height * 0.8).floor();
    if h < 1. {
        return;
    }
    let thickness = h * 0.1;
    let (left, top) = (f32::from(area.left()), f32::from(area.top()));
    // The digits lean to the right.
    let at = |x: f32, y: f32| (left + x - thickness / h * y + thickness * 3., top + y + thickness / 4.);
    let path = |lines: &[[f32; 4]]| -> Vec<Segment> {
        let segments = lines.iter().flat_map(|&[x1, y1, x2, y2]| {
            let (from, to) = (at(x1, y1), at(x2, y2));
            [Segment::Move(from.0, from.1), Segment::Line(to.0, to.1)]
        });
        segments.collect()
    };
    let (lines, afternoon) = clock_lines(time, height);
    let paint = |width: f32| Paint { fill: None, stroke: Some(Stroke::new(color, width).round()), normalize: StrokeControl::Pure };
    if let Some(dot) = afternoon {
        java2d::paint_path(&path(&[dot]), paint(thickness * 2.), area, window, cx);
    }
    java2d::paint_path(&path(&lines), paint(thickness), area, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_bar::BarMenu;
    use crate::popup_menu::{MenuEntry, MenuItem};
    use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};

    fn new(cx: &mut TestAppContext) -> (Entity<FloatingMenuBar>, VisualTestContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let menus = |_: &mut App| {
            let menu = |name: &'static str| BarMenu {
                id: name.into(),
                text: name.into(),
                mnemonic: Some(crate::mnemonic::Mnemonic::new(name, 0)),
                entries: vec![MenuEntry::Item(MenuItem::new(name, name))],
            };
            vec![menu("File"), menu("Edit")]
        };
        cx.add_window_view(|_, cx| FloatingMenuBar::new(std::rc::Rc::new(menus), cx))
    }

    /// Lets it get where it is on its way to.
    fn wait(cx: &mut VisualTestContext) {
        for _ in 0..30 {
            cx.advance_clock(ANIMATION / 18);
            cx.run_until_parked_with_frame();
        }
    }

    fn move_to(y: f32, cx: &mut VisualTestContext) {
        cx.simulate_mouse_move(point(px(10.), px(y)), None, Modifiers::default());
        cx.run_until_parked_with_frame();
    }

    #[gpui::test]
    fn unfolds_under_the_mouse(cx: &mut TestAppContext) {
        let (bar, mut cx) = new(cx);
        let state = |cx: &mut VisualTestContext| bar.read_with(cx, |bar, cx| (bar.state, f32::from(bar.height(cx))));
        let full = cx.update(|_, cx| full_height(cx));
        assert_eq!(state(&mut cx), (State::Collapsing, full));
        wait(&mut cx);
        assert_eq!(state(&mut cx), (State::Collapsed, COLLAPSED_HEIGHT));
        move_to(3., &mut cx);
        assert_eq!(state(&mut cx).0, State::Collapsed);
        move_to(1., &mut cx);
        assert_eq!(state(&mut cx).0, State::Expanding);
        wait(&mut cx);
        assert_eq!(state(&mut cx), (State::Expanded, full));
        move_to(full - 1., &mut cx);
        assert_eq!(state(&mut cx).0, State::Expanded);
        move_to(full + 1., &mut cx);
        assert_eq!(state(&mut cx).0, State::Collapsing);
        wait(&mut cx);
        assert_eq!(state(&mut cx).0, State::Collapsed);
    }

    #[gpui::test]
    fn stays_while_a_menu_is_open(cx: &mut TestAppContext) {
        let (bar, mut cx) = new(cx);
        let state = |cx: &mut VisualTestContext| bar.read_with(cx, |bar, cx| (bar.state, bar.bar.read(cx).is_open()));
        wait(&mut cx);
        // With the keys it is there at once.
        assert!(!cx.update(|window, cx| bar.update(cx, |bar, cx| bar.open_by_letter('x', window, cx))));
        assert_eq!(state(&mut cx), (State::Collapsed, false));
        assert!(cx.update(|window, cx| bar.update(cx, |bar, cx| bar.open_by_letter('e', window, cx))));
        cx.run_until_parked_with_frame();
        assert_eq!(state(&mut cx), (State::Expanded, true));
        move_to(200., &mut cx);
        assert_eq!(state(&mut cx), (State::Expanded, true));
        cx.simulate_keystrokes("escape");
        assert_eq!(state(&mut cx), (State::Collapsing, false));
        wait(&mut cx);
        assert_eq!(state(&mut cx), (State::Collapsed, false));
    }

    #[gpui::test]
    fn its_last_row_is_the_names(cx: &mut TestAppContext) {
        let (bar, mut cx) = new(cx);
        wait(&mut cx);
        move_to(0., &mut cx);
        wait(&mut cx);
        let full = cx.update(|_, cx| full_height(cx));
        let at = point(px(10.), px(full - 0.5));
        let is_open = |cx: &mut VisualTestContext| bar.read_with(cx, |bar, cx| bar.bar.read(cx).is_open());
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        cx.run_until_parked_with_frame();
        assert!(is_open(&mut cx));
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        cx.run_until_parked_with_frame();
        assert!(!is_open(&mut cx));
    }

    #[gpui::test]
    fn its_button_leaves_full_screen(cx: &mut TestAppContext) {
        let (bar, mut cx) = new(cx);
        let left = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = left.clone();
        let _subscription = cx.update(|_, cx| {
            cx.subscribe(&bar, move |_, event, _| {
                if matches!(event, FloatingMenuBarEvent::ExitFullScreen) {
                    count.set(count.get() + 1);
                }
            })
        });
        wait(&mut cx);
        move_to(0., &mut cx);
        wait(&mut cx);
        let area = bar.read_with(&cx, |bar, _| bar.area);
        cx.simulate_click(area.top_right() + point(px(-8.), px(8.)), Modifiers::default());
        assert_eq!(left.get(), 1);
    }

    #[test]
    fn clock_lights_the_segments_of_its_digits() {
        let count = |hours, minutes, to_24| {
            let (lines, afternoon) = clock_lines(ClockTime { hours, minutes, to_24 }, 21.);
            // Without the two dots between the hours and the minutes.
            (lines.len() - 2, afternoon.is_some())
        };
        // 2 + 5 + 4 + 3 segments, then 4 + 4 + 3, then 2 + 5 + 5 + 7.
        assert_eq!(count(13, 47, true), (14, false));
        assert_eq!(count(16, 47, false), (4 + 4 + 3, true));
        assert_eq!(count(0, 28, false), (2 + 5 + 5 + 7, false));
    }
}
