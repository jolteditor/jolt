// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/paint/SimpleGraphCellPainter.kt
// - platform/vcs-log/impl/shared/src/com/intellij/vcs/log/paint/PaintParameters.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/GraphCommitCellRenderer.kt

//! The commit graph's painting (`SimpleGraphCellPainter`): a row's nodes and edges, and what of
//! them is under the mouse.

use gpui::{Bounds, Hsla, Pixels, Window, point, px};

use crate::log_graph::{self, EdgeHalf, EdgeKind, GraphElement, Row as GraphRow};

/// The graph's unaligned lane width and text gap from `PaintParameters`' 22 pixel rows (see [`GraphMetrics`] for the painted
/// sizes).
pub(crate) fn element_width(row_height: f32) -> f64 {
    16. * f64::from(row_height) / 22.
}

fn graph_text_gap(row_height: f32) -> f64 {
    2. * f64::from(row_height) / 22.
}

/// `GraphCommitCellUtil.getGraphWidth`: a row's graph up to its furthest element (an edge's
/// furthest point at the middle of its ends) and one more, at least the graph's recommended width
/// up to `MAX_GRAPH_WIDTH`, then the gap before the text, each truncated.
pub(crate) fn graph_width(row: &GraphRow, recommended: usize, row_height: f32) -> f32 {
    const MAX_GRAPH_WIDTH: usize = 6;
    let furthest = row.edges.iter().map(|edge| (edge.from as f64).max((edge.from + edge.to) as f64 / 2.)).fold(row.node as f64, f64::max);
    let index = (furthest + 1.).max(recommended.min(MAX_GRAPH_WIDTH) as f64);
    ((index * element_width(row_height)) as i32 + graph_text_gap(row_height) as i32) as f32
}

/// `SimpleGraphCellPainter.MyPainter`'s sizes for a row: `PaintParameters`' values for the row
/// height, aligned to whole device pixels (`PaintUtil.alignToInt`, rounding down, odd where the
/// painter asks for it).
pub(crate) struct GraphMetrics {
    row_height: f32,
    element_width: f32,
    element_center: f32,
    row_center: f32,
    line: f32,
    circle_diameter: f32,
    circle_radius: f32,
    /// A highlighted element's line and circle (`selectedLineThickness`, `selectedCircleDiameter`).
    selected_line: f32,
    selected_circle_diameter: f32,
    selected_circle_radius: f32,
    /// `HeadNodePainter`: the outer circle and the rings' width, and the highlighted outer circle.
    head_diameter: f32,
    head_radius: f32,
    head_delta: f32,
    selected_head_diameter: f32,
    selected_head_radius: f32,
}

impl GraphMetrics {
    pub(crate) fn new(scale: f32, row_height: f32) -> Self {
        let align = |value: f32, odd: bool| {
            let mut device = (value * scale).floor();
            if odd && device % 2. == 0. {
                device -= 1.;
            }
            device / scale
        };
        let scaled = |value: f32| value * row_height / 22.;
        let circle_diameter = align(2. * scaled(4.), true);
        let head_diameter = align(2. * scaled(4. + 2.), true);
        let line = align(scaled(1.5), true).max(1. / scale);
        // `SELECT_THICK_LINE`, at least a device pixel wider on each side than the line.
        let selected_line = align(scaled(2.5), true).max(line + 2. / scale);
        let selected_circle_diameter = circle_diameter + selected_line - line;
        let selected_head_diameter = head_diameter + selected_line - line;
        Self {
            row_height,
            element_width: align(scaled(16.), true),
            element_center: align(scaled(16.) / 2., false),
            row_center: align(row_height / 2., true),
            line,
            circle_diameter,
            circle_radius: align(circle_diameter / 2., false),
            selected_line,
            selected_circle_diameter,
            selected_circle_radius: align(selected_circle_diameter / 2., false),
            head_diameter,
            head_radius: align(head_diameter / 2., false),
            head_delta: align(scaled(2.), false),
            selected_head_diameter,
            selected_head_radius: align(selected_head_diameter / 2., false),
        }
    }
}

/// The stretches of a dotted line `length` long that Java2D strokes (`getDashedStroke` with
/// `getDashLength` for an edge `edge_length` long): the dash array of the dash and a space of half
/// the row's height less 2, from half a dash in (the dash phase).
fn dashes(length: f32, edge_length: f32, row_height: f32) -> Vec<(f32, f32)> {
    let space = row_height / 2. - 2.;
    let count = (edge_length / row_height).floor().max(1.);
    let dash = edge_length / count - space;
    let mut stretches = Vec::new();
    let mut start = -dash / 2.;
    while start < length && dash > 0. {
        let (a, b) = (start.max(0.), (start + dash).min(length));
        if b > a {
            stretches.push((a, b));
        }
        start += dash + space;
    }
    stretches
}

/// What of a row's graph a point is on (`PrintElement`): its node, or one of its halves of edges, by its place among them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrintElement {
    Node,
    Half(usize),
}

impl PrintElement {
    /// The element of the graph that it is of (`GraphPrintElement.getGraphElement`), the row's place being `index`.
    pub(crate) fn graph_element(self, row: &GraphRow, index: usize) -> GraphElement {
        match self {
            Self::Node => GraphElement::Node(index),
            Self::Half(half) => GraphElement::Edge(row.edges[half].edge),
        }
    }
}

/// `SimpleGraphCellPainter.getElementUnderCursor`: the row's node when the point is within its
/// circle (`isOverNode`), else the first edge half it is on (`isOverEdge`: the way to the half's
/// ends through the point at most a line's width longer than the half).
pub(crate) fn print_element_at(row: &GraphRow, x: f32, y: f32, m: &GraphMetrics) -> Option<PrintElement> {
    let center = |position: usize| f64::from(m.element_width * position as f32 + m.element_center);
    let (x, y, row_center) = (f64::from(x), f64::from(y), f64::from(m.row_center));
    if (center(row.node) - x).hypot(row_center - y) <= f64::from(m.circle_radius) {
        return Some(PrintElement::Node);
    }
    let half = row.edges.iter().position(|edge| {
        let (x1, y1) = (center(edge.from), row_center);
        let x2 = center(edge.to);
        let y2 = if edge.down { f64::from(m.row_height) + row_center } else { row_center - f64::from(m.row_height) };
        (x1 - x).hypot(y1 - y) + (x2 - x).hypot(y2 - y) < (x1 - x2).hypot(y1 - y2) + f64::from(m.line)
    });
    half.map(PrintElement::Half)
}

/// The ends of an arrow's two strokes, `length` from its tip at `tip`, for a line from `from` (`SimpleGraphCellPainter.rotate`).
fn arrow_ends(from: (f32, f32), tip: (f32, f32), length: f32) -> [(f32, f32); 2] {
    const ARROW_ANGLE_COS2: f64 = 0.7;
    let (x, y) = (f64::from(from.0 - tip.0), f64::from(from.1 - tip.1));
    let scale = f64::from(length) / x.hypot(y);
    let (cos, sin) = (ARROW_ANGLE_COS2.sqrt(), (1. - ARROW_ANGLE_COS2).sqrt());
    [sin, -sin].map(|sin| {
        let (rotated_x, rotated_y) = (x * cos - y * sin, x * sin + y * cos);
        (tip.0 + (rotated_x * scale) as f32, tip.1 + (rotated_y * scale) as f32)
    })
}

/// `SimpleGraphCellPainter.paint`: the row's edge halves, then its node; highlighted ones
/// (`selected`, the node's and each half's) after the rest, first wider in `mark` and then as
/// they are. The HEAD commit's node is `HeadNodePainter`'s circle, ring of the row's background
/// and dot, or one circle highlighted.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_graph_row(
    row: &GraphRow,
    is_head: bool,
    selected: &(bool, Vec<bool>),
    mark: Hsla,
    bounds: Bounds<Pixels>,
    background: Hsla,
    saturation: f32,
    brightness: f32,
    m: &GraphMetrics,
    window: &mut Window,
) {
    let scale = window.scale_factor();
    // Java2D's stroke normalization (Marlin's `NormMode.ON_WITH_AA`, `NearestPixelCenter`): each
    // point of the path, across and down, moves to the center of its device pixel before the
    // path is dashed and stroked.
    let normalize = |c: f32| jolt_ui::java2d::normalize(c * scale) / scale;
    let color = |id: i32| -> Hsla {
        let (r, g, b) = log_graph::color(id, saturation, brightness);
        gpui::rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32).into()
    };
    let left = f32::from(bounds.origin.x);
    let top = f32::from(bounds.origin.y);
    let x = |position: usize| left + m.element_width * position as f32 + m.element_center;
    let center = top + m.row_center;
    let paint_edge = |edge: &EdgeHalf, color: Hsla, highlighted: bool, window: &mut Window| {
        let (x1, y1) = (x(edge.from), center);
        let (x2, y2) = if edge.from == edge.to {
            // `arrowGap`.
            let gap = if edge.terminal { m.circle_radius / 2. + 1. } else { 0. };
            (x1, if edge.down { top + m.row_height - gap } else { top + gap })
        } else {
            // Slanted halves reach the other row's center, clipped by the row.
            (x(edge.to), if edge.down { center + m.row_height } else { center - m.row_height })
        };
        // The arrow is at the edge between the rows.
        let tip = if edge.from == edge.to { (x2, y2) } else { ((x1 + x2) / 2., (y1 + y2) / 2.) };
        const ARROW_LENGTH: f32 = 0.3;
        let ends = edge.arrow.then(|| arrow_ends((x1, y1), tip, ARROW_LENGTH * m.row_height));
        let (x1, y1, x2, y2) = (normalize(x1), normalize(y1), normalize(x2), normalize(y2));
        // `getOrdinaryStroke` and `getDashedStroke` (`selectedStroke`, `getSelectedDashedStroke`
        // highlighted): round caps, bevel joins.
        let width = if highlighted { m.selected_line } else { m.line };
        let mut path = gpui::PathBuilder::stroke(px(width)).with_style(gpui::PathStyle::Stroke(gpui::StrokeOptions {
            line_width: width,
            line_cap: gpui::LineCap::Round,
            line_join: gpui::LineJoin::Bevel,
            ..Default::default()
        }));
        if edge.edge.kind == EdgeKind::Dotted && !edge.arrow {
            // Dashes starting half a dash in, sized by `getDashLength` so that a whole number of
            // them spans the edge (a vertical half counts the row's height).
            let length = (x2 - x1).hypot(y2 - y1);
            for (a, b) in dashes(length, if edge.from == edge.to { m.row_height } else { length }, m.row_height) {
                let at = |t: f32| point(px(x1 + (x2 - x1) * t / length), px(y1 + (y2 - y1) * t / length));
                path.move_to(at(a));
                path.line_to(at(b));
            }
        } else {
            // Each half within its row's clip.
            path.move_to(point(px(x1), px(y1)));
            path.line_to(point(px(x2), px(y2)));
        }
        for (x, y) in ends.into_iter().flatten() {
            path.move_to(point(px(normalize(tip.0)), px(normalize(tip.1))));
            path.line_to(point(px(normalize(x)), px(normalize(y))));
        }
        if let Ok(path) = path.build() {
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| window.paint_path(path, color));
        }
    };
    let (cx, cy) = (x(row.node), center);
    let circle = |x: f32, y: f32, diameter: f32, color: Hsla, window: &mut Window| {
        window.paint_quad(
            gpui::fill(Bounds::new(point(px(x), px(y)), gpui::size(px(diameter), px(diameter))), color).corner_radii(px(diameter / 2.)),
        );
    };
    let paint_node = |color: Hsla, highlighted: bool, window: &mut Window| {
        if is_head && highlighted {
            circle(cx - m.selected_head_radius, cy - m.selected_head_radius, m.selected_head_diameter, color, window);
        } else if is_head {
            let (mut x0, mut y0, mut diameter) = (cx - m.head_radius, cy - m.head_radius, m.head_diameter);
            circle(x0, y0, diameter, color, window);
            for fill in [background, color] {
                diameter -= 2. * m.head_delta;
                x0 += m.head_delta;
                y0 += m.head_delta;
                circle(x0, y0, diameter, fill, window);
            }
        } else if highlighted {
            circle(cx - m.selected_circle_radius, cy - m.selected_circle_radius, m.selected_circle_diameter, color, window);
        } else {
            circle(cx - m.circle_radius, cy - m.circle_radius, m.circle_diameter, color, window);
        }
    };
    let (node_selected, edges_selected) = selected;
    let edge_selected = |index: usize| edges_selected.get(index).copied().unwrap_or(false);
    for (index, edge) in row.edges.iter().enumerate() {
        if !edge_selected(index) {
            paint_edge(edge, color(edge.color), false, window);
        }
    }
    if !node_selected {
        paint_node(color(row.node_color), false, window);
    }
    for highlighted in [true, false] {
        for (index, edge) in row.edges.iter().enumerate() {
            if edge_selected(index) {
                paint_edge(edge, if highlighted { mark } else { color(edge.color) }, highlighted, window);
            }
        }
        if *node_selected {
            paint_node(if highlighted { mark } else { color(row.node_color) }, highlighted, window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_starts_a_whole_pixel_after_the_graph() {
        let width = |node: usize, recommended: usize| graph_width(&GraphRow { node, node_color: 0, edges: Vec::new() }, recommended, 26.);
        assert_eq!([width(0, 0), width(3, 0), width(0, 3), width(0, 9)], [20., 77., 58., 115.]);
        // 5.5 times 16 * 26 / 22 is 104, which single precision falls short of.
        let edge = log_graph::Edge { up: 0, down: 1, kind: EdgeKind::Usual };
        let half = EdgeHalf { from: 4, to: 5, down: true, color: 0, edge, arrow: false, terminal: false };
        assert_eq!(graph_width(&GraphRow { node: 4, node_color: 0, edges: vec![half] }, 0, 26.), 106.);
    }
}
