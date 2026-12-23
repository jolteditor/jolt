// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/BackgroundOutline.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/HighlighterVisualModel.kt (cornerRadius)

//! The outline of backgrounds of one style, such as a hugging selection: the part of each line is a row, rows
//! that touch merge into one shape, and every corner of a shape is rounded by a quadratic curve
//! with its control point at the corner, cut inside at convex corners and filleted outside at
//! concave ones.

/// A row: a line's selected part, `left..right` by `top..bottom`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

/// `HighlighterVisualModel.cornerRadius`.
pub fn corner_radius(line_height: f32) -> f32 {
    line_height / 6.
}

/// `DeviceGrid`: a coordinate on the nearest device pixel boundary.
pub fn snap(value: f32, scale: f32) -> f32 {
    (value * scale + 0.5).floor() / scale
}

/// `OutlineGrid`: rows on the grid of their own coordinates.
struct Grid {
    xs: Vec<f32>,
    ys: Vec<f32>,
    /// The covered cells, band by band.
    covered: Vec<bool>,
}

/// A side of the union between two corners (`y index * number of xs + x index`), the interior on its right.
type Edge = (usize, usize);

/// Values nearer than this are one.
const EPSILON: f32 = 0.01;
/// `TURN_RANK`: the turns a cycle prefers, by quarters clockwise: to the right, straight on, to the left.
const TURN_RANK: [usize; 4] = [1, 0, 3, 2];

/// `canonicalValues`.
fn canonical(mut values: Vec<f32>) -> Vec<f32> {
    values.sort_by(f32::total_cmp);
    values.dedup_by(|value, last| *value <= *last + EPSILON);
    values
}

impl Grid {
    fn new(rows: &[Row]) -> Self {
        let xs = canonical(rows.iter().flat_map(|row| [row.left, row.right]).collect());
        let ys = canonical(rows.iter().flat_map(|row| [row.top, row.bottom]).collect());
        let cells = xs.len().saturating_sub(1);
        let mut covered = vec![false; cells * ys.len().saturating_sub(1)];
        let index = |values: &[f32], value: f32| values.partition_point(|known| *known < value - EPSILON);
        for row in rows {
            let (left, right) = (index(&xs, row.left), index(&xs, row.right));
            for band in index(&ys, row.top)..index(&ys, row.bottom) {
                covered[band * cells + left..band * cells + right].fill(true);
            }
        }
        Self { xs, ys, covered }
    }

    /// Whether a cell is covered; indexes from 1, so that those around the grid aren't.
    fn is_covered(&self, band: usize, cell: usize) -> bool {
        let cells = self.xs.len() - 1;
        (1..=cells).contains(&cell) && (1..self.ys.len()).contains(&band) && self.covered[(band - 1) * cells + cell - 1]
    }

    /// `buildEdges`: the sides of the covered cells, by their first corners.
    fn edges(&self) -> Vec<Edge> {
        let corner = |x: usize, y: usize| y * self.xs.len() + x;
        let mut edges = Vec::new();
        for y in 0..self.ys.len() {
            for x in 0..self.xs.len() {
                let below_right = self.is_covered(y + 1, x + 1);
                match (below_right, self.is_covered(y, x + 1)) {
                    (true, false) => edges.push((corner(x, y), corner(x + 1, y))),
                    (false, true) => edges.push((corner(x + 1, y), corner(x, y))),
                    _ => {}
                }
                match (below_right, self.is_covered(y + 1, x)) {
                    (true, false) => edges.push((corner(x, y + 1), corner(x, y))),
                    (false, true) => edges.push((corner(x, y), corner(x, y + 1))),
                    _ => {}
                }
            }
        }
        edges.sort_unstable();
        edges
    }

    /// Right, down, left or up, clockwise.
    fn direction(&self, from: usize, to: usize) -> usize {
        let width = self.xs.len();
        if from / width == to / width {
            if to > from { 0 } else { 2 }
        } else if to > from {
            1
        } else {
            3
        }
    }

    /// `traceCycle` from an edge, without the corners on straight lines.
    fn cycle(&self, edges: &[Edge], used: &mut [bool], start: usize) -> Vec<(f32, f32)> {
        let mut corners = Vec::new();
        let mut edge = start;
        loop {
            used[edge] = true;
            let (tail, head) = edges[edge];
            corners.push(tail);
            // `nextEdge`: where two shapes touch at a corner, turning right keeps them apart.
            let first = edges.partition_point(|(tail, _)| *tail < head);
            let following = (first..edges.len()).take_while(|&next| edges[next].0 == head).filter(|&next| next == start || !used[next]);
            let incoming = self.direction(tail, head);
            let next = following.min_by_key(|&next| TURN_RANK[(self.direction(head, edges[next].1) + 4 - incoming) % 4]);
            match next {
                Some(next) if next != start => edge = next,
                _ => break,
            }
        }
        let n = corners.len();
        let turns = |&i: &usize| self.direction(corners[(i + n - 1) % n], corners[i]) != self.direction(corners[i], corners[(i + 1) % n]);
        let width = self.xs.len();
        (0..n).filter(turns).map(|i| (self.xs[corners[i] % width], self.ys[corners[i] / width])).collect()
    }
}

/// The outline of everything the rows cover together (`BackgroundOutline.cycles`): a polygon for each shape, clockwise on
/// screen, and one the other way around for each hole, without corners on straight lines.
pub fn shapes(rows: &[Row]) -> Vec<Vec<(f32, f32)>> {
    let rows: Vec<_> = rows.iter().copied().filter(|row| row.right > row.left && row.bottom > row.top).collect();
    if rows.is_empty() {
        return Vec::new();
    }
    let grid = Grid::new(&rows);
    let edges = grid.edges();
    let mut used = vec![false; edges.len()];
    let mut shapes = Vec::new();
    for start in 0..edges.len() {
        if !used[start] {
            shapes.push(grid.cycle(&edges, &mut used, start));
        }
    }
    shapes
}

/// The corners of `polygon` rounded with `radius`, each limited to half its shorter edge: the
/// path as points for `move_to`, then (`to`, `control`) pairs for straight edges followed by
/// quadratic corners (`BackgroundOutline.CornerPiece`).
pub fn rounded(polygon: &[(f32, f32)], radius: f32) -> Vec<Segment> {
    let n = polygon.len();
    let mut segments = Vec::with_capacity(n * 2 + 1);
    for i in 0..=n {
        let c = polygon[i % n];
        let p = polygon[(i + n - 1) % n];
        let q = polygon[(i + 1) % n];
        let (len_in, len_out) = (distance(p, c), distance(c, q));
        let r = radius.min(len_in / 2.).min(len_out / 2.);
        let into = along(c, p, r);
        let out = along(c, q, r);
        if i == 0 {
            segments.push(Segment::Move(out));
        } else {
            segments.push(Segment::Line(into));
            segments.push(Segment::Quad { to: out, control: c });
        }
    }
    segments
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move((f32, f32)),
    Line((f32, f32)),
    Quad { to: (f32, f32), control: (f32, f32) },
}

fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// The point `length` from `from` toward `to`.
fn along(from: (f32, f32), to: (f32, f32), length: f32) -> (f32, f32) {
    let d = distance(from, to);
    if d == 0. {
        return from;
    }
    (from.0 + (to.0 - from.0) * length / d, from.1 + (to.1 - from.1) * length / d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(top: f32, left: f32, right: f32) -> Row {
        Row { top, bottom: top + 22., left, right }
    }

    #[test]
    fn rows_that_do_not_overlap_are_separate_shapes() {
        // `hello world` from column 4 with its break, an empty line's stub, then `abc`.
        let rows = [row(0., 31., 94.), row(22., 0., 8.), row(44., 0., 23.)];
        let shapes = shapes(&rows);
        assert_eq!(shapes.len(), 2);
        assert_eq!(shapes[0], vec![(31., 0.), (94., 0.), (94., 22.), (31., 22.)]);
        assert_eq!(shapes[1], vec![(0., 22.), (8., 22.), (8., 44.), (23., 44.), (23., 66.), (0., 66.)]);
    }

    #[test]
    fn equal_edges_merge_without_corners() {
        let shapes = shapes(&[row(0., 0., 50.), row(22., 0., 50.)]);
        assert_eq!(shapes, vec![vec![(0., 0.), (50., 0.), (50., 44.), (0., 44.)]]);
    }

    #[test]
    fn rows_of_several_ranges_join() {
        // Two words under one that spans them.
        let joined = shapes(&[row(0., 0., 50.), row(22., 0., 20.), row(22., 30., 50.)]);
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0], vec![(0., 0.), (50., 0.), (50., 44.), (30., 44.), (30., 22.), (20., 22.), (20., 44.), (0., 44.)]);
        // With another below them there is a hole, which runs the other way.
        let holed = shapes(&[row(0., 0., 50.), row(22., 0., 20.), row(22., 30., 50.), row(44., 0., 50.)]);
        assert_eq!(holed.len(), 2);
        assert_eq!(holed[1], vec![(20., 22.), (20., 44.), (30., 44.), (30., 22.)]);
        // Those that touch at a corner stay apart.
        assert_eq!(shapes(&[row(0., 0., 20.), row(22., 20., 40.)]).len(), 2);
    }

    #[test]
    fn corner_radius_is_limited_by_short_edges() {
        let path = rounded(&[(0., 0.), (4., 0.), (4., 22.), (0., 22.)], corner_radius(22.));
        // The 4px edge limits the radius to 2.
        assert_eq!(path[0], Segment::Move((2., 0.)));
    }
}
