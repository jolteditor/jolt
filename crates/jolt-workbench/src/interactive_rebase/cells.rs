// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/rebase/interactive/dialog/GitRebaseCommitsTableView.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ui/CommitIconTableCellRenderer.kt

//! How the list of a rebase draws its commits: a graph's nodes on one line, with branches to those that go into another one.

use gpui::{AnyElement, App, Bounds, Hsla, IntoElement as _, ParentElement as _, Pixels, Point, Styled as _, Window, canvas, div, px};
use jolt_git::RebaseAction;
use jolt_ui::ActiveTheme as _;
use jolt_ui::colored_text::{ColoredCell, Fragment, IPAD_LEFT, TEXT_BORDER};
use jolt_ui::java2d::{Cap, Join, Paint, Segment, Stroke, StrokeControl, ellipse, paint_path};
use jolt_ui::tree::CellPainter;

use crate::rebase_todo::TodoModel;

/// `GRAPH_LINE_WIDTH`, `GRAPH_NODE_WIDTH` and `DEFAULT_CELL_HEIGHT` (`PaintParameters.ROW_HEIGHT`).
const LINE_WIDTH: f32 = 1.5;
const NODE_WIDTH: f32 = 8.;
pub(super) const CELL_HEIGHT: f32 = 22.;
/// The first column's width: two nodes and `UIUtil.DEFAULT_HGAP`.
pub(super) const ICON_COLUMN: f32 = 2. * NODE_WIDTH + 10.;
/// `nodeCenterX`, `nodeCenterY`.
const NODE_X: f32 = NODE_WIDTH;
const NODE_Y: f32 = CELL_HEIGHT / 2.;
/// `SubjectRenderer.GRAPH_WIDTH` and `CONNECTION_CENTER_X`, and the arrow's height and half its width.
const BRANCH_WIDTH: f32 = 20.;
const BRANCH_X: f32 = BRANCH_WIDTH / 4.;
const ARROW: f32 = 4.;
const PAUSE_ICON: &str = "expui/run/pause.svg";
const ICON_SIZE: f32 = 16.;

/// `NodeType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Node {
    None,
    Simple,
    Double,
    Edit,
}

impl Node {
    fn of(model: &TodoModel, row: usize) -> Self {
        match model.elements()[row].action {
            RebaseAction::Edit => Self::Edit,
            RebaseAction::Fixup | RebaseAction::Drop | RebaseAction::UpdateRef => Self::None,
            _ if model.is_root(row) => Self::Double,
            _ => Self::Simple,
        }
    }
}

fn graph_color(cx: &App) -> Hsla {
    let default = if cx.theme().is_dark() { 0x87929A } else { 0xAEB9C0 };
    cx.theme().color_or("VersionControl.GitCommits.graphColor", default)
}

/// What paints shapes in a cell: `shapes` in its coordinates.
fn painted(shapes: Vec<(Vec<Segment>, Paint)>) -> impl gpui::IntoElement {
    let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
        for (segments, paint) in &shapes {
            let moved: Vec<Segment> = segments.iter().map(|segment| at(*segment, bounds.origin)).collect();
            paint_path(&moved, *paint, bounds, window, cx);
        }
    };
    canvas(|_, _, _| {}, paint).absolute().inset_0()
}

fn at(segment: Segment, origin: Point<Pixels>) -> Segment {
    let (x, y) = (f32::from(origin.x), f32::from(origin.y));
    match segment {
        Segment::Move(a, b) => Segment::Move(a + x, b + y),
        Segment::Line(a, b) => Segment::Line(a + x, b + y),
        Segment::Cubic([a, b, c, d, e, f]) => Segment::Cubic([a + x, b + y, c + x, d + y, e + x, f + y]),
        Segment::Close => Segment::Close,
    }
}

/// `drawLine` with the graph's stroke.
fn line(from: (f32, f32), to: (f32, f32), color: Hsla) -> (Vec<Segment>, Paint) {
    let stroke = Stroke { cap: Cap::Round, join: Join::Bevel, ..Stroke::new(color, LINE_WIDTH) };
    let segments = vec![Segment::Move(from.0, from.1), Segment::Line(to.0, to.1)];
    (segments, Paint { fill: None, stroke: Some(stroke), normalize: StrokeControl::Normalize })
}

fn filled(segments: Vec<Segment>, color: Hsla) -> (Vec<Segment>, Paint) {
    (segments, Paint { fill: Some(color), stroke: None, normalize: StrokeControl::Pure })
}

/// `drawCircle`, a circle whose center is half a pixel on.
fn circle(x: f32, radius: f32, color: Hsla) -> (Vec<Segment>, Paint) {
    filled(ellipse(x - radius + 0.5, NODE_Y - radius + 0.5, 2. * radius, 2. * radius), color)
}

/// A row's node and the line through it (`GitRebaseCommitIconTableCellRenderer`), over `background`.
pub(super) fn icon_cell(model: &TodoModel, row: usize, height: f32, background: Hsla) -> CellPainter {
    let (node, is_last) = (Node::of(model, row), row + 1 == model.elements().len());
    std::rc::Rc::new(move |_, cx| -> AnyElement {
        if node == Node::Edit {
            let place = |center: f32| px(center - ICON_SIZE / 2.);
            let icon = div().absolute().left(place(NODE_X)).top(place(NODE_Y)).child(jolt_ui::icon(PAUSE_ICON));
            return div().relative().size_full().child(icon).into_any_element();
        }
        let (color, radius) = (graph_color(cx), NODE_WIDTH / 2.);
        let mut shapes = match node {
            Node::Simple => vec![circle(NODE_X, radius, color)],
            Node::Double => {
                vec![circle(NODE_X + radius, radius, color), circle(NODE_X, radius + 1., background), circle(NODE_X, radius, color)]
            }
            Node::None | Node::Edit => Vec::new(),
        };
        shapes.push(line((NODE_X, NODE_Y), (NODE_X, 0.), color));
        if !is_last {
            shapes.push(line((NODE_X, NODE_Y), (NODE_X, height), color));
        }
        div().relative().size_full().child(painted(shapes)).into_any_element()
    })
}

/// The line that leads a commit to the one it goes into (`paintFixupGraph`).
fn branch(is_first: bool, is_last: bool, height: f32, color: Hsla) -> Vec<(Vec<Segment>, Paint)> {
    let middle = (height / 2.).floor();
    let up = if is_first { ARROW } else { 0. };
    let mut shapes =
        vec![line((BRANCH_X, middle), (BRANCH_WIDTH - BRANCH_WIDTH / 5., middle), color), line((BRANCH_X, middle), (BRANCH_X, up), color)];
    if is_first {
        let arrow = [(BRANCH_X, 0.), (BRANCH_X - ARROW, ARROW), (BRANCH_X + ARROW, ARROW)];
        let mut path = vec![Segment::Move(arrow[0].0, arrow[0].1)];
        path.extend(arrow[1..].iter().map(|(x, y)| Segment::Line(*x, *y)));
        path.push(Segment::Close);
        shapes.push(filled(path, color));
    }
    if !is_last {
        shapes.push(line((BRANCH_X, middle), (BRANCH_X, height), color));
    }
    shapes
}

/// What a row says: a commit's subject, or what becomes of a branch.
pub(super) fn subject(model: &TodoModel, row: usize) -> String {
    match model.message(row) {
        // `IndexedDetails.getSubject`.
        Some(message) => message.lines().next().unwrap_or_default().to_owned(),
        None => format!("{} {}", RebaseAction::UpdateRef.command(), model.elements()[row].entry.commit),
    }
}

/// A row's text (`SubjectRenderer`).
pub(super) fn subject_text(model: &TodoModel, row: usize, height: f32, foreground: Hsla, cx: &App) -> ColoredCell {
    let text = Fragment::new(subject(model, row), foreground);
    let text = match model.elements()[row].action {
        RebaseAction::Drop => text.strikeout(true),
        RebaseAction::Reword(_) => Fragment { color: jolt_ui::color_util::blue(cx.theme()), ..text },
        _ => text,
    };
    let cell = ColoredCell::new(height);
    // `appendTextPadding`: an empty text as wide as the branch, from the component's left.
    let cell = if model.is_part(row) { cell.ipad(BRANCH_WIDTH - TEXT_BORDER, IPAD_LEFT) } else { cell };
    cell.append(text)
}

/// The same with the branch of a commit that goes into another one.
pub(super) fn subject_cell(model: &TodoModel, row: usize, height: f32, text: ColoredCell) -> CellPainter {
    let part = model.is_part(row).then(|| (model.is_root(row - 1), !model.is_part(row + 1)));
    std::rc::Rc::new(move |_, cx| {
        let shapes = part.map(|(is_first, is_last)| branch(is_first, is_last, height, graph_color(cx)));
        div().relative().size_full().child(text.clone()).children(shapes.map(painted)).into_any_element()
    })
}
