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

/// A tool window island around `content`, filled with `background`.
pub fn island(theme: &Theme, background: Hsla, content: impl IntoElement) -> Div {
    island_with_insets(theme, background, IslandFills::default(), islands::tool_window_insets(theme), content)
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
pub fn editor_island(theme: &Theme, background: Hsla, fills: IslandFills, content: impl IntoElement) -> Div {
    island_with_insets(theme, background, fills, islands::editor_insets(theme), content)
}

fn island_with_insets(theme: &Theme, background: Hsla, fills: IslandFills, insets: Edges<Pixels>, content: impl IntoElement) -> Div {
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
        .child(canvas(|_, _, _| {}, move |bounds, _, window, _| geometry.paint_border(bounds, window)).absolute().size_full())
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

    /// The border: `drawLine` along each edge from `borderArcLength` in from the corners and
    /// `drawArc` quarter circles of diameter `Island.arc` at the corners, 1px wide. The lines sit on
    /// the component's `offset` lines, which are the last pixels of the island area on the left
    /// and top but the first pixels past it on the right and bottom, so with the Islands themes
    /// (border color = island color) islands reach one pixel further right and down. Java2D strokes
    /// these with antialiasing and normalization, which centers them on pixel centers.
    fn paint_border(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let (x0, y0) = (bounds.origin.x, bounds.origin.y);
        let (w, h) = (bounds.size.width, bounds.size.height);
        // From the island area's origin: the component edge is `offset` further out.
        let from = self.border_arc_length - self.offset;
        let color = self.border;

        // Left, top, right, bottom lines, each covering one pixel row or column.
        window.paint_quad(fill(Bounds::new(point(x0, y0 + from), size(px(1.), h - from * 2. + px(1.))), color));
        window.paint_quad(fill(Bounds::new(point(x0 + from, y0), size(w - from * 2. + px(1.), px(1.))), color));
        window.paint_quad(fill(Bounds::new(point(x0 + w, y0 + from), size(px(1.), h - from * 2. + px(1.))), color));
        window.paint_quad(fill(Bounds::new(point(x0 + from, y0 + h), size(w - from * 2. + px(1.), px(1.))), color));

        // Arcs of the circle inscribed in a square of `Island.arc` at each corner of the component's
        // inner rectangle (which spans to `w` and `h`, one past the island area's last pixel).
        let r = self.radius;
        let half = px(0.5);
        let corners = [
            (point(x0 + r + half, y0 + r + half), Quarter::TopLeft),
            (point(x0 + w - r + half, y0 + r + half), Quarter::TopRight),
            (point(x0 + w - r + half, y0 + h - r + half), Quarter::BottomRight),
            (point(x0 + r + half, y0 + h - r + half), Quarter::BottomLeft),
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

#[derive(Clone, Copy)]
enum Quarter {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

impl Quarter {
    /// Adds this quarter of the circle around `c` as a cubic Bézier (the standard 0.5523 approximation).
    fn add_to(self, path: &mut PathBuilder, c: gpui::Point<Pixels>, r: Pixels) {
        const K: f32 = 0.552_284_8;
        let k = r * K;
        let (start, a, b, end) = match self {
            Quarter::TopLeft => (point(c.x, c.y - r), point(c.x - k, c.y - r), point(c.x - r, c.y - k), point(c.x - r, c.y)),
            Quarter::TopRight => (point(c.x + r, c.y), point(c.x + r, c.y - k), point(c.x + k, c.y - r), point(c.x, c.y - r)),
            Quarter::BottomRight => (point(c.x, c.y + r), point(c.x + k, c.y + r), point(c.x + r, c.y + k), point(c.x + r, c.y)),
            Quarter::BottomLeft => (point(c.x - r, c.y), point(c.x - r, c.y + k), point(c.x - k, c.y + r), point(c.x, c.y + r)),
        };
        path.move_to(start);
        path.cubic_bezier_to(end, a, b);
    }
}
