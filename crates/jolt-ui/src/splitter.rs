// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/ui/src/com/intellij/openapi/ui/Splitter.java (doLayout, computeFirstComponentSize)
// - platform/platform-api/src/com/intellij/ui/OnePixelSplitter.java
// - platform/platform-api/src/com/intellij/openapi/ui/OnePixelDivider.java
// - platform/platform-api/src/com/intellij/openapi/ui/ThreeComponentsSplitter.kt (Divider's mouse handling)

//! `OnePixelSplitter`: two components side by side (or one over the other) with a one pixel
//! divider between them, the first taking `proportion` of the room. Each keeps its minimum size
//! while there is room for both; with less, they share it in the ratio of their minimum sizes
//! (`LackOfSpaceStrategy.SIMPLE_RATIO`). Dragging the divider with any button (`OnePixelDivider`, within
//! `ide.splitter.mouseZone` of it) sets the proportion; a double click on the line itself halves the room.

use std::{ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, CursorStyle, DispatchPhase, ElementId, HitboxBehavior, Hsla, IntoElement, MouseButton, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, Pixels, Point, RenderOnce, Styled, Window, canvas, deferred, div, prelude::*, px,
};

use crate::ActiveTheme as _;

/// `OnePixelSplitter`'s divider width.
pub const DIVIDER_WIDTH: f32 = 1.;
/// `Splitter`'s own divider width, a plain `JBSplitter`'s.
pub const PLAIN_DIVIDER_WIDTH: f32 = 7.;
/// `ide.splitter.mouseZone`: how far from the divider a drag starts.
pub const MOUSE_ZONE: f32 = 6.;

/// The proportion set by the user.
#[derive(Default)]
struct SplitterState {
    proportion: Option<f32>,
}

#[derive(IntoElement)]
pub struct Splitter {
    id: ElementId,
    vertical: bool,
    proportion: f32,
    first: AnyElement,
    second: AnyElement,
    first_minimum: f32,
    second_minimum: f32,
    /// The least and greatest proportion it can be set to (`myMinProp`, `myMaxProp`).
    limits: (f32, f32),
    /// A divider of the splitter's own (`JBSplitter.createDivider`) and its width
    /// (`setDividerWidth`), dragged anywhere on it (`Splitter.DividerImpl`).
    divider: Option<(f32, AnyElement)>,
    /// `getDivider().setBackground`: the line's color, `OnePixelDivider.background` unless set.
    divider_color: Option<Hsla>,
    /// `OnePixelSplitter.setBlindZone`: the line's ends left unpainted, in its direction.
    blind_zone: (f32, f32),
    on_moved: Option<MovedHandler>,
    on_dragged: Option<MovedHandler>,
}

/// Takes the proportion the divider was left at.
type MovedHandler = Rc<dyn Fn(f32, &mut App)>;

impl Splitter {
    /// A splitter laying `first` and `second` out side by side, or one over the other when
    /// `vertical`, the first taking `proportion` of the room.
    pub fn new(id: impl Into<ElementId>, vertical: bool, proportion: f32, first: impl IntoElement, second: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            vertical,
            proportion,
            first: first.into_any_element(),
            second: second.into_any_element(),
            first_minimum: 0.,
            second_minimum: 0.,
            limits: (0., 1.),
            divider: None,
            divider_color: None,
            blind_zone: (0., 0.),
            on_moved: None,
            on_dragged: None,
        }
    }

    /// Takes the proportion at each step of a drag, for an owner that lays the parts out by it.
    pub fn on_dragged(mut self, on_dragged: impl Fn(f32, &mut App) + 'static) -> Self {
        self.on_dragged = Some(Rc::new(on_dragged));
        self
    }

    /// Runs once the divider has been moved, to remember its proportion (`saveProportion`).
    pub fn on_moved(mut self, on_moved: impl Fn(f32, &mut App) + 'static) -> Self {
        self.on_moved = Some(Rc::new(on_moved));
        self
    }

    /// The line in `color` (`getDivider().setBackground`).
    pub fn divider_color(mut self, color: Hsla) -> Self {
        self.divider_color = Some(color);
        self
    }

    /// The line's ends left unpainted (`setBlindZone`'s insets across the split: left and right
    /// for one over the other).
    pub fn blind_zone(mut self, start: f32, end: f32) -> Self {
        self.blind_zone = (start, end);
        self
    }

    /// The divider `width` wide and painted by `divider`, as a `JBSplitter` creates it
    /// (`DiffSplitter`'s), in place of the one pixel line.
    pub fn divider(mut self, width: f32, divider: impl IntoElement) -> Self {
        self.divider = Some((width, divider.into_any_element()));
        self
    }

    /// The divider of a `JBSplitter`, which shows nothing.
    pub fn plain_divider(self) -> Self {
        self.divider(PLAIN_DIVIDER_WIDTH, div())
    }

    /// Keeps the proportion between `least` and `most` (`setProportion`).
    pub fn limits(mut self, least: f32, most: f32) -> Self {
        self.limits = (least, most);
        self
    }

    /// The components' minimum sizes along the split, which the splitter honors
    /// (`isHonorMinimumSize`).
    pub fn minimum_sizes(mut self, first: f32, second: f32) -> Self {
        self.first_minimum = first;
        self.second_minimum = second;
        self
    }
}

/// `Splitter.computeFirstComponentSize`, without preferred sizes (`myHonorPreferredSize` is off by
/// default): the first component's size in `total`, the room less the divider.
pub fn first_component_size(total: f32, proportion: f32, first_minimum: f32, second_minimum: f32) -> f32 {
    let mut size1 = proportion * total;
    let size2 = total - size1;
    if total < first_minimum + second_minimum {
        size1 = first_minimum / (first_minimum + second_minimum) * total;
    } else if size1 < first_minimum {
        size1 = first_minimum;
    } else if size2 < second_minimum {
        size1 = total - second_minimum;
    }
    size1
}

/// `OnePixelDivider.processMouseMotionEvent`: the proportion a drag to `position` (from the
/// splitter's start) sets in a splitter `thickness` long, each part kept to its minimum
/// (`getMinProportion`) of the room less the divider.
pub fn drag_proportion(position: f32, thickness: f32, first_minimum: f32, second_minimum: f32) -> f32 {
    drag_proportion_with_divider(position, thickness, first_minimum, second_minimum, DIVIDER_WIDTH)
}

fn drag_proportion_with_divider(position: f32, thickness: f32, first_minimum: f32, second_minimum: f32, divider_width: f32) -> f32 {
    let thickness = if thickness == 0. { 1. } else { thickness };
    let total = thickness - divider_width;
    let min_proportion = |minimum: f32| if total > 0. { minimum / total } else { 0. };
    let ratio = position / thickness;
    ratio.max(min_proportion(first_minimum)).min(1. - min_proportion(second_minimum)).clamp(0., 1.)
}

/// `Splitter.doLayout`: the first component's and the divider's whole-pixel sizes in `total`.
pub fn layout(total: f32, proportion: f32, first_minimum: f32, second_minimum: f32) -> (f32, f32) {
    layout_with_divider(total, proportion, first_minimum, second_minimum, DIVIDER_WIDTH)
}

/// `Splitter.doLayout` with a divider `divider_width` wide.
pub fn layout_with_divider(total: f32, proportion: f32, first_minimum: f32, second_minimum: f32, divider_width: f32) -> (f32, f32) {
    let total = total.floor();
    if total <= 0. {
        return (0., 0.);
    }
    if total <= divider_width {
        return (0., total);
    }
    let size1 = first_component_size(total - divider_width, proportion, first_minimum, second_minimum);
    // `(int) Math.round`: halves up.
    ((size1 + 0.5).floor().max(0.), divider_width)
}

impl RenderOnce for Splitter {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| SplitterState::default());
        let proportion = state.read(cx).proportion.unwrap_or(self.proportion);
        let divider: Hsla = self.divider_color.unwrap_or_else(|| cx.theme().color_or("OnePixelDivider.background", 0x26282C));
        let blind_zone = self.blind_zone;
        let vertical = self.vertical;
        let (first_minimum, second_minimum) = (self.first_minimum, self.second_minimum);
        let (least, most) = self.limits;
        let (divider_width, custom) = match self.divider {
            Some((width, element)) => (width, Some(element)),
            None => (DIVIDER_WIDTH, None),
        };
        // Splitter.doLayout uses this pass's allocation. Reusing the previous bounds
        // makes each nested divider fall another frame behind a live window resize.
        crate::size_aware(move |size, _, _| {
            let total = f32::from(if vertical { size.height } else { size.width });
            let (first_size, divider_size) = layout_with_divider(total, proportion, first_minimum, second_minimum, divider_width);
            let custom_divider = custom.is_some();
            let container = div().relative().size_full().flex();
            let container = if vertical { container.flex_col() } else { container };
            let first = div().flex_none().overflow_hidden().child(self.first);
            let first = if vertical { first.w_full().h(px(first_size)) } else { first.h_full().w(px(first_size)) };
            let line = div().flex_none().relative();
            let line = match custom {
                Some(element) => line.child(element),
                // `OnePixelDivider.paint`: the bounds less the blind zone.
                None => line.child(if vertical {
                    div().absolute().top_0().bottom_0().left(px(blind_zone.0)).right(px(blind_zone.1)).bg(divider)
                } else {
                    div().absolute().left_0().right_0().top(px(blind_zone.0)).bottom(px(blind_zone.1)).bg(divider)
                }),
            };
            let line = if vertical { line.w_full().h(px(divider_size)) } else { line.h_full().w(px(divider_size)) };
            let second = div().flex_1().overflow_hidden().child(self.second);
            let second = if vertical { second.w_full().min_h_0() } else { second.h_full().min_w_0() };
            // A divider of the splitter's own is its own zone; the line's reaches over both parts.
            let line_end = first_size + divider_size;
            let zone = if custom_divider { first_size..line_end } else { around_line(first_size) };
            // `getMinProportion`: a part that has less than its minimum already isn't kept from getting smaller.
            let second_size = total - line_end;
            let minimums = [(first_size, first_minimum), (second_size, second_minimum)];
            let minimums = minimums.map(|(size, minimum)| if size < minimum { 0. } else { minimum });
            let (on_moved, on_dragged) = (self.on_moved, self.on_dragged);
            let proportion_at = move |drag: &DividerDrag| {
                let (position, thickness) = drag.along(vertical);
                drag_proportion_with_divider(position, thickness, minimums[0], minimums[1], divider_width)
            };
            let moved = move |drag: &DividerDrag, _: &mut Window, cx: &mut App| {
                let proportion = if drag.by == DividerMove::Centered { 0.5 } else { proportion_at(drag) };
                let proportion = proportion.clamp(least, most);
                state.update(cx, |state, _| state.proportion = Some(proportion));
                let handler = if drag.by == DividerMove::Dragged { &on_dragged } else { &on_moved };
                if let Some(handler) = handler {
                    handler(proportion, cx);
                }
            };
            container
                .child(first)
                .child(line)
                .child(second)
                .child(DividerZone::new(self.id, vertical, zone, moved).centered_by_clicks_on(first_size..line_end))
        })
    }
}

/// `OnePixelDivider.isInDragZone`: nearer to the line at `at` than the zone, on both sides.
pub fn around_line(at: f32) -> Range<f32> {
    at - MOUSE_ZONE + 1.0..at + MOUSE_ZONE
}

/// How a divider came to where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DividerMove {
    /// It is being dragged.
    Dragged,
    /// It was let go there.
    Dropped,
    /// A double click put it in the middle.
    Centered,
}

/// A step of a divider's drag.
pub struct DividerDrag {
    /// Where the mouse is, in the window.
    pub at: Point<Pixels>,
    /// The parent of the divider's zone.
    pub bounds: Bounds<Pixels>,
    pub by: DividerMove,
}

impl DividerDrag {
    /// How far the mouse is along what is split, and how long that is.
    fn along(&self, vertical: bool) -> (f32, f32) {
        let (at, size) = (self.at - self.bounds.origin, self.bounds.size);
        if vertical { (at.y.into(), size.height.into()) } else { (at.x.into(), size.width.into()) }
    }
}

/// A press on a divider whose button is still down.
#[derive(Clone, Copy)]
struct Press {
    button: MouseButton,
    /// Where the mouse has dragged it, if it has moved: letting go there or elsewhere doesn't move it any more.
    dragged_to: Option<Point<Pixels>>,
}

/// The mouse handling of a divider, for whatever lays out the parts: the zone that takes the drag. It lies over all of a
/// relatively positioned parent, after the parts. Any button drags, the resize cursor stays for as long as it is down, and nothing
/// else reacts to the mouse meanwhile.
#[derive(IntoElement)]
pub struct DividerZone {
    id: ElementId,
    vertical: bool,
    /// Across the line, from the parent's start.
    zone: Range<f32>,
    /// The part of the zone where a double click counts, if any does.
    line: Option<Range<f32>>,
    handler: Rc<dyn Fn(&DividerDrag, &mut Window, &mut App)>,
}

impl DividerZone {
    /// The zone of a divider between parts beside each other, or one over the other when `vertical`.
    pub fn new(
        id: impl Into<ElementId>,
        vertical: bool,
        zone: Range<f32>,
        handler: impl Fn(&DividerDrag, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { id: id.into(), vertical, zone, line: None, handler: Rc::new(handler) }
    }

    /// A double click on the `line` moves the divider to the middle. The zone around it takes no clicks (`OnePixelDivider`'s
    /// `MyMouseAdapter` has no `mouseClicked`).
    pub(crate) fn centered_by_clicks_on(mut self, line: Range<f32>) -> Self {
        self.line = Some(line);
        self
    }

    /// The zone around a line one pixel wide at `x` that splits the parent's width, each part of which keeps at least `minimum`
    /// (`getMinProportion`). `set_proportion` takes the first part's share.
    pub fn beside(
        id: impl Into<ElementId>,
        x: Pixels,
        minimum: f32,
        set_proportion: impl Fn(f32, DividerMove, &mut App) + 'static,
    ) -> Self {
        let x = f32::from(x);
        let handler = move |drag: &DividerDrag, _: &mut Window, cx: &mut App| {
            let (position, thickness) = drag.along(false);
            let centered = drag.by == DividerMove::Centered;
            let proportion = if centered { 0.5 } else { drag_proportion_with_divider(position, thickness, minimum, minimum, 0.) };
            set_proportion(proportion, drag.by, cx);
        };
        Self::new(id, false, around_line(x), handler).centered_by_clicks_on(x..x + 1.)
    }
}

impl RenderOnce for DividerZone {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, vertical, zone, line, handler } = self;
        let press = window.use_keyed_state(ElementId::from((id.clone(), "press")), cx, |_, _| None::<Press>);
        let cursor = if vertical { CursorStyle::ResizeUpDown } else { CursorStyle::ResizeLeftRight };
        let held = press.read(cx).is_some().then(|| {
            // The mouse may go anywhere in the window: past a part's minimum size, the divider stays behind.
            let cover = |_, window: &mut Window, _: &mut App| {
                window.insert_hitbox(Bounds::new(Point::default(), window.viewport_size()), HitboxBehavior::BlockMouseExceptScroll);
            };
            deferred(canvas(cover, move |_, _, window, _| window.set_window_cursor_style(cursor)).absolute())
        });
        let (start, size) = (px(zone.start), px(zone.end - zone.start));
        let pressed = press.clone();
        let zone = div().id(id).absolute().cursor(cursor).on_any_mouse_down(move |event, _, cx| {
            cx.stop_propagation();
            pressed.write(cx, Some(Press { button: event.button, dragged_to: None }));
        });
        let zone = if vertical { zone.left_0().right_0().top(start).h(size) } else { zone.top_0().bottom_0().left(start).w(size) };
        // Listened for whenever it draws, not only once a frame has drawn with the button down: a quick click releases before that.
        let follow = move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
            let (moved, dragged) = (press.clone(), handler.clone());
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                let Some(held) = *moved.read(cx) else { return };
                if phase != DispatchPhase::Bubble {
                    return;
                }
                // AWT reports a drag only while the button is down, so one without it ends a drag whose release was missed.
                if event.pressed_button == Some(held.button) {
                    moved.write(cx, Some(Press { dragged_to: Some(event.position), ..held }));
                    dragged(&DividerDrag { at: event.position, bounds, by: DividerMove::Dragged }, window, cx);
                } else {
                    moved.write(cx, None);
                    if let Some(at) = held.dragged_to {
                        dragged(&DividerDrag { at, bounds, by: DividerMove::Dropped }, window, cx);
                    }
                }
                window.refresh();
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                let Some(held) = *press.read(cx) else { return };
                if phase != DispatchPhase::Capture || event.button != held.button {
                    return;
                }
                cx.stop_propagation();
                press.write(cx, None);
                if let Some(at) = held.dragged_to {
                    handler(&DividerDrag { at, bounds, by: DividerMove::Dropped }, window, cx);
                } else if event.click_count == 2 {
                    let click = DividerDrag { at: event.position, bounds, by: DividerMove::Centered };
                    if line.as_ref().is_some_and(|line| line.contains(&click.along(vertical).0)) {
                        handler(&click, window, cx);
                    }
                }
                window.refresh();
            });
        };
        let follow = canvas(|_, _, _| {}, follow).absolute().top_0().left_0().size_full();
        div().absolute().top_0().left_0().size_full().child(zone).child(follow).children(held)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, Modifiers, MouseDownEvent, Render, TestAppContext, VisualTestContext, point, size};

    use super::*;

    /// A splitter 601 long with parts of at least 60, and what was heard: the presses below it (`b`), and where it was moved to.
    struct Host {
        plain: bool,
        first: Rc<RefCell<Pixels>>,
        heard: Rc<RefCell<Vec<String>>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (first, heard, moved) = (self.first.clone(), self.heard.clone(), self.heard.clone());
            let record = canvas(move |bounds, _, _| *first.borrow_mut() = bounds.size.width, |_, _, _, _| {});
            let below = div().size_full().on_any_mouse_down(move |_, _, _| heard.borrow_mut().push("b".into()));
            let splitter = Splitter::new("splitter", false, 0.3, record.size_full(), below).minimum_sizes(60., 60.);
            let splitter = splitter.on_moved(move |proportion, _| moved.borrow_mut().push(format!("{proportion:.2}")));
            let splitter = if self.plain { splitter.plain_divider() } else { splitter };
            div().w(px(601.)).h(px(501.)).child(splitter)
        }
    }

    struct Fixture {
        cx: VisualTestContext,
        first: Rc<RefCell<Pixels>>,
        heard: Rc<RefCell<Vec<String>>>,
    }

    impl Fixture {
        fn new(plain: bool, cx: &mut TestAppContext) -> Self {
            cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
            let (first, heard) = (Rc::<RefCell<Pixels>>::default(), Rc::<RefCell<Vec<String>>>::default());
            let host = Host { plain, first: first.clone(), heard: heard.clone() };
            let (_, cx) = cx.add_window_view(|_, _| host);
            cx.simulate_resize(size(px(700.), px(600.)));
            cx.run_until_parked_with_frame();
            Self { cx, first, heard }
        }

        /// Where the line is, and what was heard since the last time.
        fn state(&mut self) -> String {
            self.cx.run_until_parked_with_frame();
            let heard = self.heard.borrow_mut().drain(..).map(|what| format!(" {what}")).collect::<String>();
            format!("{}{heard}", f32::from(*self.first.borrow()))
        }

        fn down(&mut self, x: f32, button: MouseButton, click_count: usize) {
            let position = point(px(x), px(100.));
            self.cx.simulate_event(MouseDownEvent { button, position, click_count, ..Default::default() });
        }

        fn up(&mut self, x: f32, button: MouseButton, click_count: usize) {
            let position = point(px(x), px(100.));
            self.cx.simulate_event(MouseUpEvent { button, position, click_count, ..Default::default() });
        }

        fn drag(&mut self, x: f32, button: Option<MouseButton>) -> String {
            self.cx.simulate_mouse_move(point(px(x), px(100.)), button, Modifiers::none());
            self.state()
        }

        fn clicks(&mut self, x: f32, button: MouseButton, count: usize) -> String {
            for click in 1..=count {
                self.down(x, button, click);
                self.up(x, button, click);
            }
            self.state()
        }
    }

    #[gpui::test]
    fn any_button_drags_from_around_the_line(cx: &mut TestAppContext) {
        let mut splitter = Fixture::new(false, cx);
        assert_eq!(splitter.state(), "180");
        for (from, taken) in [(174., false), (175., true), (180., true), (185., true), (186., false)] {
            for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
                splitter.down(from, button, 1);
                let line = splitter.drag(from + 10., Some(button));
                let expected = if taken { format!("{}", from + 10.) } else { "180".into() };
                assert_eq!(line.split(' ').next(), Some(&*expected), "from {from}");
                splitter.drag(180., Some(button));
                splitter.up(180., button, 1);
                let below = if taken || from < 180. { "" } else { " b" };
                assert_eq!(line, format!("{expected}{below}"));
                splitter.state();
            }
        }
        // As far as the parts' minimum sizes let it.
        splitter.down(180., MouseButton::Left, 1);
        let far = [-400., 80., 900., 210.].map(|x| splitter.drag(x, Some(MouseButton::Left)));
        assert_eq!(far, ["60", "80", "540", "210"]);
        splitter.up(210., MouseButton::Left, 1);
        assert_eq!(splitter.state(), "210 0.35");
        assert_eq!(splitter.drag(300., None), "210");
    }

    #[gpui::test]
    fn a_double_click_on_the_line_halves_the_room(cx: &mut TestAppContext) {
        let mut splitter = Fixture::new(false, cx);
        assert_eq!(splitter.clicks(180., MouseButton::Left, 1), "180");
        assert_eq!(splitter.clicks(183., MouseButton::Left, 2), "180", "beside the line");
        assert_eq!(splitter.clicks(180., MouseButton::Right, 2), "300 0.50");
        assert_eq!(splitter.clicks(300., MouseButton::Left, 2), "300 0.50");
        let mut splitter = Fixture::new(true, cx);
        assert_eq!(splitter.state(), "178");
        assert_eq!(splitter.clicks(177., MouseButton::Left, 2), "178");
        assert_eq!(splitter.clicks(184., MouseButton::Left, 2), "297 0.50", "anywhere on a wide divider");
    }

    #[gpui::test]
    fn a_drag_ends_without_a_frame_or_a_release(cx: &mut TestAppContext) {
        let mut splitter = Fixture::new(false, cx);
        // Let go before the next frame.
        splitter.down(182., MouseButton::Left, 1);
        splitter.up(182., MouseButton::Left, 1);
        splitter.down(400., MouseButton::Left, 1);
        assert_eq!(splitter.drag(420., Some(MouseButton::Left)), "180 b");
        splitter.up(420., MouseButton::Left, 1);
        // Let go where the window didn't hear of it.
        splitter.down(180., MouseButton::Left, 1);
        assert_eq!(splitter.drag(200., Some(MouseButton::Left)), "200");
        assert_eq!(splitter.drag(300., None), "200 0.33");
        assert_eq!(splitter.drag(310., Some(MouseButton::Left)), "200");
    }

    #[test]
    fn drags_as_one_pixel_divider_does() {
        // Half way along a 101 pixel splitter...
        assert_eq!(drag_proportion(50.5, 101., 0., 0.), 0.5);
        // ...and kept to the parts' minimum sizes.
        assert_eq!(drag_proportion(5., 101., 20., 0.), 0.2);
        assert_eq!(drag_proportion(95., 101., 0., 30.), 0.7);
    }

    #[test]
    fn lays_out_as_splitter_does() {
        // The log's branches splitter at 1280: 0.3 of the 1279 left by the divider.
        assert_eq!(layout(1280., 0.3, 0., 0.), (384., 1.));
        // Its details splitter at 895: 0.7 of 894.
        assert_eq!(layout(895., 0.7, 0., 0.), (626., 1.));
        // Minimum sizes: the first keeps its own, or the second its own...
        assert_eq!(layout(101., 0.1, 30., 20.), (30., 1.));
        assert_eq!(layout(101., 0.9, 30., 20.), (80., 1.));
        // ...and with too little room for both they share it by their ratio.
        assert_eq!(layout(41., 0.5, 30., 10.), (30., 1.));
    }
}
