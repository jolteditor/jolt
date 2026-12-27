// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/GraphicalColorPipette.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/ColorPipette.kt
// - platform/platform-impl/src/com/intellij/ui/ColorPicker.java
// - platform/platform-impl/src/com/intellij/ui/picker/ColorPipetteBase.java

//! Picks a color from anywhere on the screen: in place of the pointer it shows the pixels around it enlarged, until a click or Enter
//! takes the one in the middle, or Escape gives up. The color picker and the color dialog have one of their own each ([`Look`]).
//!
//! A window without any content is under the pointer, which takes the click and the keys and whose pointer is the picture. Wayland lets
//! no program do any of this, but has a pipette of its own to ask for.

mod screen;

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, ElementId, Entity, EventEmitter, FocusHandle, Global, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render, Stateful, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, px, size,
};
use jolt_theme::Color;

/// `PIPETTE_BORDER_COLOR` and `INDICATOR_BOUND_COLOR`.
const BORDER: Color = Color::BLACK;
const INDICATOR: Color = Color::rgb(0xFF, 0, 0);

const ICON: &str = "expui/image/colorPicker.svg";
const ROLLOVER_ICON: &str = "expui/image/colorPickerRollover.svg";
const ICON_SIDE: usize = 16;

/// Which pipette it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The color picker's (`GraphicalColorPipette`): the pixel that is picked has a frame. A right click gives up.
    Framed,
    /// The color dialog's (`DefaultColorPipette`): fewer pixels, with the pipette's icon over them. Any button's press takes the color,
    /// as going to another window does.
    WithIcon,
}

impl Look {
    /// `SCREEN_CAPTURE_SIZE`, `myCaptureRect`: how many pixels the picture shows in each direction. The one in the middle is picked.
    fn captured(self) -> usize {
        match self {
            Self::Framed => 11,
            Self::WithIcon => 5,
        }
    }

    /// `ZOOM_RECTANGLE_SIZE`, `SIZE`: the picture's side, if the system lets the pointer have it.
    fn side(self) -> usize {
        match self {
            Self::Framed => 64,
            Self::WithIcon => 30,
        }
    }

    /// The pointer's place in a picture with this side (`HOT_SPOT`), across and down.
    fn hot_spot(self, side: usize) -> usize {
        match self {
            Self::Framed => side / 2,
            Self::WithIcon => self.window(side) / 2,
        }
    }

    /// The side of the window that follows the pointer (`DIALOG_SIZE`).
    fn window(self, side: usize) -> usize {
        match self {
            Self::Framed => side,
            Self::WithIcon => self.side() - 4,
        }
    }

    /// How far the pixel that is picked is from the pointer's, across and down (`getPixelColor`): it is in the middle of a picture
    /// whose hot spot isn't.
    fn off(self) -> i32 {
        match self {
            Self::Framed => 0,
            Self::WithIcon => (self.side() / 2 - self.hot_spot(self.side())) as i32,
        }
    }

    /// How often it looks (`DURATION_COLOR_UPDATING`, `myTimer`).
    fn update(self) -> Duration {
        Duration::from_millis(match self {
            Self::Framed => 33,
            Self::WithIcon => 5,
        })
    }
}

/// What the pipette sees and does of the screen. Places are in the screen's own pixels, from the top left of the first display;
/// on macOS these are points.
pub trait Screen {
    /// The side that a picture shown as the pointer has instead of `preferred` (`Toolkit.getBestCursorSize`).
    fn best_side(&self, preferred: usize) -> usize;
    fn pointer(&self) -> Option<(i32, i32)>;
    /// The colors of a square of the screen with this top left, row by row.
    fn colors(&self, left: i32, top: i32, side: usize) -> Option<Vec<Color>>;
    /// Prepares the window that follows the pointer.
    fn prepare(&self, _: &Window, _: &App) {}
    /// Puts the middle of the window, which has this side, at a place, or at least some part of it.
    fn follow(&self, _: &Window, _: (i32, i32), _side: usize, _: &App) {}
    /// Shows a square picture in the window in place of the pointer.
    fn show(&self, _: &Window, _: &Picture) {}
}

/// A screen to use in place of the real one, in tests.
pub struct PipetteScreen(pub Rc<dyn Screen>);

impl Global for PipetteScreen {}

/// The pixels around the pointer, enlarged.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub side: usize,
    /// The pointer's place in it, across and down.
    pub hot_spot: usize,
    pub pixels: Vec<Color>,
}

impl Picture {
    fn new(look: Look, colors: &[Color], side: usize, cx: &mut App) -> Self {
        match look {
            Look::Framed => Self::framed(colors, side),
            Look::WithIcon => Self::with_icon(colors, side, crate::icon::pixels(ICON, 2 * ICON_SIDE, cx).as_deref()),
        }
    }

    /// `updatePipette`, with an icon twice as sharp as the picture.
    fn with_icon(colors: &[Color], side: usize, icon: Option<&[Color]>) -> Self {
        let (own, captured) = (Look::WithIcon.side(), Look::WithIcon.captured());
        let pixel = |index: usize| {
            // `CustomCursor`: scaled to the size that the system wants, but for the hot spot.
            let source = |at: usize| (2 * at + 1) * own / (2 * side);
            let (x, y) = (source(index % side), source(index / side));
            let color = colors[y * captured / own * captured + x * captured / own];
            let on_icon = x.checked_sub(own - ICON_SIDE).filter(|_| y < ICON_SIDE);
            match icon.zip(on_icon) {
                Some((icon, x)) => icon[(2 * y + 1) * 2 * ICON_SIDE + 2 * x + 1].over(color),
                None => color,
            }
        };
        Self { side, hot_spot: Look::WithIcon.hot_spot(side), pixels: (0..side * side).map(pixel).collect() }
    }

    /// `updatePipette`.
    fn framed(colors: &[Color], side: usize) -> Self {
        const CAPTURED: usize = 11;
        // `INDICATOR_BOUND_START` and `INDICATOR_BOUND_SIZE`.
        let start = side * (CAPTURED / 2) / CAPTURED;
        let end = side * (CAPTURED / 2 + 1) / CAPTURED;
        // The nearest pixel to the middle of each of the picture's.
        let source = |at: usize| (2 * at + 1) * CAPTURED / (2 * side);
        // Both frames as `drawRect` draws them, whose far sides are one further than its size.
        let framed = |x: usize, y: usize, from: usize, to: usize| {
            let inside = |at| (from..=to).contains(&at);
            let edge = |at| at == from || at == to;
            (edge(x) && inside(y)) || (edge(y) && inside(x))
        };
        let pixel = |index: usize| {
            let (x, y) = (index % side, index / side);
            if framed(x, y, start, end) {
                INDICATOR
            } else if framed(x, y, 0, side - 1) {
                BORDER
            } else {
                colors[source(y) * CAPTURED + source(x)]
            }
        };
        Self { side, hot_spot: side / 2, pixels: (0..side * side).map(pixel).collect() }
    }
}

/// `ColorPipette.Callback`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PipetteEvent {
    /// The pointer is over this color, which isn't picked yet.
    Updated(Color),
    Picked(Color),
    Cancelled,
}

/// The pipette while it picks. It goes with its last [`Entity`].
pub struct Pipette {
    look: Look,
    screen: Rc<dyn Screen>,
    window: Option<AnyWindowHandle>,
    /// The last place and color (`previousLoc`, `previousColor`).
    seen: Option<((i32, i32), Color)>,
    done: bool,
    _updates: Option<Task<()>>,
}

impl EventEmitter<PipetteEvent> for Pipette {}

impl Pipette {
    /// Starts to pick, for something in `owner`, which gets the focus back.
    pub fn pick(look: Look, owner: &Window, cx: &mut App) -> Entity<Self> {
        let screen = match cx.try_global::<PipetteScreen>() {
            Some(PipetteScreen(screen)) => Some(screen.clone()),
            None => screen::of(owner),
        };
        let handle = owner.window_handle();
        let place = owner.bounds().origin + owner.mouse_position();
        cx.new(|cx| {
            cx.on_release(move |this: &mut Self, cx| this.close(handle, cx)).detach();
            let Some(screen) = screen else { return Self::by_the_desktop(look, cx) };
            let side = look.window(screen.best_side(look.side()));
            let side = px(side as f32 / crate::ide_scale::factor());
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(place, size(side, side)))),
                titlebar: None,
                focus: true,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            };
            let (pipette, prepared) = (cx.weak_entity(), screen.clone());
            let opened = cx.open_window(options, move |window, cx| {
                prepared.prepare(window, cx);
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                cx.new(|cx| Follower {
                    pipette,
                    look,
                    focus,
                    was_active: false,
                    _active: cx.observe_window_activation(window, Follower::activated),
                })
            });
            let updates = cx.spawn(async move |this, cx| {
                let Ok(window) = opened.await else {
                    this.update(cx, |this: &mut Self, cx| this.finish(PipetteEvent::Cancelled, cx)).ok();
                    return;
                };
                let window: AnyWindowHandle = window.into();
                let known = this.update(cx, |this, _| this.window = Some(window));
                if known.is_err() {
                    window.update(cx, |_, window, _| window.remove_window()).ok();
                    return;
                }
                loop {
                    let updated = window.update(cx, |_, window, cx| this.update(cx, |this, cx| this.update(window, cx)));
                    if !matches!(updated, Ok(Ok(()))) {
                        return;
                    }
                    cx.background_executor().timer(look.update()).await;
                }
            });
            Self { look, screen, window: None, seen: None, done: false, _updates: Some(updates) }
        })
    }

    /// Asks the desktop to pick a color with its own pipette.
    fn by_the_desktop(look: Look, cx: &mut Context<Self>) -> Self {
        let picked = screen::pick_by_the_desktop(cx.background_executor());
        let updates = cx.spawn(async move |this, cx| {
            let event = picked.await.map_or(PipetteEvent::Cancelled, PipetteEvent::Picked);
            this.update(cx, |this: &mut Self, cx| this.finish(event, cx)).ok();
        });
        Self { look, screen: Rc::new(NoScreen), window: None, seen: None, done: false, _updates: Some(updates) }
    }

    /// `updatePipette`: goes after the pointer, and shows and tells what is under it once that changes.
    fn update(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.done {
            return;
        }
        let Some(pointer) = self.screen.pointer() else { return };
        let side = self.screen.best_side(self.look.side());
        self.screen.follow(window, pointer, self.look.window(side), cx);
        let Some(colors) = self.colors(pointer) else { return };
        let color = colors[colors.len() / 2];
        if self.seen.replace((pointer, color)) != Some((pointer, color)) {
            self.screen.show(window, &Picture::new(self.look, &colors, side, cx));
            cx.emit(PipetteEvent::Updated(color));
        }
    }

    /// The colors that the picture shows with the pointer at a place.
    fn colors(&self, (x, y): (i32, i32)) -> Option<Vec<Color>> {
        let captured = self.look.captured();
        let before = self.look.off() - (captured / 2) as i32;
        self.screen.colors(x + before, y + before, captured).filter(|colors| colors.len() == captured * captured)
    }

    /// `pickDone`.
    fn take(&mut self, cx: &mut Context<Self>) {
        let color = self.screen.pointer().and_then(|pointer| self.colors(pointer)).map(|colors| colors[colors.len() / 2]);
        let color = color.or(self.seen.map(|(_, color)| color));
        self.finish(color.map_or(PipetteEvent::Cancelled, PipetteEvent::Picked), cx);
    }

    fn finish(&mut self, event: PipetteEvent, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.done, true) {
            cx.emit(event);
        }
    }

    fn close(&mut self, owner: AnyWindowHandle, cx: &mut App) {
        let Some(window) = self.window.take() else { return };
        cx.defer(move |cx| {
            window.update(cx, |_, window, _| window.remove_window()).ok();
            owner.update(cx, |_, window, _| window.activate_window()).ok();
        });
    }
}

/// Where there is no screen to read.
struct NoScreen;

impl Screen for NoScreen {
    fn best_side(&self, preferred: usize) -> usize {
        preferred
    }

    fn pointer(&self) -> Option<(i32, i32)> {
        None
    }

    fn colors(&self, _: i32, _: i32, _: usize) -> Option<Vec<Color>> {
        None
    }
}

/// What is in the window under the pointer.
struct Follower {
    pipette: gpui::WeakEntity<Pipette>,
    look: Look,
    focus: FocusHandle,
    was_active: bool,
    _active: Subscription,
}

impl Follower {
    fn on_pipette(&self, cx: &mut Context<Self>, act: impl FnOnce(&mut Pipette, &mut Context<Pipette>)) {
        self.pipette.update(cx, act).ok();
    }

    /// `focusLost`.
    fn activated(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_active = std::mem::replace(&mut self.was_active, window.is_window_active());
        if self.look == Look::WithIcon && was_active && !self.was_active {
            self.on_pipette(cx, Pipette::take);
        }
    }

    fn give_up(&self, cx: &mut Context<Self>) {
        self.on_pipette(cx, |pipette, cx| pipette.finish(PipetteEvent::Cancelled, cx));
    }
}

/// The button that a pipette starts with, whose icon is another under the mouse. It never has the focus.
pub(crate) fn button(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Stateful<gpui::Div> {
    let id = id.into();
    let over = window.use_keyed_state(id.clone(), cx, |_, _| (false, false));
    let (hovered, held) = *over.read(cx);
    let set = |change: fn(&mut (bool, bool), bool)| {
        let over = over.clone();
        move |to: bool, cx: &mut App| {
            over.update(cx, |over, cx| {
                change(over, to);
                cx.notify();
            })
        }
    };
    let (hover, hold, release, leave) =
        (set(|over, to| over.0 = to), set(|over, to| over.1 = to), set(|over, to| over.1 = to), set(|over, to| *over = (to, to)));
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .on_hover(move |hovered, _, cx| hover(*hovered, cx))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.prevent_default();
            hold(true, cx);
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| release(false, cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| leave(false, cx))
        .child(crate::icon(if hovered && !held { ROLLOVER_ICON } else { ICON }))
}

impl Render for Follower {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let follower = div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                "escape" => this.give_up(cx),
                "enter" => this.on_pipette(cx, Pipette::take),
                _ => {}
            }))
            .on_mouse_move(cx.listener(|this, _, window, cx| this.on_pipette(cx, |pipette, cx| pipette.update(window, cx))));
        match self.look {
            Look::Framed => follower
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.on_pipette(cx, Pipette::take)))
                .on_mouse_up(MouseButton::Right, cx.listener(|this, _, _, cx| this.give_up(cx))),
            Look::WithIcon => follower.on_any_mouse_down(cx.listener(|this, _, _, cx| this.on_pipette(cx, Pipette::take))),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};

    use gpui::{Entity, Modifiers, MouseUpEvent, TestAppContext, VisualTestContext};

    use super::*;

    /// A screen whose pixels tell where they are.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub pointer: Cell<(i32, i32)>,
        pub shown: RefCell<Option<Picture>>,
        pub followed: Cell<Option<(i32, i32)>>,
    }

    pub(crate) fn color_at(x: i32, y: i32) -> Color {
        Color::rgb(x as u8, y as u8, 7)
    }

    impl Screen for Fake {
        fn best_side(&self, preferred: usize) -> usize {
            preferred
        }

        fn pointer(&self) -> Option<(i32, i32)> {
            Some(self.pointer.get())
        }

        fn colors(&self, left: i32, top: i32, side: usize) -> Option<Vec<Color>> {
            let side = side as i32;
            Some((0..side * side).map(|index| color_at(left + index % side, top + index / side)).collect())
        }

        fn follow(&self, _: &Window, place: (i32, i32), _: usize, _: &App) {
            self.followed.set(Some(place));
        }

        fn show(&self, _: &Window, picture: &Picture) {
            self.shown.replace(Some(picture.clone()));
        }
    }

    struct Nothing;

    impl Render for Nothing {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// What the reference build's Java draws at a few places, for each of its cursor's sizes.
    #[test]
    fn enlarges_the_pixels_around_the_pointer() {
        let colors: Vec<Color> = (0..11 * 11).map(|index| color_at(index % 11, index / 11)).collect();
        for (side, first, last) in [(64, 29, 34), (32, 14, 17), (48, 21, 26), (96, 43, 52)] {
            let picture = Picture::framed(&colors, side);
            let at = |x: usize, y: usize| picture.pixels[y * side + x];
            assert_eq!((at(0, 5), at(side - 1, 5), at(5, 0), at(5, side - 1)), (BORDER, BORDER, BORDER, BORDER));
            assert_eq!((at(first, first), at(last, first), at(first, last), at(last, last)), (INDICATOR, INDICATOR, INDICATOR, INDICATOR));
            assert_eq!((at(first - 1, side / 2), at(last + 1, side / 2)), (color_at(4, 5), color_at(6, 5)), "{side}");
            assert_eq!((at(1, 1), at(side / 2, side / 2), at(side - 2, side - 2)), (color_at(0, 0), color_at(5, 5), color_at(10, 10)));
        }
    }

    /// What the reference build's Java draws, with the icon at the top right. The pointer's own size on Windows is 32.
    #[gpui::test]
    fn shows_the_icon_over_fewer_pixels(cx: &mut TestAppContext) {
        let colors: Vec<Color> = (0..25).map(|index| Color::rgb(40 * (index % 5) as u8 + 20, 40 * (index / 5) as u8 + 20, 7)).collect();
        for (theme, icon) in [("Islands Light", 0x6C707E), ("Islands Dark", 0xC3C5CB)] {
            let picture = |side| {
                cx.update(|cx| {
                    crate::init(theme, cx).expect("the theme");
                    Picture::new(Look::WithIcon, &colors, side, cx)
                })
            };
            let [picture, large] = [30, 32].map(picture);
            assert_eq!((picture.hot_spot, large.hot_spot, large.pixels.len()), (13, 13, 32 * 32));
            let at = |x: usize, y: usize| picture.pixels[y * 30 + x];
            assert_eq!((at(0, 0), at(5, 5), at(6, 6), at(29, 29)), (colors[0], colors[0], colors[6], colors[24]));
            assert_eq!((at(14, 0), at(14, 6), at(29, 15)), (colors[2], colors[7], colors[14]));
            let icon = Color::from_rgb(icon);
            assert_eq!([at(24, 2), at(21, 3), at(20, 6), at(17, 9), at(16, 12)], [icon; 5]);
            if let Ok(folder) = std::env::var("PIPETTE_PICTURES") {
                let bytes = picture.pixels.iter().flat_map(|color| [color.r, color.g, color.b, color.a]).collect();
                let image = image::RgbaImage::from_raw(30, 30, bytes).expect("its size");
                image.save(format!("{folder}/{theme}.png")).expect("the file");
            }
        }
    }

    type Events = Rc<RefCell<Vec<PipetteEvent>>>;

    fn picking(cx: &mut TestAppContext) -> (Rc<Fake>, Entity<Pipette>, VisualTestContext, Events) {
        let (screen, events) = (Rc::new(Fake::default()), Events::default());
        screen.pointer.set((100, 50));
        cx.update(|cx| cx.set_global(PipetteScreen(screen.clone())));
        let owner = cx.add_window(|_, _| Nothing);
        let pipette = owner.update(cx, |_, window, cx| Pipette::pick(Look::Framed, window, cx)).expect("the window");
        let seen = events.clone();
        cx.update(|cx| cx.subscribe(&pipette, move |_, event, _| seen.borrow_mut().push(*event)).detach());
        cx.run_until_parked();
        let window = cx.read(|cx| pipette.read(cx).window).expect("the pipette's window");
        (screen, pipette, VisualTestContext::from_window(window, cx), events)
    }

    #[gpui::test]
    fn follows_the_pointer_until_a_click(cx: &mut TestAppContext) {
        let (screen, pipette, mut cx, events) = picking(cx);
        assert_eq!(events.take(), [PipetteEvent::Updated(color_at(100, 50))]);
        assert_eq!(screen.followed.get(), Some((100, 50)));
        let shown = screen.shown.take().expect("a picture");
        assert_eq!(shown.pixels[32 * 64 + 32], color_at(100, 50));
        // The same place again says nothing new.
        cx.advance_clock(Look::Framed.update());
        cx.run_until_parked();
        assert!(events.take().is_empty() && screen.shown.take().is_none());
        // The pointer has left the window behind.
        screen.pointer.set((200, 60));
        cx.advance_clock(Look::Framed.update());
        cx.run_until_parked();
        assert_eq!((events.take(), screen.followed.get()), (vec![PipetteEvent::Updated(color_at(200, 60))], Some((200, 60))));
        screen.pointer.set((201, 60));
        let released =
            |button| MouseUpEvent { button, position: gpui::point(px(5.), px(5.)), modifiers: Modifiers::none(), click_count: 1 };
        cx.simulate_event(released(MouseButton::Middle));
        assert!(events.take().is_empty());
        cx.simulate_event(released(MouseButton::Left));
        assert_eq!(events.take(), [PipetteEvent::Picked(color_at(201, 60))]);
        // It says nothing more, and its window goes with it.
        cx.simulate_event(released(MouseButton::Right));
        assert!(events.take().is_empty());
        let count = cx.windows().len();
        cx.update(|_, _| drop(pipette));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), count - 1);
    }

    #[gpui::test]
    fn the_keys_take_a_color_or_give_up(cx: &mut TestAppContext) {
        let (_, pipette, mut cx, events) = picking(cx);
        events.take();
        cx.simulate_keystrokes("a escape");
        assert_eq!(events.take(), [PipetteEvent::Cancelled]);
        cx.update(|_, _| drop(pipette));
        cx.run_until_parked();
        let (_, _pipette, mut cx, events) = picking(&mut cx);
        events.take();
        cx.simulate_keystrokes("enter");
        assert_eq!(events.take(), [PipetteEvent::Picked(color_at(100, 50))]);
    }
}
