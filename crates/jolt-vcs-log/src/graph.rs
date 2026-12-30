// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/permanent/GraphLayoutBuilder.kt
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/print/GraphElementComparatorByLayoutIndex.java
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/collapsing/DottedFilterEdgesGenerator.kt
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/print/PrintElementGeneratorImpl.kt
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/PrintElementPresentationManagerImpl.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/graph/GraphColorManagerImpl.kt
// - platform/vcs-log/impl/shared/src/com/intellij/vcs/log/graph/DefaultColorGenerator.kt
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/collapsing/LinearFragmentGenerator.java
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/collapsing/FragmentGenerator.java
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/collapsing/TreeSetNodeIterator.java

//! The commit graph of the log: each commit's layout index from walks down from the heads
//! (`GraphLayoutBuilder`), the order of the nodes and edges in each row by those indexes, and
//! their colors by the head of their fragment.

use jolt_util::strings::java_hash;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

/// What a row of the graph paints: its commit's node and the halves of the edges through it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub node: usize,
    pub node_color: i32,
    pub edges: Vec<EdgeHalf>,
}

/// Half an edge: from `from` in this row to `to` in the row above (`down == false`) or below.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeHalf {
    pub from: usize,
    pub to: usize,
    pub down: bool,
    pub color: i32,
    pub edge: Edge,
    /// An arrow at its end, which leads to the commit there (`EdgePrintElement.hasArrow`).
    pub arrow: bool,
    /// The edge doesn't show in the row that the arrow points to (`TerminalEdgePrintElement`).
    pub terminal: bool,
}

/// An edge of the shown graph (`GraphEdge`), from the row `up` to one below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Edge {
    pub up: usize,
    /// The row at its lower end; for one that is [`EdgeKind::NotRead`], which of the upper commit's parents it leads to.
    pub down: usize,
    pub kind: EdgeKind,
}

/// `GraphEdgeType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EdgeKind {
    /// From a commit to its parent.
    Usual,
    /// Through hidden commits, painted dashed (`DOTTED`).
    Dotted,
    /// To a parent that isn't among the commits read (`NOT_LOAD_COMMIT`).
    NotRead,
}

/// The edges of a graph with any number of rows, both ways (`LinearGraph`). For one that is [`EdgeKind::NotRead`], what it leads
/// to is which parent (see [`Edge::down`]).
#[derive(Debug, Default)]
pub struct Edges {
    down: Lists,
    up: Lists,
}

/// What the edges of each row lead to, all in one list with where each row's start.
#[derive(Debug, Default)]
struct Lists {
    starts: Vec<u32>,
    ends: Vec<(u32, EdgeKind)>,
}

impl Lists {
    fn of(&self, row: usize) -> &[(u32, EdgeKind)] {
        &self.ends[self.starts[row] as usize..self.starts[row + 1] as usize]
    }
}

/// By the edges down from each row.
impl<R: IntoIterator<Item = (usize, EdgeKind)>> FromIterator<R> for Edges {
    fn from_iter<I: IntoIterator<Item = R>>(rows: I) -> Self {
        let mut down = Lists { starts: vec![0], ends: Vec::new() };
        for row in rows {
            down.ends.extend(row.into_iter().map(|(end, kind)| (end as u32, kind)));
            down.starts.push(down.ends.len() as u32);
        }
        let count = down.starts.len() - 1;
        // How many lead to each row, then where its own start.
        let mut starts = vec![0; count + 1];
        for &(end, _) in down.ends.iter().filter(|(_, kind)| *kind != EdgeKind::NotRead) {
            starts[end as usize + 1] += 1;
        }
        for row in 0..count {
            starts[row + 1] += starts[row];
        }
        let mut next = starts.clone();
        let mut ends = vec![(0, EdgeKind::Usual); starts[count] as usize];
        for row in 0..count {
            for &(end, kind) in down.of(row).iter().filter(|(_, kind)| *kind != EdgeKind::NotRead) {
                let at = &mut next[end as usize];
                ends[*at as usize] = (row as u32, kind);
                *at += 1;
            }
        }
        Self { down, up: Lists { starts, ends } }
    }
}

impl Edges {
    /// The number of rows.
    pub fn len(&self) -> usize {
        self.down.starts.len().saturating_sub(1)
    }

    /// Those down from a row.
    pub fn down(&self, row: usize) -> impl Iterator<Item = Edge> {
        self.down.of(row).iter().map(move |&(down, kind)| Edge { up: row, down: down as usize, kind })
    }

    /// Those that lead down to a row.
    pub fn up(&self, row: usize) -> impl Iterator<Item = Edge> {
        self.up.of(row).iter().map(move |&(up, kind)| Edge { up: up as usize, down: row, kind })
    }

    /// The rows next to one, above or below it, an edge each, dotted ones too (`LinearGraphUtils.getUpNodes`, `getDownNodes`).
    pub fn nodes(&self, row: usize, is_up: bool) -> impl Iterator<Item = usize> {
        let ends = if is_up { self.up.of(row) } else { self.down.of(row) };
        ends.iter().filter(|(_, kind)| *kind != EdgeKind::NotRead).map(|&(end, _)| end as usize)
    }

    /// Those to the first parents alone, and to the parents that aren't here (`FirstParentController`'s hidden edges).
    pub fn to_first_parents(&self) -> Self {
        let first = |row: usize| {
            let mut has_first = false;
            let is_shown = move |edge: &Edge| edge.kind == EdgeKind::NotRead || !std::mem::replace(&mut has_first, true);
            self.down(row).filter(is_shown).map(|edge| (edge.down, edge.kind))
        };
        (0..self.len()).map(first).collect()
    }

    /// Which rows the edges down lead to from `starts`, themselves included.
    pub fn reached_from(&self, starts: impl IntoIterator<Item = usize>) -> Vec<bool> {
        let mut reached = vec![false; self.len()];
        let mut next: Vec<usize> = starts.into_iter().collect();
        while let Some(row) = next.pop() {
            if !std::mem::replace(&mut reached[row], true) {
                next.extend(self.nodes(row, false));
            }
        }
        reached
    }
}

impl Edge {
    /// `NormalEdge`: whether both its ends are rows.
    fn is_normal(self) -> bool {
        self.kind != EdgeKind::NotRead
    }

    /// How many rows it goes down.
    fn size(self) -> usize {
        self.down - self.up
    }

    /// Whether `row` is one of its ends.
    fn ends_at(self, row: usize) -> bool {
        self.up == row || self.is_normal() && self.down == row
    }
}

/// How much of long edges shows (`PrintElementGeneratorImpl`'s sizes).
#[derive(Clone, Copy)]
struct EdgeLimits {
    /// From how many rows on an edge only shows at its ends.
    long: usize,
    /// So many rows from each end.
    visible_part: usize,
    /// From how many rows on an edge that shows whole has arrows.
    with_arrows: usize,
}

impl EdgeLimits {
    fn new(show_long_edges: bool) -> Self {
        const LONG_EDGE_SIZE: usize = 30;
        const LONG_EDGE_PART_SIZE: usize = 1;
        const VERY_LONG_EDGE_SIZE: usize = 1000;
        const VERY_LONG_EDGE_PART_SIZE: usize = 250;
        if show_long_edges {
            Self { long: VERY_LONG_EDGE_SIZE, visible_part: VERY_LONG_EDGE_PART_SIZE, with_arrows: LONG_EDGE_SIZE }
        } else {
            Self { long: LONG_EDGE_SIZE, visible_part: LONG_EDGE_PART_SIZE, with_arrows: usize::MAX }
        }
    }

    /// `getArrowType`: whether the edge has an arrow in the row, down or up.
    fn arrow(self, edge: Edge, row: usize) -> Option<Direction> {
        if !edge.is_normal() {
            return (row == edge.up + 1).then_some(Direction::Down);
        }
        let (from_up, from_down) = (row - edge.up, edge.down - row);
        let at = |distance: usize| match distance {
            _ if from_up == distance => Some(Direction::Down),
            _ if from_down == distance => Some(Direction::Up),
            _ => None,
        };
        let cut_off = (edge.size() >= self.long).then(|| at(self.visible_part)).flatten();
        cut_off.or_else(|| (edge.size() >= self.with_arrows).then(|| at(1)).flatten())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Up,
    Down,
}

/// `PrintElementGeneratorImpl.SAMPLE_SIZE` and `K`: the rows the recommended width looks at, and
/// how much less the last of them weighs than the first.
const SAMPLE_SIZE: usize = 20000;
const K: f64 = 0.1;

/// `PrintElementGeneratorImpl.calculateRecommendedWidth`: the edges crossing between rows (the
/// more of those above and below each row), averaged over the first `SAMPLE_SIZE` rows with
/// weights falling from the first row to `K` times as much at the last, plus their standard
/// deviation, rounded. A sum that rounding leaves a hair below its square gives no deviation,
/// and the width rounds from NaN to 0, as `Math.round` does.
fn recommended_width(edges: &Edges, limits: EdgeLimits) -> usize {
    match edges.len() {
        0 => return 0,
        1 => return 1,
        _ => {}
    }
    let n = edges.len().min(SAMPLE_SIZE);
    // How many more edges go on below each row than below the one before it, each pair of nodes once (a `NormalEdge` set: a
    // dotted edge beside a shown one between the same nodes counts once). The arrows of edges that don't show in the row would
    // count too, but an edge shows wherever it has one.
    let mut changes = vec![0isize; n + 1];
    let mut show = |rows: std::ops::Range<usize>| {
        changes[rows.start.min(n)] += 1;
        changes[rows.end.min(n)] -= 1;
    };
    let mut seen: Vec<usize> = Vec::new();
    for up in 0..n {
        seen.clear();
        for down in edges.nodes(up, false) {
            if seen.contains(&down) {
                continue;
            }
            seen.push(down);
            if down - up < limits.long {
                show(up..down);
            } else {
                show(up..up + limits.visible_part + 1);
                show(down - limits.visible_part..down);
            }
        }
    }
    let (mut sum, mut sum_squares) = (0f64, 0f64);
    let (mut above, mut below) = (0, 0);
    for (i, change) in changes.iter().take(n).enumerate() {
        below += change;
        let not_read = edges.down(i).filter(|edge| !edge.is_normal()).count();
        let width = above.max(below + not_read as isize) as f64;
        above = below;
        let weight = 2. / (n as f64 * (K + 1.)) * (1. + (K - 1.) * i as f64 / (n as f64 - 1.));
        sum += width * weight;
        sum_squares += width * width * weight;
    }
    let deviation = (sum_squares - sum * sum).sqrt();
    let width = (sum + deviation + 0.5).floor();
    if width.is_nan() { 0 } else { width as usize }
}

/// An element of a row: a node or an edge (whose type is part of its identity).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Element {
    Node(usize),
    Edge(Edge),
}

/// Lays out the graph of `parents` (the rows of each row's parents, rows newest first) from
/// `heads`, ordered by importance, and gives each element's color id from `head_ref`, the name
/// of the first reference of a head row.
#[cfg(test)]
pub fn layout(parents: &[Vec<usize>], heads: &[usize], head_ref: impl Fn(usize) -> Option<String>) -> Vec<Row> {
    let edges = usual_edges(parents);
    let layout = layout_indexes(&edges, heads, head_ref);
    let graph = ShownGraph::new(edges.into(), layout.indexes.into(), layout.colors.into(), false);
    (0..parents.len()).map(|row| Row::clone(&graph.row(row).unwrap())).collect()
}

/// The edges between commits and their parents alone.
#[cfg(test)]
pub fn usual_edges(parents: &[Vec<usize>]) -> Edges {
    parents.iter().map(|row| row.iter().map(|&parent| (parent, EdgeKind::Usual))).collect()
}

/// `DottedFilterEdgesGenerator.update` over the whole `graph` with the nodes `visible`
/// shows: a walk down, then one up, through the rows, each hidden node keeping the nearest shown
/// node above it (then below it), and a shown node that reaches through hidden ones another than
/// its own neighbours lead to taking a dotted edge to it. The edges as (upper, lower) nodes.
pub fn dotted_edges(graph: &Edges, visible: &[bool]) -> Vec<(usize, usize)> {
    let count = graph.len();
    let mut edges: Vec<(usize, usize)> = Vec::new();
    let mut known: HashSet<(usize, usize)> = HashSet::new();
    let mut add = |a: usize, b: i64| {
        let b = b as usize;
        let edge = (a.min(b), a.max(b));
        if known.insert(edge) {
            edges.push(edge);
        }
    };
    // `ShiftNumber`'s numbers, 0 at first.
    let mut numbers = vec![0i64; count];
    // `downWalk`.
    for current in 0..count {
        let mut nearly_up = i64::from(i32::MIN);
        if visible[current] {
            let mut max_adjacent = i64::from(i32::MIN);
            for up in graph.nodes(current, true) {
                if visible[up] {
                    max_adjacent = max_adjacent.max(numbers[up]);
                } else {
                    nearly_up = nearly_up.max(numbers[up]);
                }
            }
            if nearly_up == max_adjacent || nearly_up == i64::from(i32::MIN) {
                numbers[current] = max_adjacent;
            } else {
                add(current, nearly_up);
                numbers[current] = nearly_up;
            }
        } else {
            for up in graph.nodes(current, true) {
                nearly_up = nearly_up.max(if visible[up] { up as i64 } else { numbers[up] });
            }
            numbers[current] = nearly_up;
        }
    }
    // `cleanup`, then `upWalk`.
    numbers.fill(i64::from(i32::MAX));
    for current in (0..count).rev() {
        let mut nearly_down = i64::from(i32::MAX);
        if visible[current] {
            let mut min_adjacent = i64::from(i32::MAX);
            for down in graph.nodes(current, false) {
                if visible[down] {
                    min_adjacent = min_adjacent.min(numbers[down]);
                } else {
                    nearly_down = nearly_down.min(numbers[down]);
                }
            }
            if nearly_down == min_adjacent || nearly_down == i64::from(i32::MAX) {
                numbers[current] = min_adjacent;
            } else {
                add(current, nearly_down);
                numbers[current] = nearly_down;
            }
        } else {
            for down in graph.nodes(current, false) {
                nearly_down = nearly_down.min(if visible[down] { down as i64 } else { numbers[down] });
            }
            numbers[current] = nearly_down;
        }
    }
    edges
}

/// Where the nodes of a graph go (`GraphLayoutImpl`): each one's layout index and color id (`GraphColorGetterByHead`), and the
/// heads that weren't below others before them.
pub struct Layout {
    pub indexes: Vec<i32>,
    pub colors: Vec<i32>,
    pub heads: Vec<usize>,
}

/// That of `graph`, laid out from `heads`, ordered by importance; `head_ref` is the name of the first reference of a head row. A
/// filtered log's rows take those of the whole graph (`PermanentGraphInfo`'s layout).
pub fn layout_indexes(graph: &Edges, heads: &[usize], head_ref: impl Fn(usize) -> Option<String>) -> Layout {
    let count = graph.len();
    // The heads: the given ones, then the rows without children.
    let given: HashSet<usize> = heads.iter().copied().collect();
    let others = (0..count).filter(|row| graph.nodes(*row, true).next().is_none() && !given.contains(row));
    let sorted_heads: Vec<usize> = heads.iter().copied().chain(others).collect();

    // `GraphLayoutBuilder.build`: a walk down from each head not reached yet gives the nodes it
    // reaches first the current index, which grows after each node with nothing new below.
    let mut layout = vec![0i32; count];
    let mut important_heads = Vec::new();
    let mut current = 1;
    for &head in &sorted_heads {
        if layout[head] != 0 {
            continue;
        }
        important_heads.push(head);
        let mut stack = vec![head];
        while let Some(&node) = stack.last() {
            let first_visit = layout[node] == 0;
            if first_visit {
                layout[node] = current;
            }
            match graph.nodes(node, false).find(|&parent| layout[parent] == 0) {
                Some(parent) => stack.push(parent),
                None => {
                    if first_visit {
                        current += 1;
                    }
                    stack.pop();
                }
            }
        }
    }

    // `GraphColorManagerImpl` through `GraphColorGetterByHead`: a node in its head's fragment
    // takes the color of the head's first reference, others their fragment's index.
    let head_colors: HashMap<usize, i32> =
        important_heads.iter().map(|&head| (head, head_ref(head).map_or(DEFAULT_COLOR, |name| java_hash(&name)))).collect();
    let node_color = |node: usize| -> i32 {
        let index = layout[node];
        // Their indexes grow.
        let after = important_heads.partition_point(|&head| layout[head] <= index);
        let head = after.checked_sub(1).map_or(node, |last| important_heads[last]);
        if layout[head] == index { head_colors.get(&head).copied().unwrap_or(DEFAULT_COLOR) } else { index }
    };
    let colors = (0..count).map(node_color).collect();
    Layout { indexes: layout, colors, heads: important_heads }
}

/// The graph that a table shows (`PrintElementGeneratorImpl` with `GraphElementComparatorByLayoutIndex` and
/// `PrintElementPresentationManagerImpl`), its rows made as they are asked for.
pub struct ShownGraph {
    edges: Arc<Edges>,
    /// Each node's layout index and color id: those of its own layout, or of the whole graph's for a filtered log.
    layout: Arc<[i32]>,
    colors: Arc<[i32]>,
    limits: EdgeLimits,
    /// Its recommended width in elements (`VisibleGraph.getRecommendedWidth`).
    pub recommended_width: usize,
    /// Rows made before.
    rows: Mutex<HashMap<usize, Arc<Row>>>,
}

impl Default for ShownGraph {
    fn default() -> Self {
        Self::new(Default::default(), Default::default(), Default::default(), false)
    }
}

impl ShownGraph {
    pub fn new(edges: Arc<Edges>, layout: Arc<[i32]>, colors: Arc<[i32]>, show_long_edges: bool) -> Self {
        let limits = EdgeLimits::new(show_long_edges);
        let recommended_width = recommended_width(&edges, limits);
        Self { edges, layout, colors, limits, recommended_width, rows: Mutex::default() }
    }

    pub fn edges(&self) -> &Edges {
        &self.edges
    }

    /// What a row paints (`getPrintElements`).
    pub fn row(&self, row: usize) -> Option<Arc<Row>> {
        /// How many it keeps.
        const MOST_KEPT: usize = 2000;
        if row >= self.edges.len() {
            return None;
        }
        let mut rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        if rows.len() >= MOST_KEPT {
            rows.clear();
        }
        Some(rows.entry(row).or_insert_with(|| Arc::new(self.make_row(row))).clone())
    }

    /// The same for several rows, none of which it keeps.
    pub fn rows(&self, rows: Range<usize>) -> impl Iterator<Item = Row> {
        let elements = |row: usize| (row < self.edges.len()).then(|| self.elements(row));
        // Each row's are needed for those beside it, too.
        let mut above = rows.start.checked_sub(1).and_then(elements);
        let mut next = elements(rows.start);
        rows.map_while(move |row| {
            let elements_here = next.take()?;
            next = elements(row + 1);
            let made = self.row_of(row, &elements_here, above.as_deref(), next.as_deref());
            above = Some(elements_here);
            Some(made)
        })
    }

    /// The elements of a row in layout order (`getSortedVisibleElementsInRow`): the node, then
    /// the edges passing through that show there, sorted as `Collections.sort` sorts them.
    fn elements(&self, row: usize) -> Vec<Element> {
        let EdgeLimits { long, visible_part, .. } = self.limits;
        let is_long = |edge: &Edge| edge.size() >= long;
        // One that isn't long starts at most so many rows above.
        let above = (row.saturating_sub(long)..row).flat_map(|up| self.edges.down(up)).filter(|edge| edge.is_normal() && edge.down > row);
        let mut passing: Vec<Edge> = above.filter(|edge| !is_long(edge) || row - edge.up <= visible_part).collect();
        let below = (row + 1..=row + visible_part).take_while(|down| *down < self.edges.len()).flat_map(|down| self.edges.up(down));
        passing.extend(below.filter(|edge| edge.up < row && is_long(edge) && row - edge.up > visible_part));
        // `EdgesInRowGenerator`'s set, iterated in hash order: a shown edge before a dotted one
        // between the same nodes, as the reference ordered them (`GraphEdge.hashCode` takes the
        // type's identity hash, so IntelliJ's order between those two changes from run to run).
        passing.sort();
        // Those to commits that weren't read reach into the next row.
        let not_read = row.checked_sub(1).into_iter().flat_map(|up| self.edges.down(up)).filter(|edge| !edge.is_normal());
        let edges = passing.into_iter().chain(not_read).map(Element::Edge);
        let mut elements: Vec<Element> = std::iter::once(Element::Node(row)).chain(edges).collect();
        java_sort(&mut elements, |a, b| compare_elements(a, b, &self.layout));
        elements
    }

    /// `PrintElementPresentationManagerImpl.getColorId`.
    fn edge_color(&self, edge: Edge) -> i32 {
        let of_upper = !edge.is_normal() || self.layout[edge.up] >= self.layout[edge.down];
        self.colors[if of_upper { edge.up } else { edge.down }]
    }

    fn make_row(&self, row: usize) -> Row {
        let above = row.checked_sub(1).map(|above| self.elements(above));
        let below = (row + 1 < self.edges.len()).then(|| self.elements(row + 1));
        self.row_of(row, &self.elements(row), above.as_deref(), below.as_deref())
    }

    /// A row with these elements, between rows with those `above` and `below`.
    fn row_of(&self, row: usize, elements: &[Element], above: Option<&[Element]>, below: Option<&[Element]>) -> Row {
        // The node's edges as `CollapsedGraph.getAdjacentEdges` lists them: the whole
        // graph's (up, then down), then the dotted ones it added.
        let mut adjacent: Vec<Edge> = self.edges.up(row).chain(self.edges.down(row)).collect();
        adjacent.sort_by_key(|edge| edge.kind == EdgeKind::Dotted);
        // Where an edge is in a row next to its end (`createEndPositionFunction`): the edge passing
        // through, or the node at its end.
        let end_position = |elements: Option<&[Element]>, row: usize, edge: Edge| {
            let position = |element: Element| elements?.iter().position(|it| *it == element);
            position(Element::Edge(edge)).or_else(|| edge.ends_at(row).then(|| position(Element::Node(row))).flatten())
        };
        // Each element in its order, a node with the halves of its
        // adjacent edges, an edge with its halves down then up; one that ends here, but for its arrow, has that alone.
        let mut edges = Vec::new();
        let mut node = 0;
        for (index, element) in elements.iter().enumerate() {
            let is_edge = matches!(element, Element::Edge(_));
            let mut halves = |edge: Edge| {
                let arrow = self.limits.arrow(edge, row);
                let mut half = |direction: Direction, to: Option<usize>| {
                    let arrow = arrow == Some(direction);
                    let terminal = to.is_none();
                    if !terminal || is_edge && arrow {
                        let (to, down) = (to.unwrap_or(index), direction == Direction::Down);
                        edges.push(EdgeHalf { from: index, to, down, color: self.edge_color(edge), edge, arrow, terminal });
                    }
                };
                half(Direction::Down, end_position(below, row + 1, edge));
                half(Direction::Up, row.checked_sub(1).and_then(|row| end_position(above, row, edge)));
            };
            match *element {
                Element::Node(_) => {
                    node = index;
                    adjacent.iter().copied().for_each(halves);
                }
                Element::Edge(edge) => halves(edge),
            }
        }
        Row { node, node_color: self.colors[row], edges }
    }
}

/// `Arrays.sort` with a comparator (`TimSort`) on fewer than `MIN_MERGE` elements: the run at
/// the start made ascending, then a binary insertion sort of the rest. The comparator can be
/// inconsistent (two edges between the same nodes each sort before the other), so the order
/// follows Java's steps, and `sort_by` may panic. Longer rows sort stably alike, as `TimSort` sorts consistent elements.
fn java_sort<T: Copy>(a: &mut [T], compare: impl Fn(&T, &T) -> Ordering) {
    let n = a.len();
    if n < 2 {
        return;
    }
    // `countRunAndMakeAscending`.
    let mut run = 2;
    if compare(&a[1], &a[0]) == Ordering::Less {
        while run < n && compare(&a[run], &a[run - 1]) == Ordering::Less {
            run += 1;
        }
        a[..run].reverse();
    } else {
        while run < n && compare(&a[run], &a[run - 1]) != Ordering::Less {
            run += 1;
        }
    }
    // `binarySort`.
    for start in run..n {
        let pivot = a[start];
        let (mut left, mut right) = (0, start);
        while left < right {
            let mid = (left + right) / 2;
            if compare(&pivot, &a[mid]) == Ordering::Less {
                right = mid;
            } else {
                left = mid + 1;
            }
        }
        a[left..=start].rotate_right(1);
    }
}

/// A node or an edge of the shown graph, as the mouse finds it (`GraphElement`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GraphElement {
    Node(usize),
    Edge(Edge),
}

/// `LinearFragmentGenerator.SHORT_FRAGMENT_MAX_SIZE` and `MAX_SEARCH_SIZE`.
const SHORT_FRAGMENT_MAX_SIZE: usize = 10;
const MAX_SEARCH_SIZE: usize = 10;
/// `getPartLongFragment`'s bound: how far a hover's fragment reaches.
const PART_LONG_FRAGMENT_BOUND: usize = 500;

impl Edges {
    /// `getFragment`: from `start`, the nodes its next ones lead to, one at a time once all its
    /// previous ones are in, until a single node closes the fragment (at most
    /// `SHORT_FRAGMENT_MAX_SIZE` in it); `pinned` nodes can't be in its middle.
    fn fragment(&self, start: usize, is_down: bool, pinned: &HashSet<usize>) -> Option<(usize, usize)> {
        let (next, previous) = (!is_down, is_down);
        let mut black: HashSet<usize> = HashSet::from([start]);
        let mut gray: Vec<usize> = Vec::new();
        for node in self.nodes(start, next) {
            if !gray.contains(&node) {
                gray.push(node);
            }
        }
        let mut end = None;
        while black.len() < SHORT_FRAGMENT_MAX_SIZE {
            let next_black = gray.iter().copied().find(|&node| self.nodes(node, previous).all(|prev| black.contains(&prev)))?;
            if gray.len() == 1 {
                end = Some(next_black);
                break;
            }
            let mut next_gray = self.nodes(next_black, next).peekable();
            if next_gray.peek().is_none() || pinned.contains(&next_black) {
                return None;
            }
            black.insert(next_black);
            gray.retain(|&node| node != next_black);
            for node in next_gray {
                if !gray.contains(&node) {
                    gray.push(node);
                }
            }
        }
        let end = end?;
        Some(if is_down { (start, end) } else { (end, start) })
    }

    fn down_fragment(&self, node: usize, pinned: &HashSet<usize>) -> Option<(usize, usize)> {
        self.fragment(node, true, pinned)
    }

    fn up_fragment(&self, node: usize, pinned: &HashSet<usize>) -> Option<(usize, usize)> {
        self.fragment(node, false, pinned)
    }

    /// `getRelativeFragment`: the fragment down from the element's upper node, or from the nodes
    /// above it one at a time, that reaches its lower node.
    fn relative_fragment(&self, element: GraphElement, pinned: &HashSet<usize>) -> Option<(usize, usize)> {
        let (mut up, down) = match element {
            GraphElement::Node(node) => (node, node),
            // `getRelativeFragment` has none for an edge with one end.
            GraphElement::Edge(edge) if !edge.is_normal() => return None,
            GraphElement::Edge(edge) => (edge.up, edge.down),
        };
        for _ in 0..MAX_SEARCH_SIZE {
            if let Some(fragment) = self.down_fragment(up, pinned)
                && fragment.1 >= down
            {
                return Some(fragment);
            }
            let mut above = self.nodes(up, true);
            match (above.next(), above.next()) {
                (Some(single), None) => up = single,
                _ => break,
            }
        }
        None
    }

    /// `getLongFragment`: the fragment grown down and up by more fragments (no further than
    /// `bound` rows each way), or the fragment itself where it has more than one way down.
    fn long_fragment(&self, start: Option<(usize, usize)>, bound: usize, pinned: &HashSet<usize>) -> Option<(usize, usize)> {
        let start = start?;
        let mut max_down = start.1;
        while let Some(fragment) = self.down_fragment(max_down, pinned)
            && !pinned.contains(&max_down)
        {
            max_down = fragment.1;
            if max_down - start.1 > bound {
                break;
            }
        }
        let mut max_up = start.0;
        while let Some(fragment) = self.up_fragment(max_up, pinned)
            && !pinned.contains(&max_up)
        {
            max_up = fragment.0;
            if start.0 - max_up > bound {
                break;
            }
        }
        if max_up != start.0 || max_down != start.1 {
            Some((max_up, max_down))
        } else if self.nodes(start.0, false).count() != 1 {
            Some(start)
        } else {
            None
        }
    }

    /// `getPartLongFragment`: the fragment a hovered element highlights.
    pub fn part_long_fragment(&self, element: GraphElement, pinned: &HashSet<usize>) -> Option<(usize, usize)> {
        self.long_fragment(self.relative_fragment(element, pinned), PART_LONG_FRAGMENT_BOUND, pinned)
    }

    /// `getLongFragment(element)`: the fragment a click collapses.
    pub fn long_fragment_of(&self, element: GraphElement, pinned: &HashSet<usize>) -> Option<(usize, usize)> {
        self.long_fragment(self.relative_fragment(element, pinned), usize::MAX, pinned)
    }

    /// `getLongDownFragment`: the fragment down from a node.
    pub fn long_down_fragment(&self, node: usize, pinned: &HashSet<usize>) -> Option<(usize, usize)> {
        self.long_fragment(self.down_fragment(node, pinned), usize::MAX, pinned)
    }

    /// `FragmentGenerator.getWalkNodes`: the nodes reached from `start` going up or down, the
    /// nearest first (`TreeSetNodeIterator`), not past `stop`.
    fn walk(&self, start: usize, is_up: bool, stop: impl Fn(usize) -> bool) -> HashSet<usize> {
        let mut nodes = HashSet::new();
        let mut pending = std::collections::BTreeSet::from([start]);
        while let Some(next) = if is_up { pending.pop_last() } else { pending.pop_first() } {
            if !stop(next) {
                nodes.insert(next);
                pending.extend(self.nodes(next, is_up));
            }
        }
        nodes
    }

    /// `getMiddleNodes`: the nodes between `up` and `down` on paths from one to the other, the
    /// ends left out when `strict`.
    pub fn middle_nodes(&self, up: usize, down: usize, strict: bool) -> HashSet<usize> {
        let down_walk = self.walk(up, false, |node| node > down);
        let up_walk = self.walk(down, true, |node| node < up);
        let mut middle: HashSet<usize> = down_walk.intersection(&up_walk).copied().collect();
        if strict {
            middle.remove(&up);
            middle.remove(&down);
        }
        middle
    }
}

/// `GraphElementComparatorByLayoutIndex`.
fn compare_elements(a: &Element, b: &Element, layout: &[i32]) -> Ordering {
    let edge_node = |edge: Edge, node: usize| -> i32 {
        let node_index = layout[node];
        if !edge.is_normal() {
            return layout[edge.up] - node_index;
        }
        let edge_index = layout[edge.up].max(layout[edge.down]);
        if edge_index != node_index { edge_index - node_index } else { edge.up as i32 - node as i32 }
    };
    let result = match (*a, *b) {
        (Element::Edge(first), Element::Edge(second)) => {
            if !first.is_normal() {
                -edge_node(second, first.up)
            } else if !second.is_normal() {
                edge_node(first, second.up)
            } else if first.up == second.up {
                if first.down < second.down { -edge_node(second, first.down) } else { edge_node(first, second.down) }
            } else if first.up < second.up {
                edge_node(first, second.up)
            } else {
                -edge_node(second, first.up)
            }
        }
        (Element::Edge(edge), Element::Node(node)) => edge_node(edge, node),
        (Element::Node(node), Element::Edge(edge)) => -edge_node(edge, node),
        (Element::Node(_), Element::Node(_)) => 0,
    };
    result.cmp(&0)
}

/// `DefaultColorGenerator.DEFAULT_COLOR`: a head with no reference, painted black.
pub const DEFAULT_COLOR: i32 = 0;

/// `DefaultColorGenerator.calcColor`: a color from the id's hue at the given saturation and
/// brightness, as RGB.
pub fn color(id: i32, saturation: f32, brightness: f32) -> (u8, u8, u8) {
    if id == DEFAULT_COLOR {
        return (0, 0, 0);
    }
    let range_fix = |n: i32| (n % 100).abs() + 70;
    let r = range_fix(id.wrapping_mul(200).wrapping_add(30));
    let g = range_fix(id.wrapping_mul(130).wrapping_add(50));
    let b = range_fix(id.wrapping_mul(90).wrapping_add(100));
    let hue = rgb_to_hue(r, g, b);
    hsb_to_rgb(hue, saturation, brightness)
}

/// The hue of `Color.RGBtoHSB`.
fn rgb_to_hue(r: i32, g: i32, b: i32) -> f32 {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if max == 0 || max == min {
        return 0.;
    }
    let span = (max - min) as f32;
    let (red, green, blue) = ((max - r) as f32 / span, (max - g) as f32 / span, (max - b) as f32 / span);
    let mut hue = if r == max {
        blue - green
    } else if g == max {
        2.0 + red - blue
    } else {
        4.0 + green - red
    };
    hue /= 6.0;
    if hue < 0. {
        hue += 1.0;
    }
    hue
}

/// `Color.HSBtoRGB`.
fn hsb_to_rgb(hue: f32, saturation: f32, brightness: f32) -> (u8, u8, u8) {
    let channel = |value: f32| (value * 255.0 + 0.5) as u8;
    if saturation == 0. {
        let v = channel(brightness);
        return (v, v, v);
    }
    let h = (hue - hue.floor()) * 6.0;
    let f = h - h.floor();
    let p = brightness * (1.0 - saturation);
    let q = brightness * (1.0 - saturation * f);
    let t = brightness * (1.0 - saturation * (1.0 - f));
    let (r, g, b) = match h as i32 {
        0 => (brightness, t, p),
        1 => (q, brightness, p),
        2 => (p, brightness, t),
        3 => (p, q, brightness),
        4 => (t, p, brightness),
        _ => (brightness, p, q),
    };
    (channel(r), channel(g), channel(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merge_is_next_to_its_parents() {
        let graph = usual_edges(&[vec![2, 1], vec![3], vec![3], Vec::new()]);
        let nodes = |row, is_up| graph.nodes(row, is_up).collect::<Vec<_>>();
        assert_eq!((nodes(0, false), nodes(0, true)), (vec![2, 1], vec![]));
        assert_eq!((nodes(3, true), nodes(3, false)), (vec![1, 2], vec![]));
        assert_eq!(graph.reached_from([1]), [false, true, false, true]);
    }

    #[test]
    fn linear_fragments_stop_at_pinned_and_forks() {
        // 0 - 1 - 2 - 3 - 4 - 5, then 5 forks to 6 and 7, which join at 8; 0 pinned (a head).
        let parents = vec![vec![1], vec![2], vec![3], vec![4], vec![5], vec![6, 7], vec![8], vec![8], vec![]];
        let graph = usual_edges(&parents);
        let pinned = HashSet::from([0]);
        // An edge in the linear run highlights the run down through the fork's diamond.
        let edge = Edge { up: 2, down: 3, kind: EdgeKind::Usual };
        assert_eq!(graph.part_long_fragment(GraphElement::Edge(edge), &pinned), Some((0, 8)));
        assert_eq!(graph.middle_nodes(0, 8, true), (1..8).collect());
        assert_eq!(graph.middle_nodes(5, 8, false), HashSet::from([5, 6, 7, 8]));
    }

    /// The halves of a row's edges but its commit's own: where they are from and to, whether they go down, and what they end in.
    fn halves(rows: &[Row], row: usize) -> Vec<(usize, usize, bool, &'static str)> {
        let end = |half: &EdgeHalf| match (half.arrow, half.terminal) {
            (true, true) => "end",
            (true, false) => "arrow",
            _ => "",
        };
        let passing = rows[row].edges.iter().filter(|half| !half.edge.ends_at(row));
        passing.map(|half| (half.from, half.to, half.down, end(half))).collect()
    }

    fn rows(graph: &ShownGraph) -> Vec<Row> {
        (0..graph.edges.len()).map(|row| Row::clone(&graph.row(row).unwrap())).collect()
    }

    /// A line of commits and a branch from its first to its last, `size` rows below.
    fn long_branch(size: usize) -> Vec<Vec<usize>> {
        let mut parents: Vec<Vec<usize>> = (0..size).map(|row| vec![row + 1]).collect();
        parents[0].push(size);
        parents.push(Vec::new());
        parents
    }

    #[test]
    fn long_edges_show_at_their_ends() {
        let shown = |size: usize, long_edges: bool| {
            let edges = usual_edges(&long_branch(size));
            let Layout { indexes: layout, colors, .. } = layout_indexes(&edges, &[0], |_| None);
            let graph = ShownGraph::new(edges.into(), layout.into(), colors.into(), long_edges);
            (rows(&graph), graph.recommended_width)
        };
        let (rows, width) = shown(29, false);
        assert_eq!(halves(&rows, 1), [(0, 0, true, ""), (0, 0, false, "")]);
        assert_eq!(halves(&rows, 15).len(), 2);
        assert_eq!(width, 2);

        let (rows, _) = shown(30, false);
        assert_eq!(halves(&rows, 1), [(0, 0, true, "end"), (0, 0, false, "")]);
        assert_eq!(halves(&rows, 2), []);
        assert_eq!(halves(&rows, 28), []);
        assert_eq!(halves(&rows, 29), [(0, 0, true, ""), (0, 0, false, "end")]);
        assert_eq!((shown(100, false).1, shown(100, true).1), (1, 2));

        // Long edges shown: whole, with arrows, and those that are far longer in part.
        let (rows, _) = shown(30, true);
        assert_eq!(halves(&rows, 1), [(0, 0, true, "arrow"), (0, 0, false, "")]);
        assert_eq!(halves(&rows, 2), [(0, 0, true, ""), (0, 0, false, "")]);
        assert_eq!(halves(&rows, 29), [(0, 0, true, ""), (0, 0, false, "arrow")]);
        let (rows, _) = shown(1000, true);
        assert_eq!(halves(&rows, 250), [(0, 0, true, "end"), (0, 0, false, "")]);
        assert_eq!(halves(&rows, 251), []);
        assert_eq!(halves(&rows, 750), [(0, 0, true, ""), (0, 0, false, "end")]);
    }

    #[test]
    fn parents_that_were_not_read_have_arrows() {
        // 0 - 1, 1 with a second parent that isn't there, 2 with one alone.
        let edges = vec![vec![(1, EdgeKind::Usual)], vec![(2, EdgeKind::Usual), (1, EdgeKind::NotRead)], vec![(0, EdgeKind::NotRead)]];
        let graph = ShownGraph::new(Arc::new(edges.into_iter().collect()), [1, 1, 1].into(), [7, 8, 9].into(), false);
        let rows = rows(&graph);
        assert_eq!(halves(&rows, 2), [(1, 1, true, "end"), (1, 0, false, "")]);
        assert_eq!(rows[2].edges.iter().find(|half| half.terminal).map(|half| half.color), Some(8));
        assert_eq!(rows[1].edges.iter().filter(|half| half.down).count(), 2);
        // The last row has no room for its arrow.
        assert!(rows[2].edges.iter().all(|half| half.edge.up != 2));
        assert_eq!(graph.recommended_width, 2);
    }

    #[test]
    fn hashes_as_java() {
        assert_eq!(java_hash("main"), 3343801);
        assert_eq!(java_hash(""), 0);
    }

    #[test]
    fn lays_out_a_merged_branch() {
        // 0 tip, 1, 2 merge of 3 and 4, 3 on main, 4 on the branch, 5 base, 6 root.
        let parents = vec![vec![1], vec![2], vec![3, 4], vec![5], vec![5], vec![6], vec![]];
        let rows = layout(&parents, &[0, 4], |row| (row == 0).then(|| "main".to_owned()));
        // Main's commits are in the first column; the branch commit right of main's line.
        assert_eq!(rows[3].node, 0);
        assert_eq!(rows[4].node, 1);
        assert_eq!(rows[0].node_color, java_hash("main"));
        assert_eq!(rows[4].node_color, 2);
        // The merge has an edge down to each parent: straight to main, across to the branch.
        let mut merge_edges: Vec<(usize, usize, bool)> = rows[2].edges.iter().map(|e| (e.from, e.to, e.down)).collect();
        merge_edges.sort_by_key(|e| (e.2, e.1));
        assert_eq!(merge_edges, [(0, 0, false), (0, 0, true), (0, 1, true)]);
    }

    #[test]
    fn colors_as_the_generator() {
        // Fragment 2: rgb(100, 80, 150) at saturation 0.4, brightness 0.65.
        let (r, g, b) = color(2, 0.4, 0.65);
        assert!(r > g && b > r, "{r} {g} {b}");
    }

    #[test]
    fn hidden_commits_join_shown_ones_with_one_dotted_edge() {
        // 0 - 1 - 2 - 3 with 1 and 2 hidden: one dotted edge from 0 to 3.
        let parents = vec![vec![1], vec![2], vec![3], vec![]];
        assert_eq!(dotted_edges(&usual_edges(&parents), &[true, false, false, true]), vec![(0, 3)]);
        // Nothing hidden: none.
        assert!(dotted_edges(&usual_edges(&parents), &[true; 4]).is_empty());
        // A shown neighbour leads there too (0 - 1 - 2 with 0 - 2, 1 hidden): the walk compares
        // numbers, not nodes, so it adds the dotted edge beside the shown one.
        let parents = vec![vec![1, 2], vec![2], vec![]];
        assert_eq!(dotted_edges(&usual_edges(&parents), &[true, false, true]), vec![(0, 2)]);
    }
}
