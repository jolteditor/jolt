// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsUICustomization.kt (paintIslandAreaRaw).

//! Islands: the rounded panels tool windows and the editor sit on.
//!
//! IntelliJ gives each island component a frame of half of `Island.borderWidth` and paints over
//! it after the children: the frame and the four corners in the window color, then a 1px border
//! in `Island.borderColor` (lines along the edges and circular arcs at the corners). The children
//! sit inside the component's own insets, `Island.ToolWindow.insets` (3, the frame) or
//! `Island.Editor.insets` (2, so the editors' outer pixels lie under the frame). Here the frame is
//! the element's margin, which shows the window background, the content is clipped to the island
//! area as the frame would cover it, and the border is painted over the content.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Bounds, Div, Edges, Hsla, IntoElement, ParentElement, PathBuilder, Pixels, Styled, Window, canvas, div, fill, point, px, size};
use jolt_ui::Theme;
use jolt_ui::current_theme::islands;

use crate::main_toolbar::FrameGradient;

/// What the corners outside of the editors' island are filled with, over what the editors paint there (`paintIslandAreaRaw`):
/// the window color, or the project's gradient. A row of tabs on top doesn't reach the corners there.
#[derive(Clone, Copy)]
pub struct IslandCorners {
    pub window: Hsla,
    pub gradient: Option<FrameGradient>,
    pub top: bool,
}

/// A tool window island around `content`, filled with `background`.
pub fn island(theme: &Theme, background: Hsla, content: impl IntoElement) -> Div {
    island_with_insets(theme, background, IslandFills::default(), None, islands::tool_window_insets(theme), content)
}

/// Where the content of an island has a background of its own. gpui clips children to rectangles, so painted by them it would cover
/// the island's rounded corners: the island paints it instead.
#[derive(Clone, Default)]
pub struct IslandFills(Rc<RefCell<Vec<(Bounds<Pixels>, Hsla)>>>);

impl IslandFills {
    /// An element that gives the area it takes `color`.
    pub fn area(&self, color: Hsla) -> impl IntoElement + use<> {
        let fills = self.0.clone();
        canvas(move |bounds, _, _| fills.borrow_mut().push((bounds, color)), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
    }
}

/// The editor island around `content`, filled with `background`, and in parts of it with `fills`.
pub fn editor_island(theme: &Theme, background: Hsla, fills: IslandFills, corners: IslandCorners, content: impl IntoElement) -> Div {
    island_with_insets(theme, background, fills, Some(corners), islands::editor_insets(theme), content)
}

fn island_with_insets(
    theme: &Theme,
    background: Hsla,
    fills: IslandFills,
    corners: Option<IslandCorners>,
    insets: Edges<Pixels>,
    content: impl IntoElement,
) -> Div {
    let geometry = Geometry {
        radius: islands::radius(theme),
        border_arc_length: px(theme.int("Island.borderArcLength", 14) as f32),
        offset: islands::margin(theme),
        border: islands::border_color(theme),
    };
    // The content box, from the island area (the component less its frame).
    let outset = |inset: Pixels| geometry.offset - inset;
    div()
        .relative()
        .m(geometry.offset)
        .child(
            // Laid out before the content, which then says what it fills.
            canvas(
                {
                    let fills = fills.0.clone();
                    move |_, _, _| fills.borrow_mut().clear()
                },
                {
                    let fills = fills.0;
                    move |bounds, _, window, _| {
                        geometry.paint_area(bounds, background, window);
                        for (area, color) in fills.borrow().iter().filter(|(_, color)| *color != background) {
                            let mask = Some(gpui::ContentMask { bounds: *area });
                            window.with_content_mask(mask, |window| geometry.paint_area(bounds, *color, window));
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        )
        .child(
            div().absolute().size_full().overflow_hidden().child(
                div()
                    .absolute()
                    .top(-outset(insets.top))
                    .left(-outset(insets.left))
                    .bottom(-outset(insets.bottom))
                    .right(-outset(insets.right))
                    .child(content.into_any_element()),
            ),
        )
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    if let Some(corners) = &corners {
                        geometry.paint_corners(bounds, corners, window);
                    }
                    geometry.paint_border(bounds, window)
                },
            )
            .absolute()
            .size_full(),
        )
}

#[derive(Clone, Copy)]
struct Geometry {
    /// `Island.arc` / 2.
    radius: Pixels,
    /// `Island.borderArcLength`: where the straight border lines start, from the component edge.
    border_arc_length: Pixels,
    /// Half of `Island.borderWidth`: the frame around the island.
    offset: Pixels,
    border: Hsla,
}

impl Geometry {
    /// `bounds` is the island area: the component without its frame. The area has its corners cut
    /// by quadratic curves from `radius` along one edge to `radius` along the other, the corner
    /// itself being the control point. This is what remains once IntelliJ fills each corner with
    /// the window color.
    fn paint_area(&self, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
        let r = self.radius;
        // Java2D normalizes antialiased paths to the nearest quarter pixel (floor(x + 0.25) + 0.25),
        // which moves a path on whole pixels a quarter pixel right and down.
        let quarter = px(0.25);
        let (x0, y0) = (bounds.origin.x + quarter, bounds.origin.y + quarter);
        let (x1, y1) = (x0 + bounds.size.width, y0 + bounds.size.height);
        let mut path = PathBuilder::fill();
        path.move_to(point(x0, y0 + r));
        path.curve_to(point(x0 + r, y0), point(x0, y0));
        path.line_to(point(x1 - r, y0));
        path.curve_to(point(x1, y0 + r), point(x1, y0));
        path.line_to(point(x1, y1 - r));
        path.curve_to(point(x1 - r, y1), point(x1, y1));
        path.line_to(point(x0 + r, y1));
        path.curve_to(point(x0, y1 - r), point(x0, y1));
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }

    /// The corners cut off the island area, over its content.
    fn paint_corners(&self, bounds: Bounds<Pixels>, corners: &IslandCorners, window: &mut Window) {
        // As in `paint_area`.
        let (r, quarter) = (self.radius, px(0.25));
        let (x0, y0) = (bounds.origin.x + quarter, bounds.origin.y + quarter);
        let (x1, y1) = (x0 + bounds.size.width, y0 + bounds.size.height);
        for (x, y, right, down) in [(x0, y0, 1., 1.), (x1, y0, -1., 1.), (x1, y1, -1., -1.), (x0, y1, 1., -1.)] {
            if y == y0 && !corners.top {
                continue;
            }
            // From the pixels' edge, which the corner itself is a quarter pixel inside of.
            let edge = point(x - quarter, y - quarter);
            let mut path = PathBuilder::fill();
            path.move_to(edge);
            path.line_to(point(x + r * right, edge.y));
            path.line_to(point(x + r * right, y));
            path.curve_to(point(x, y + r * down), point(x, y));
            path.line_to(point(edge.x, y + r * down));
            path.close();
            if let Ok(path) = path.build() {
                let color = corners.gradient.map_or(corners.window, |gradient| gradient.color_at(edge));
                window.paint_path(path, color);
            }
        }
    }

    /// The border: `drawLine` along each edge from `borderArcLength` in from the corners and
    /// `drawArc` quarter circles of diameter `Island.arc` at the corners, 1px wide. The lines sit on
    /// the component's `offset` lines, which are the last pixels of the island area on the left
    /// and top but the first pixels past it on the right and bottom, so with the Islands themes
    /// (border color = island color) islands reach one pixel further right and down. Java2D strokes
    /// these with antialiasing and normalization, which centers them on device pixels: at 2x a line covers half of the
    /// device pixels on both sides of its middle one.
    fn paint_border(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let (x0, y0) = (bounds.origin.x, bounds.origin.y);
        let (w, h) = (bounds.size.width, bounds.size.height);
        // From the island area's origin: the component edge is `offset` further out.
        let from = self.border_arc_length - self.offset;
        let color = self.border;
        let scale = window.scale_factor();
        // The center of the device pixel right of and below a point.
        let center = px(0.5 / scale);
        let half = px(0.5);

        // Left, top, right, bottom lines. `BasicStroke`'s square caps reach half its width further.
        let mut line = |x: Pixels, y: Pixels, length: Pixels, is_vertical: bool| {
            let along = |v: Pixels| v + center - half;
            for (start, thickness, coverage) in line_coverage(scale) {
                let (across, length) = (px(start / scale), length + px(1.));
                let bounds = if is_vertical {
                    Bounds::new(point(x + across, along(y)), size(px(thickness / scale), length))
                } else {
                    Bounds::new(point(along(x), y + across), size(length, px(thickness / scale)))
                };
                window.paint_quad(fill(bounds, color.opacity(coverage)));
            }
        };
        line(x0, y0 + from, h - from * 2., true);
        line(x0 + from, y0, w - from * 2., false);
        line(x0 + w, y0 + from, h - from * 2., true);
        line(x0 + from, y0 + h, w - from * 2., false);

        // Arcs of the circle inscribed in a square of `Island.arc` at each corner of the component's
        // inner rectangle (which spans to `w` and `h`, one past the island area's last pixel).
        let r = self.radius;
        let corners = [
            (point(x0 + r + center, y0 + r + center), Quarter::TopLeft),
            (point(x0 + w - r + center, y0 + r + center), Quarter::TopRight),
            (point(x0 + w - r + center, y0 + h - r + center), Quarter::BottomRight),
            (point(x0 + r + center, y0 + h - r + center), Quarter::BottomLeft),
        ];
        let mut path = PathBuilder::stroke(px(1.));
        for (center, quarter) in corners {
            quarter.add_to(&mut path, center, r);
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

/// How a line a logical pixel wide, centered on a device pixel, covers the device pixels across it: their start from that
/// pixel's, how many, and how much of them.
fn line_coverage(scale: f32) -> impl Iterator<Item = (f32, f32, f32)> {
    let (start, end) = (0.5 - scale / 2., 0.5 + scale / 2.);
    let (full_start, full_end) = (start.ceil(), end.floor());
    [
        (start.floor(), full_start - start.floor(), full_start - start),
        (full_start, full_end - full_start, 1.),
        (full_end, end.ceil() - full_end, end - full_end),
    ]
    .into_iter()
    .filter(|(_, thickness, coverage)| *thickness > 0. && *coverage > 0.)
}

#[derive(Clone, Copy)]
enum Quarter {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

impl Quarter {
    /// Adds this quarter of the circle around `c` as a cubic Bézier (the standard 0.5523 approximation), with square caps of a
    /// line 1px wide.
    fn add_to(self, path: &mut PathBuilder, c: gpui::Point<Pixels>, r: Pixels) {
        const K: f32 = 0.552_284_8;
        let k = r * K;
        let (start, a, b, end) = match self {
            Quarter::TopLeft => (point(c.x, c.y - r), point(c.x - k, c.y - r), point(c.x - r, c.y - k), point(c.x - r, c.y)),
            Quarter::TopRight => (point(c.x + r, c.y), point(c.x + r, c.y - k), point(c.x + k, c.y - r), point(c.x, c.y - r)),
            Quarter::BottomRight => (point(c.x, c.y + r), point(c.x + k, c.y + r), point(c.x + r, c.y + k), point(c.x + r, c.y)),
            Quarter::BottomLeft => (point(c.x - r, c.y), point(c.x - r, c.y + k), point(c.x - k, c.y + r), point(c.x, c.y + r)),
        };
        // Each end goes on by half the width, away from its control point.
        let cap = |at: gpui::Point<Pixels>, control: gpui::Point<Pixels>| at + (at - control) * (0.5 / f32::from(k).max(0.5));
        path.move_to(cap(start, a));
        path.line_to(start);
        path.cubic_bezier_to(end, a, b);
        path.line_to(cap(end, b));
    }
}

#[cfg(test)]
mod tests {
    use super::line_coverage;

    #[test]
    fn a_line_covers_the_device_pixels_as_java2d() {
        assert_eq!(line_coverage(1.).collect::<Vec<_>>(), [(0., 1., 1.)]);
        assert_eq!(line_coverage(2.).collect::<Vec<_>>(), [(-1., 1., 0.5), (0., 1., 1.), (1., 1., 0.5)]);
        assert_eq!(line_coverage(3.).collect::<Vec<_>>(), [(-1., 3., 1.)]);
    }
}
