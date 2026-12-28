// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ui/components/GradientViewport.java.

//! What a scrolled view shows at the edges it goes on behind: its background fading in towards them, and maybe a header that
//! stays at the top.

use gpui::{AnyElement, App, Axis, Bounds, Edges, Hsla, IntoElement, ParentElement as _, Pixels, ScrollHandle, Styled as _, Window};
use gpui::{canvas, div, point, px, size};

use crate::java2d::gradient_paint;

/// The fading edges of a pane (`GradientViewport`). They go over its content and under its bars.
#[derive(Clone, Copy, Debug)]
pub struct GradientEdges {
    /// How far each edge fades; one with none doesn't.
    insets: Edges<f32>,
    /// The view's.
    background: Hsla,
    /// Whether an edge fades that has a scroll bar at it too (`forScrollBars`).
    for_scroll_bars: bool,
    /// Whether the pane has a bar at the right and at the bottom, once there is something to scroll.
    bars: (bool, bool),
}

impl GradientEdges {
    pub fn new(insets: Edges<f32>, background: Hsla) -> Self {
        Self { insets, background, for_scroll_bars: false, bars: (true, true) }
    }

    /// The top edge alone, in a pane with bars.
    pub fn top(inset: f32, background: Hsla) -> Self {
        Self::new(Edges { top: inset, ..Edges::default() }, background).for_scroll_bars()
    }

    /// Edges with a scroll bar fade as well.
    pub fn for_scroll_bars(self) -> Self {
        Self { for_scroll_bars: true, ..self }
    }

    /// The pane never has this bar.
    pub fn without_bar(self, axis: Axis) -> Self {
        let bars = match axis {
            Axis::Vertical => (false, self.bars.1),
            Axis::Horizontal => (self.bars.0, false),
        };
        Self { bars, ..self }
    }

    /// The edges over what `handle` scrolls.
    pub fn over(self, handle: &ScrollHandle) -> impl IntoElement + use<> {
        self.with_header(handle, |_, _| None)
    }

    /// The edges under a header (`getHeader`), which has a height and is asked for once the content's place is known.
    pub fn with_header<H: FnOnce(&mut Window, &mut App) -> Option<(f32, AnyElement)> + 'static>(
        self,
        handle: &ScrollHandle,
        header: H,
    ) -> impl IntoElement + use<H> {
        let handle = handle.clone();
        let layer = crate::size_aware::with_allocation(move |_, window, cx| {
            let header = header(window, cx);
            let top = header.as_ref().map_or(0., |(height, _)| *height);
            let simplified = crate::UiSettings::get(cx).simplified;
            let edges = canvas(|_, _, _| {}, move |_, _, window, _| self.paint(&handle, top, window));
            div().relative().size_full().children((!simplified).then(|| edges.absolute().top_0().left_0().size_full())).children(
                header.map(|(height, header)| {
                    div().absolute().top_0().left_0().right_0().h(px(height)).overflow_hidden().bg(self.background).child(header)
                }),
            )
        });
        div().absolute().top_0().left_0().size_full().child(layer)
    }

    /// How far each edge fades now in a viewport scrolled by `offset` of at most `max`.
    fn fading(&self, offset: gpui::Point<Pixels>, max: gpui::Point<Pixels>) -> Edges<f32> {
        let when = |on: bool, inset: f32| if on { inset } else { 0. };
        // A bar is at the right and at the bottom.
        let has_bar = |has: bool, max: Pixels| !self.for_scroll_bars && has && max > px(0.);
        Edges {
            top: when(offset.y < px(0.), self.insets.top),
            left: when(offset.x < px(0.), self.insets.left),
            bottom: when(-offset.y < max.y && !has_bar(self.bars.1, max.x), self.insets.bottom),
            right: when(-offset.x < max.x && !has_bar(self.bars.0, max.y), self.insets.right),
        }
    }

    /// `paintGradient`, below a header `top` high.
    fn paint(self, handle: &ScrollHandle, top: f32, window: &mut Window) {
        let viewport = handle.bounds();
        let (width, height) = (f32::from(viewport.size.width), f32::from(viewport.size.height));
        let edges = self.fading(handle.offset(), handle.max_offset());
        let (x1, x4) = (0., width);
        // The bottom edge ends as far above the bottom as the top one starts below the top.
        let (y1, y4) = (top, height - top);
        let (x2, x3) = (x1 + edges.left, x4 - edges.right);
        let (y2, y3) = (y1 + edges.top, y4 - edges.bottom);
        // Each edge is a trapezoid from the outer rectangle to the inner one, in a gradient from its outer side to its inner one.
        let sides = [
            (x1 != x2, [(x1, y1), (x2, y2), (x2, y3), (x1, y4)], (1., 0.)),
            (x3 != x4, [(x4, y1), (x3, y2), (x3, y3), (x4, y4)], (-1., 0.)),
            (y1 != y2, [(x1, y1), (x2, y2), (x3, y2), (x4, y1)], (0., 1.)),
            (y3 != y4, [(x1, y4), (x2, y3), (x3, y3), (x4, y4)], (0., -1.)),
        ];
        for (_, corners, inwards) in sides.into_iter().filter(|(fades, ..)| *fades) {
            fade(corners, inwards, viewport.origin, self.background, window);
        }
    }
}

/// Fills a trapezoid with `color`, which fades out from its outer side in the direction `inwards`. Its corners: the outer side's
/// start, the inner one's start and end, and the outer one's end.
fn fade(corners: [(f32, f32); 4], (dx, dy): (f32, f32), origin: gpui::Point<Pixels>, color: Hsla, window: &mut Window) {
    let least = corners.iter().fold((f32::MAX, f32::MAX), |least, at| (least.0.min(at.0), least.1.min(at.1)));
    let most = corners.iter().fold((f32::MIN, f32::MIN), |most, at| (most.0.max(at.0), most.1.max(at.1)));
    let (width, height) = (most.0 - least.0, most.1 - least.1);
    if width <= 0. || height <= 0. {
        return;
    }
    let outer = (if dx < 0. { width } else { 0. }, if dy < 0. { height } else { 0. });
    let inner = (outer.0 + dx * width, outer.1 + dy * height);
    let paint = gradient_paint((width, height), outer, color, inner, color.alpha(0.));
    let at = |(x, y): (f32, f32)| origin + point(px(x), px(y));
    // Without a neighbor that fades too it is a rectangle.
    let is_rectangle = corners.iter().all(|(x, y)| (*x == least.0 || *x == most.0) && (*y == least.1 || *y == most.1));
    if is_rectangle {
        return window.paint_quad(gpui::fill(Bounds::new(at(least), size(px(width), px(height))), paint));
    }
    // Two edges meet at a slant, which Java2D draws in whole pixels: a line of them at a time, each as long as it is at its middle.
    let scale = window.scale_factor();
    let depth = if dx == 0. { height } else { width };
    let [outer_start, inner_start, inner_end, outer_end] = corners.map(|(x, y)| if dx == 0. { x } else { y });
    let lines = (depth * scale).round() as i32;
    for line in 0..lines {
        let inwards = (line as f32 + 0.5) / lines as f32;
        let along = |from: f32, to: f32| from + (to - from) * inwards;
        // A pixel is in if its middle is.
        let snapped = |v: f32| (v * scale - 0.5).ceil() / scale;
        let (start, end) = (snapped(along(outer_start, inner_start)), snapped(along(outer_end, inner_end)));
        let near = line as f32 / scale;
        let near = if dx + dy > 0. { near } else { depth - near - 1. / scale };
        let line = match dx == 0. {
            true => Bounds::new(at((start, least.1 + near)), size(px(end - start), px(1. / scale))),
            false => Bounds::new(at((least.0 + near, start)), size(px(1. / scale), px(end - start))),
        };
        window.paint_quad(gpui::fill(line, color.alpha(color.a * (1. - inwards))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges(insets: [f32; 4]) -> GradientEdges {
        let [top, right, bottom, left] = insets;
        GradientEdges::new(Edges { top, right, bottom, left }, gpui::black())
    }

    fn at(x: f32, y: f32) -> gpui::Point<Pixels> {
        point(px(x), px(y))
    }

    #[test]
    fn edges_fade_where_there_is_more() {
        let edges = edges([5., 5., 5., 5.]).for_scroll_bars();
        let fading = |offset, max| {
            let edges: Edges<f32> = edges.fading(offset, max);
            [edges.top, edges.right, edges.bottom, edges.left]
        };
        assert_eq!(fading(at(0., 0.), at(0., 0.)), [0.; 4]);
        assert_eq!(fading(at(0., 0.), at(0., 90.)), [0., 0., 5., 0.]);
        assert_eq!(fading(at(0., -40.), at(0., 90.)), [5., 0., 5., 0.]);
        assert_eq!(fading(at(-20., -90.), at(20., 90.)), [5., 0., 0., 5.]);
    }

    #[test]
    fn edges_with_a_bar_do_not() {
        let edges = edges([10.; 4]);
        let fading = |edges: GradientEdges| {
            let edges = edges.fading(at(-20., -40.), at(50., 90.));
            [edges.top, edges.right, edges.bottom, edges.left]
        };
        assert_eq!(fading(edges), [10., 0., 0., 10.]);
        assert_eq!(fading(edges.without_bar(Axis::Vertical)), [10., 10., 0., 10.]);
        assert_eq!(fading(edges.without_bar(Axis::Horizontal)), [10., 0., 10., 10.]);
    }
}
