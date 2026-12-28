//! Any mouse and keyboard input on the pages: nothing panics. `ITERATIONS=500 cargo test -p jolt-gallery random_input` tries more,
//! `SEED` one of them again.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollWheelEvent, TestAppContext,
    VisualTestContext, point, px, size,
};
use jolt_ui::pipette::{PipetteScreen, Screen};
use rand::Rng;
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;

use crate::gallery::Gallery;
use crate::pages::PAGES;
use crate::specimen::Specimens;

const STEPS: usize = 60;
/// Where the pages start, right of the list of them.
const LEFT: f32 = 230.;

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
struct NoScreen;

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

#[gpui::test(iterations = 10)]
fn does_not_panic(cx: &mut TestAppContext, mut random: StdRng) {
    cx.update(|cx| {
        jolt_ui::init(["Islands Dark", "Islands Light"].choose(&mut random).expect("a theme"), cx).expect("the theme");
        crate::actions::init(cx);
        jolt_ui::clipboard::keep_private(Some("pasted\n  text".into()), cx);
        cx.set_global(PipetteScreen(Rc::new(NoScreen)));
        cx.set_global(Specimens::recorded());
    });
    let page = PAGES.choose(&mut random).expect("a page");
    let mut steps = Steps(vec![format!("page {}", page.id)]);
    let gallery: AnyWindowHandle = cx.add_window(|window, cx| Gallery::new(page, false, window, cx)).into();
    with(gallery, cx, |cx| cx.simulate_resize(size(px(1300.), px(2600.))));
    cx.run_until_parked_with_frame();
    // Several steps in a row are at the same specimen.
    let mut specimen = random.random_range(0..1000);
    for _ in 0..STEPS {
        let windows = cx.windows();
        if !windows.contains(&gallery) {
            break;
        }
        // What opened last gets the most.
        let window = if random.random_bool(0.6) { windows[windows.len() - 1] } else { *windows.choose(&mut random).expect("a window") };
        let bounds = window.update(cx, |_, window, _| window.viewport_size()).expect("it is open");
        let left = if window == gallery { px(LEFT) } else { px(0.) };
        let anywhere = |random: &mut StdRng| point(left + along(bounds.width - left, random), along(bounds.height, random));
        let placed = if window == gallery { cx.update(|cx| cx.global::<Specimens>().placed()) } else { Vec::new() };
        if random.random_bool(0.12) {
            specimen = random.random_range(0..1000);
        }
        let at = if placed.is_empty() || random.random_bool(0.1) {
            anywhere(&mut random)
        } else {
            let bounds = placed[specimen % placed.len()].bounds;
            bounds.origin + point(along(bounds.size.width, &mut random), along(bounds.size.height, &mut random))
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
        match random.random_range(0..100) {
            0..34 => {
                let button = match random.random_range(0..6) {
                    0 => MouseButton::Right,
                    1 => MouseButton::Middle,
                    _ => MouseButton::Left,
                };
                let count = *[1, 1, 1, 2, 3].choose(&mut random).expect("a number");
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
                let to = if far { anywhere(&mut random) } else { at + by };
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
                let key = *KEYS.choose(&mut random).expect("a key");
                note(format!("presses {key}"));
                with(window, cx, |cx| cx.simulate_keystrokes(key));
            }
            78..86 => {
                let typed = *TYPED.choose(&mut random).expect("a text");
                note(format!("types {typed:?}"));
                for character in typed.chars() {
                    with(window, cx, |cx| cx.simulate_input(&character.to_string()));
                }
            }
            86..92 => {
                let by = point(px(random.random_range(-100. ..100.)), px(random.random_range(-1000. ..1000.)));
                note(format!("scrolls by {by:?} at {at:?}"));
                let event = ScrollWheelEvent { position: at, delta: ScrollDelta::Pixels(by), modifiers, ..Default::default() };
                with(window, cx, |cx| cx.simulate_event(event));
            }
            92..94 if window == gallery => {
                let (width, height) = (random.random_range(300. ..1700.), *[200., 700., 2600.].choose(&mut random).expect("a height"));
                note(format!("resizes to {width}, {height}"));
                with(window, cx, |cx| cx.simulate_resize(size(px(width), px(height))));
            }
            94 => {
                note("isn't active any more".to_owned());
                with(window, cx, |cx| cx.deactivate_window());
            }
            _ => {
                let wait = *[20, 200, 700, 1500, 5000].choose(&mut random).expect("a time");
                note(format!("waits for {wait}"));
                cx.advance_clock(Duration::from_millis(wait));
            }
        }
        cx.run_until_parked_with_frame();
    }
}
