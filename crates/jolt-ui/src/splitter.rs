// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/ui/src/com/intellij/openapi/ui/Splitter.java (doLayout, computeFirstComponentSize)
// - platform/platform-api/src/com/intellij/ui/OnePixelSplitter.java

//! `OnePixelSplitter`: two components side by side (or one over the other) with a one pixel
//! divider between them, the first taking `proportion` of the room. Each keeps its minimum size
//! while there is room for both; with less, they share it in the ratio of their minimum sizes
//! (`LackOfSpaceStrategy.SIMPLE_RATIO`). Dragging the divider (`OnePixelDivider`, within
//! `ide.splitter.mouseZone` of it) sets the proportion; double-clicking it halves the room.

use gpui::{
    AnyElement, App, CursorStyle, DispatchPhase, ElementId, Hsla, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, RenderOnce, Styled, Window, canvas, div, prelude::*, px,
};

use crate::ActiveTheme as _;

/// `OnePixelSplitter`'s divider width.
const DIVIDER_WIDTH: f32 = 1.;
/// `Splitter`'s own divider width, a plain `JBSplitter`'s.
pub const PLAIN_DIVIDER_WIDTH: f32 = 7.;
/// `ide.splitter.mouseZone`: how far from the divider a drag starts.
const MOUSE_ZONE: f32 = 6.;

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
type MovedHandler = std::rc::Rc<dyn Fn(f32, &mut App)>;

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
        self.on_dragged = Some(std::rc::Rc::new(on_dragged));
        self
    }

    /// Runs once the divider has been moved, to remember its proportion (`saveProportion`).
    pub fn on_moved(mut self, on_moved: impl Fn(f32, &mut App) + 'static) -> Self {
        self.on_moved = Some(std::rc::Rc::new(on_moved));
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
            // The drag zone around the divider, over both parts; a divider of the splitter's own
            // is its own zone.
            let (zone_start, zone_size) = if custom_divider {
                (px(first_size), px(divider_size))
            } else {
                (px(first_size - MOUSE_ZONE + 1.), px(2. * MOUSE_ZONE - 1. + divider_size))
            };
            let (on_moved, on_dragged) = (self.on_moved, self.on_dragged);
            container.child(first).child(line).child(second).child(DividerZone {
                id: self.id,
                vertical,
                start: zone_start,
                size: zone_size,
                divider_width,
                minimums: (first_minimum, second_minimum),
                set_proportion: std::rc::Rc::new(move |proportion, by, cx| {
                    let proportion = proportion.clamp(least, most);
                    state.update(cx, |state, _| state.proportion = Some(proportion));
                    let handler = if by == DividerMove::Dragged { &on_dragged } else { &on_moved };
                    if let Some(handler) = handler {
                        handler(proportion, cx);
                    }
                }),
            })
        })
    }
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

type ProportionHandler = std::rc::Rc<dyn Fn(f32, DividerMove, &mut App)>;

/// `OnePixelDivider`'s mouse handling, for a component that lays out the parts itself (`Splittable`): the zone that takes the
/// drag. It lies over all of a relatively positioned parent, after the parts.
#[derive(IntoElement)]
pub struct DividerZone {
    id: ElementId,
    vertical: bool,
    start: gpui::Pixels,
    size: gpui::Pixels,
    divider_width: f32,
    minimums: (f32, f32),
    set_proportion: ProportionHandler,
}

impl DividerZone {
    /// The zone around a line one pixel wide at `x` that splits the parent's width, each part of which keeps at least `minimum`
    /// (`getMinProportion`). `set_proportion` takes the first part's share.
    pub fn beside(
        id: impl Into<ElementId>,
        x: gpui::Pixels,
        minimum: f32,
        set_proportion: impl Fn(f32, DividerMove, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            vertical: false,
            start: x - px(MOUSE_ZONE - 1.),
            size: px(2. * MOUSE_ZONE - 1.),
            divider_width: 0.,
            minimums: (minimum, minimum),
            set_proportion: std::rc::Rc::new(set_proportion),
        }
    }
}

impl RenderOnce for DividerZone {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self { id, vertical, start, size, divider_width, minimums, set_proportion } = self;
        // Where a drag has brought it, if one is underway.
        let drag = window.use_keyed_state(ElementId::from((id.clone(), "drag")), cx, |_, _| None::<Option<f32>>);
        let (pressed, centered) = (drag.clone(), set_proportion.clone());
        let zone = div()
            .id(id)
            .absolute()
            .cursor(if vertical { CursorStyle::ResizeUpDown } else { CursorStyle::ResizeLeftRight })
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                cx.stop_propagation();
                if event.click_count == 2 {
                    centered(0.5, DividerMove::Centered, cx);
                } else {
                    pressed.write(cx, Some(None));
                }
                window.refresh();
            });
        let zone = if vertical { zone.left_0().right_0().top(start).h(size) } else { zone.top_0().bottom_0().left(start).w(size) };
        let follow = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                if drag.read(cx).is_none() {
                    return;
                }
                let (moved, dragged) = (drag.clone(), set_proportion.clone());
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || event.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    let (position, thickness) = if vertical {
                        (event.position.y - bounds.origin.y, bounds.size.height)
                    } else {
                        (event.position.x - bounds.origin.x, bounds.size.width)
                    };
                    let proportion =
                        drag_proportion_with_divider(f32::from(position), f32::from(thickness), minimums.0, minimums.1, divider_width);
                    moved.write(cx, Some(Some(proportion)));
                    dragged(proportion, DividerMove::Dragged, cx);
                    window.refresh();
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        if let Some(Some(proportion)) = drag.read(cx).clone() {
                            set_proportion(proportion, DividerMove::Dropped, cx);
                        }
                        drag.write(cx, None);
                        window.refresh();
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        div().absolute().top_0().left_0().size_full().child(zone).child(follow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
