//! Any mouse and keyboard input to a window and the ones it opens, for tests that nothing panics.

use std::ops::Range;
use std::time::Duration;

use gpui::{
    Action, AnyWindowHandle, App, Bounds, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollEvent,
    TestAppContext, VisualTestContext, point, px, size,
};
use rand::Rng;
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;

use crate::pipette::Screen;

const KEYS: &[&str] = &[
    "up",
    "down",
    "left",
    "right",
    "enter",
    "escape",
    "tab",
    "shift-tab",
    "space",
    "backspace",
    "delete",
    "home",
    "end",
    "pageup",
    "pagedown",
    "insert",
    "f1",
    "f2",
    "f4",
    "shift-f10",
    "alt-down",
    "alt-up",
    "alt-left",
    "alt-right",
    "alt-enter",
    "alt-backspace",
    "alt-delete",
    "alt-shift-up",
    "alt-shift-down",
    "shift-up",
    "shift-down",
    "shift-left",
    "shift-right",
    "shift-home",
    "shift-end",
    "shift-pageup",
    "shift-pagedown",
    "shift-enter",
    "secondary-a",
    "secondary-c",
    "secondary-x",
    "secondary-v",
    "secondary-z",
    "secondary-shift-z",
    "secondary-f",
    "secondary-w",
    "secondary-left",
    "secondary-right",
    "secondary-up",
    "secondary-down",
    "secondary-home",
    "secondary-end",
    "secondary-enter",
    "ctrl-space",
    "ctrl-enter",
    "a",
    "b",
    "7",
    "0",
    ".",
    "-",
    "/",
    "*",
    "+",
];

const TYPED: &[&str] = &[
    "x",
    "ab",
    "é",
    "日本",
    "😀",
    "e\u{301}",
    "\u{202e}x",
    "1",
    "12345",
    "-",
    " ",
    "%",
    "/",
    "(",
    "[",
    "\"",
    ".*",
    "\\",
    "a very long text that goes on and on and on, past what fits in it",
];

/// Stands in for what is on the screen, which the pipette would take pictures of.
pub struct NoScreen;

impl Screen for NoScreen {
    fn best_side(&self, preferred: usize) -> usize {
        preferred
    }
    fn pointer(&self) -> Option<(i32, i32)> {
        Some((10, 10))
    }
    fn colors(&self, _: i32, _: i32, _: usize) -> Option<Vec<jolt_theme::Color>> {
        None
    }
}

/// What was done, told if it ends in a panic.
#[derive(Default)]
struct Steps(Vec<String>);

impl Drop for Steps {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("{}", self.0.join("\n"));
        }
    }
}

/// The edges of something are as likely as its middle: there are its buttons, arrows and scroll bars.
fn along(length: Pixels, random: &mut StdRng) -> Pixels {
    let length = f32::from(length).max(1.);
    px(match random.random_range(0..5) {
        0 => random.random_range(0. ..length.min(24.)),
        1 => length - random.random_range(0. ..length.min(24.)),
        _ => random.random_range(0. ..length),
    })
}

/// Goes on only while the window is there: a press may close it.
fn with(window: AnyWindowHandle, cx: &mut TestAppContext, input: impl FnOnce(&mut VisualTestContext)) {
    if cx.windows().contains(&window) {
        input(&mut VisualTestContext::from_window(window, cx));
    }
}

/// How a window is tried. It must not be able to do harm: see that it has a private clipboard ([`crate::clipboard::keep_private`]),
/// [`NoScreen`] and nothing of the user's to write to.
pub struct RandomInput {
    /// What is tried, told with the steps if they end in a panic.
    pub what: String,
    pub steps: usize,
    /// Where the part to try starts in the window.
    pub left: Pixels,
    /// What most of the input goes to, if not to anything in the window.
    pub places: fn(&App) -> Vec<Bounds<Pixels>>,
    /// The sizes the window gets.
    pub widths: Range<f32>,
    pub heights: &'static [f32],
    /// Actions to run now and then, where the focus is, with what to call them.
    pub actions: Vec<(String, Box<dyn Action>)>,
}

impl RandomInput {
    /// Ends early once `main` has closed.
    pub fn run(self, main: AnyWindowHandle, cx: &mut TestAppContext, random: &mut StdRng) {
        let mut steps = Steps(vec![self.what.clone()]);
        // Several steps in a row are at the same place.
        let mut place = random.random_range(0..1000);
        for _ in 0..self.steps {
            let windows = cx.windows();
            if !windows.contains(&main) {
                break;
            }
            // What opened last gets the most.
            let window = if random.random_bool(0.6) { windows[windows.len() - 1] } else { *windows.choose(random).expect("a window") };
            let bounds = window.update(cx, |_, window, _| window.viewport_size()).expect("it is open");
            let left = if window == main { self.left } else { px(0.) };
            let anywhere = |random: &mut StdRng| point(left + along(bounds.width - left, random), along(bounds.height, random));
            let placed = if window == main { cx.update(|cx| (self.places)(cx)) } else { Vec::new() };
            if random.random_bool(0.12) {
                place = random.random_range(0..1000);
            }
            let at = if placed.is_empty() || random.random_bool(0.1) {
                anywhere(random)
            } else {
                let bounds = placed[place % placed.len()];
                bounds.origin + point(along(bounds.size.width, random), along(bounds.size.height, random))
            };
            let modifiers = match random.random_range(0..12) {
                0 => Modifiers::shift(),
                1 => cx.update(|cx| Modifiers::secondary_key(cx)),
                2 => Modifiers::alt(),
                _ => Modifiers::none(),
            };
            let number = windows.iter().position(|other| *other == window).expect("it is one of them");
            let mut note = |what: String| steps.0.push(format!("window {number}: {what}"));
            let down = |button, click_count| MouseDownEvent { button, position: at, modifiers, click_count, first_mouse: false };
            let up = |button, position: Point<Pixels>, click_count| MouseUpEvent { button, position, modifiers, click_count };
            if let Some((name, action)) = self.actions.choose(random).filter(|_| random.random_bool(0.3)) {
                note(format!("runs {name}"));
                with(window, cx, |cx| cx.update(|window, cx| window.dispatch_action(action.boxed_clone(), cx)));
                cx.run_until_parked_with_frame();
                continue;
            }
            match random.random_range(0..100) {
                0..34 => {
                    let button = match random.random_range(0..6) {
                        0 => MouseButton::Right,
                        1 => MouseButton::Middle,
                        _ => MouseButton::Left,
                    };
                    let count = *[1, 1, 1, 2, 3].choose(random).expect("a number");
                    note(format!("clicks {count} times at {at:?} with {button:?}, {modifiers:?}"));
                    with(window, cx, |cx| cx.simulate_mouse_move(at, None, modifiers));
                    for click in 1..=count {
                        with(window, cx, |cx| cx.simulate_event(down(button, click)));
                        with(window, cx, |cx| cx.simulate_event(up(button, at, click)));
                    }
                }
                34..42 => {
                    let far = random.random_bool(0.5);
                    let mut by = || px(random.random_range(-40. ..40.));
                    let by = point(by(), by());
                    let to = if far { anywhere(random) } else { at + by };
                    note(format!("drags from {at:?} to {to:?} with {modifiers:?}"));
                    with(window, cx, |cx| cx.simulate_event(down(MouseButton::Left, 1)));
                    for part in [0.2, 0.6, 1.] {
                        with(window, cx, |cx| cx.simulate_mouse_move(at + (to - at) * part, Some(MouseButton::Left), modifiers));
                    }
                    with(window, cx, |cx| cx.simulate_event(up(MouseButton::Left, to, 1)));
                }
                42..52 => {
                    note(format!("moves to {at:?}"));
                    with(window, cx, |cx| cx.simulate_mouse_move(at, None, modifiers));
                }
                52..78 => {
                    let key = *KEYS.choose(random).expect("a key");
                    note(format!("presses {key}"));
                    with(window, cx, |cx| cx.simulate_keystrokes(key));
                }
                78..86 => {
                    let typed = *TYPED.choose(random).expect("a text");
                    note(format!("types {typed:?}"));
                    for character in typed.chars() {
                        with(window, cx, |cx| cx.simulate_input(&character.to_string()));
                    }
                }
                86..92 => {
                    let by = point(px(random.random_range(-100. ..100.)), px(random.random_range(-1000. ..1000.)));
                    note(format!("scrolls by {by:?} at {at:?}"));
                    let event = ScrollEvent { position: at, delta: ScrollDelta::Pixels(by), modifiers, ..Default::default() };
                    with(window, cx, |cx| cx.simulate_event(event));
                }
                92..94 if window == main => {
                    let (width, height) = (random.random_range(self.widths.clone()), *self.heights.choose(random).expect("a height"));
                    note(format!("resizes to {width}, {height}"));
                    with(window, cx, |cx| cx.simulate_resize(size(px(width), px(height))));
                }
                94 => {
                    note("isn't active any more".to_owned());
                    with(window, cx, |cx| cx.deactivate_window());
                }
                _ => {
                    let wait = *[20, 200, 700, 1500, 5000].choose(random).expect("a time");
                    note(format!("waits for {wait}"));
                    cx.advance_clock(Duration::from_millis(wait));
                }
            }
            cx.run_until_parked_with_frame();
        }
    }
}
