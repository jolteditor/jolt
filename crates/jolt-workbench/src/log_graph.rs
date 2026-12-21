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

use std::cmp::Ordering;
use std::collections::HashMap;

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
    /// An edge through hidden commits (`GraphEdgeType.DOTTED`), painted dashed.
    pub dotted: bool,
    /// The rows of the edge's upper and lower nodes (`NormalEdge`).
    pub nodes: (usize, usize),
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
pub fn recommended_width(rows: &[Row]) -> usize {
    match rows.len() {
        0 => return 0,
        1 => return 1,
        _ => {}
    }
    let n = rows.len().min(SAMPLE_SIZE);
    let (mut sum, mut sum_squares) = (0f64, 0f64);
    for (i, row) in rows.iter().take(n).enumerate() {
        // The edges crossing above and below the row, each pair of nodes once (a `NormalEdge`
        // set: a dotted edge beside a shown one between the same nodes counts once).
        let crossing = |down: bool| {
            row.edges.iter().filter(|edge| edge.down == down).map(|edge| edge.nodes).collect::<std::collections::HashSet<_>>().len()
        };
        let (above, below) = (crossing(false), crossing(true));
        let width = above.max(below) as f64;
        let weight = 2. / (n as f64 * (K + 1.)) * (1. + (K - 1.) * i as f64 / (n as f64 - 1.));
        sum += width * weight;
        sum_squares += width * width * weight;
    }
    let deviation = (sum_squares - sum * sum).sqrt();
    let width = (sum + deviation + 0.5).floor();
    if width.is_nan() { 0 } else { width as usize }
}

/// An element of a row: a node, or an edge between two rows (up above down), dotted or not
/// (`GraphEdge`, whose type is part of its identity).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Element {
    Node(usize),
    Edge(usize, usize, bool),
}

/// Lays out the graph of `parents` (the rows of each row's parents, rows newest first) from
/// `heads`, ordered by importance, and gives each element's color id from `head_ref`, the name
/// of the first reference of a head row.
#[cfg(test)]
pub fn layout(parents: &[Vec<usize>], heads: &[usize], head_ref: impl Fn(usize) -> Option<String>) -> Vec<Row> {
    let (layout, colors) = layout_indexes(parents, heads, head_ref);
    let edges: Vec<Vec<(usize, bool)>> = parents.iter().map(|row| row.iter().map(|&parent| (parent, false)).collect()).collect();
    rows(&edges, &layout, &colors)
}

/// `DottedFilterEdgesGenerator.update` over the whole graph of `parents` with the nodes `visible`
/// shows: a walk down, then one up, through the rows, each hidden node keeping the nearest shown
/// node above it (then below it), and a shown node that reaches through hidden ones another than
/// its own neighbours lead to taking a dotted edge to it. The edges as (upper, lower) nodes.
pub fn dotted_edges(parents: &[Vec<usize>], visible: &[bool]) -> Vec<(usize, usize)> {
    let count = parents.len();
    let mut children = vec![Vec::new(); count];
    for (row, row_parents) in parents.iter().enumerate() {
        for &parent in row_parents {
            children[parent].push(row);
        }
    }
    let mut edges: Vec<(usize, usize)> = Vec::new();
    let mut add = |a: usize, b: i64| {
        let b = b as usize;
        let edge = (a.min(b), a.max(b));
        if !edges.contains(&edge) {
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
            for &up in &children[current] {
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
            for &up in &children[current] {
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
            for &down in &parents[current] {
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
            for &down in &parents[current] {
                nearly_down = nearly_down.min(if visible[down] { down as i64 } else { numbers[down] });
            }
            numbers[current] = nearly_down;
        }
    }
    edges
}

/// Each node's layout index (`GraphLayoutImpl`) and color id (`GraphColorGetterByHead`) in the
/// graph of `parents`, laid out from `heads` as [`layout`] does. A filtered log's rows take
/// those of the whole graph (`PermanentGraphInfo`'s layout).
pub fn layout_indexes(parents: &[Vec<usize>], heads: &[usize], head_ref: impl Fn(usize) -> Option<String>) -> (Vec<i32>, Vec<i32>) {
    let count = parents.len();
    let mut children = vec![Vec::new(); count];
    for (row, row_parents) in parents.iter().enumerate() {
        for &parent in row_parents {
            children[parent].push(row);
        }
    }
    // The heads: the given ones, then the rows without children.
    let mut sorted_heads: Vec<usize> = heads.to_vec();
    for (row, row_children) in children.iter().enumerate() {
        if row_children.is_empty() && !sorted_heads.contains(&row) {
            sorted_heads.push(row);
        }
    }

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
            match parents[node].iter().find(|&&parent| layout[parent] == 0) {
                Some(&parent) => stack.push(parent),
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
        let head = important_heads.iter().rev().find(|&&head| layout[head] <= index).copied().unwrap_or(node);
        if layout[head] == index { head_colors.get(&head).copied().unwrap_or(DEFAULT_COLOR) } else { index }
    };
    let colors = (0..count).map(node_color).collect();
    (layout, colors)
}

/// The rows of a graph of `parents` (each row's parents, with whether the edge is dotted) whose
/// nodes have the layout indexes `layout` and the color ids `colors` (`PrintElementGeneratorImpl`
/// with `GraphElementComparatorByLayoutIndex` and `PrintElementPresentationManagerImpl`): those of
/// its own layout, or of the whole graph's for a filtered log.
pub fn rows(parents: &[Vec<(usize, bool)>], layout: &[i32], colors: &[i32]) -> Vec<Row> {
    let count = parents.len();
    // Each node's adjacent edges as `CollapsedGraph.getAdjacentEdges` lists them: the whole
    // graph's (up, then down), then the dotted ones it added.
    let mut adjacent: Vec<Vec<(usize, usize, bool)>> = vec![Vec::new(); count];
    for (up, row_parents) in parents.iter().enumerate() {
        for &(down, dotted) in row_parents {
            adjacent[down].push((up, down, dotted));
        }
    }
    for (up, row_parents) in parents.iter().enumerate() {
        adjacent[up].extend(row_parents.iter().map(|&(down, dotted)| (up, down, dotted)));
    }
    for edges in &mut adjacent {
        edges.sort_by_key(|&(_, _, dotted)| dotted);
    }
    let node_color = |node: usize| colors[node];
    let edge_color = |up: usize, down: usize| if layout[up] >= layout[down] { node_color(up) } else { node_color(down) };

    // The elements of each row in layout order (`getSortedVisibleElementsInRow`): the node, then
    // the edges passing through, sorted as `Collections.sort` sorts them.
    let compare = |a: &Element, b: &Element| compare_elements(a, b, layout);
    let mut elements: Vec<Vec<Element>> = (0..count).map(|row| vec![Element::Node(row)]).collect();
    let mut passing: Vec<(usize, usize, bool)> = parents
        .iter()
        .enumerate()
        .flat_map(|(up, row_parents)| row_parents.iter().map(move |&(down, dotted)| (up, down, dotted)))
        .collect();
    // `EdgesInRowGenerator`'s set, iterated in hash order: a shown edge before a dotted one
    // between the same nodes, as the reference ordered them (`GraphEdge.hashCode` takes the
    // type's identity hash, so IntelliJ's order between those two changes from run to run).
    passing.sort();
    for (up, down, dotted) in passing {
        for row_elements in &mut elements[up + 1..down] {
            row_elements.push(Element::Edge(up, down, dotted));
        }
    }
    for row_elements in &mut elements {
        java_sort(row_elements, compare);
    }
    let position = |row: usize, element: Element| elements[row].iter().position(|e| *e == element);
    // Where an edge is in a row next to its end (`createEndPositionFunction`): the edge passing
    // through, or the node at its end.
    let end_position = |row: usize, (up, down, dotted): (usize, usize, bool)| {
        position(row, Element::Edge(up, down, dotted))
            .or_else(|| (up == row || down == row).then(|| position(row, Element::Node(row))).flatten())
    };

    (0..count)
        .map(|row| {
            // `getPrintElements`: each element in its order, a node with the halves of its
            // adjacent edges, an edge with its halves down then up.
            let mut edges = Vec::new();
            let mut node = 0;
            for (index, element) in elements[row].iter().enumerate() {
                let mut halves = |edge: (usize, usize, bool)| {
                    let (up, down, dotted) = edge;
                    let color = edge_color(up, down);
                    let nodes = (up, down);
                    if row + 1 < count
                        && let Some(to) = end_position(row + 1, edge)
                    {
                        edges.push(EdgeHalf { from: index, to, down: true, color, dotted, nodes });
                    }
                    if row > 0
                        && let Some(to) = end_position(row - 1, edge)
                    {
                        edges.push(EdgeHalf { from: index, to, down: false, color, dotted, nodes });
                    }
                };
                match *element {
                    Element::Node(_) => {
                        node = index;
                        for &edge in &adjacent[row] {
                            halves(edge);
                        }
                    }
                    Element::Edge(up, down, dotted) => halves((up, down, dotted)),
                }
            }
            Row { node, node_color: node_color(row), edges }
        })
        .collect()
}

/// `Arrays.sort` with a comparator (`TimSort`) on fewer than `MIN_MERGE` elements: the run at
/// the start made ascending, then a binary insertion sort of the rest. The comparator can be
/// inconsistent (two edges between the same nodes each sort before the other), so the order
/// follows Java's steps. Longer rows sort stably, as `TimSort` sorts consistent elements.
fn java_sort<T: Copy>(a: &mut [T], compare: impl Fn(&T, &T) -> Ordering) {
    /// `TimSort.MIN_MERGE`.
    const MIN_MERGE: usize = 32;
    let n = a.len();
    if n < 2 {
        return;
    }
    if n >= MIN_MERGE {
        a.sort_by(compare);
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
    /// An edge between two rows, upper first, and whether it is dotted.
    Edge(usize, usize, bool),
}

/// The shown graph as `LiteLinearGraph` walks it: each row's rows above and below, an edge each,
/// dotted ones too.
pub struct LiteGraph {
    up: Vec<Vec<usize>>,
    down: Vec<Vec<usize>>,
}

/// `LinearFragmentGenerator.SHORT_FRAGMENT_MAX_SIZE` and `MAX_SEARCH_SIZE`.
const SHORT_FRAGMENT_MAX_SIZE: usize = 10;
const MAX_SEARCH_SIZE: usize = 10;
/// `getPartLongFragment`'s bound: how far a hover's fragment reaches.
const PART_LONG_FRAGMENT_BOUND: usize = 500;

impl LiteGraph {
    pub fn new(parents: &[Vec<(usize, bool)>]) -> Self {
        let mut up = vec![Vec::new(); parents.len()];
        let mut down = vec![Vec::new(); parents.len()];
        for (row, row_parents) in parents.iter().enumerate() {
            for &(parent, _) in row_parents {
                if parent < parents.len() {
                    down[row].push(parent);
                    up[parent].push(row);
                }
            }
        }
        Self { up, down }
    }

    fn nodes(&self, node: usize, is_up: bool) -> &[usize] {
        if is_up { &self.up[node] } else { &self.down[node] }
    }

    /// `getFragment`: from `start`, the nodes its next ones lead to, one at a time once all its
    /// previous ones are in, until a single node closes the fragment (at most
    /// `SHORT_FRAGMENT_MAX_SIZE` in it); `pinned` nodes can't be in its middle.
    fn fragment(&self, start: usize, is_down: bool, pinned: &std::collections::HashSet<usize>) -> Option<(usize, usize)> {
        let (next, previous) = (!is_down, is_down);
        let mut black: std::collections::HashSet<usize> = std::collections::HashSet::from([start]);
        let mut gray: Vec<usize> = Vec::new();
        for &node in self.nodes(start, next) {
            if !gray.contains(&node) {
                gray.push(node);
            }
        }
        let mut end = None;
        while black.len() < SHORT_FRAGMENT_MAX_SIZE {
            let next_black = gray.iter().copied().find(|&node| self.nodes(node, previous).iter().all(|prev| black.contains(prev)))?;
            if gray.len() == 1 {
                end = Some(next_black);
                break;
            }
            let next_gray = self.nodes(next_black, next);
            if next_gray.is_empty() || pinned.contains(&next_black) {
                return None;
            }
            black.insert(next_black);
            gray.retain(|&node| node != next_black);
            for &node in next_gray {
                if !gray.contains(&node) {
                    gray.push(node);
                }
            }
        }
        let end = end?;
        Some(if is_down { (start, end) } else { (end, start) })
    }

    fn down_fragment(&self, node: usize, pinned: &std::collections::HashSet<usize>) -> Option<(usize, usize)> {
        self.fragment(node, true, pinned)
    }

    fn up_fragment(&self, node: usize, pinned: &std::collections::HashSet<usize>) -> Option<(usize, usize)> {
        self.fragment(node, false, pinned)
    }

    /// `getRelativeFragment`: the fragment down from the element's upper node, or from the nodes
    /// above it one at a time, that reaches its lower node.
    fn relative_fragment(&self, element: GraphElement, pinned: &std::collections::HashSet<usize>) -> Option<(usize, usize)> {
        let (mut up, down) = match element {
            GraphElement::Node(node) => (node, node),
            GraphElement::Edge(up, down, _) => (up, down),
        };
        for _ in 0..MAX_SEARCH_SIZE {
            if let Some(fragment) = self.down_fragment(up, pinned)
                && fragment.1 >= down
            {
                return Some(fragment);
            }
            match self.nodes(up, true) {
                [single] => up = *single,
                _ => break,
            }
        }
        None
    }

    /// `getLongFragment`: the fragment grown down and up by more fragments (no further than
    /// `bound` rows each way), or the fragment itself where it has more than one way down.
    fn long_fragment(
        &self,
        start: Option<(usize, usize)>,
        bound: usize,
        pinned: &std::collections::HashSet<usize>,
    ) -> Option<(usize, usize)> {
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
        } else if self.nodes(start.0, false).len() != 1 {
            Some(start)
        } else {
            None
        }
    }

    /// `getPartLongFragment`: the fragment a hovered element highlights.
    pub fn part_long_fragment(&self, element: GraphElement, pinned: &std::collections::HashSet<usize>) -> Option<(usize, usize)> {
        self.long_fragment(self.relative_fragment(element, pinned), PART_LONG_FRAGMENT_BOUND, pinned)
    }

    /// `getLongFragment(element)`: the fragment a click collapses.
    pub fn long_fragment_of(&self, element: GraphElement, pinned: &std::collections::HashSet<usize>) -> Option<(usize, usize)> {
        self.long_fragment(self.relative_fragment(element, pinned), usize::MAX, pinned)
    }

    /// `FragmentGenerator.getWalkNodes`: the nodes reached from `start` going up or down, the
    /// nearest first (`TreeSetNodeIterator`), not past `stop`.
    fn walk(&self, start: usize, is_up: bool, stop: impl Fn(usize) -> bool) -> std::collections::HashSet<usize> {
        let mut nodes = std::collections::HashSet::new();
        let mut pending = std::collections::BTreeSet::from([start]);
        while let Some(next) = if is_up { pending.pop_last() } else { pending.pop_first() } {
            if !stop(next) {
                nodes.insert(next);
                pending.extend(self.nodes(next, is_up).iter().copied());
            }
        }
        nodes
    }

    /// `getMiddleNodes`: the nodes between `up` and `down` on paths from one to the other, the
    /// ends left out when `strict`.
    pub fn middle_nodes(&self, up: usize, down: usize, strict: bool) -> std::collections::HashSet<usize> {
        let down_walk = self.walk(up, false, |node| node > down);
        let up_walk = self.walk(down, true, |node| node < up);
        let mut middle: std::collections::HashSet<usize> = down_walk.intersection(&up_walk).copied().collect();
        if strict {
            middle.remove(&up);
            middle.remove(&down);
        }
        middle
    }
}

/// `GraphElementComparatorByLayoutIndex`.
fn compare_elements(a: &Element, b: &Element, layout: &[i32]) -> Ordering {
    let edge_node = |(up, down): (usize, usize), node: usize| -> i32 {
        let edge_index = layout[up].max(layout[down]);
        let node_index = layout[node];
        if edge_index != node_index { edge_index - node_index } else { up as i32 - node as i32 }
    };
    let result = match (*a, *b) {
        (Element::Edge(up1, down1, _), Element::Edge(up2, down2, _)) => {
            if up1 == up2 {
                if down1 < down2 { -edge_node((up2, down2), down1) } else { edge_node((up1, down1), down2) }
            } else if up1 < up2 {
                edge_node((up1, down1), up2)
            } else {
                -edge_node((up2, down2), up1)
            }
        }
        (Element::Edge(up, down, _), Element::Node(node)) => edge_node((up, down), node),
        (Element::Node(node), Element::Edge(up, down, _)) => -edge_node((up, down), node),
        (Element::Node(_), Element::Node(_)) => 0,
    };
    result.cmp(&0)
}

/// `DefaultColorGenerator.DEFAULT_COLOR`: a head with no reference, painted black.
pub const DEFAULT_COLOR: i32 = 0;

/// `String.hashCode`.
pub fn java_hash(text: &str) -> i32 {
    text.encode_utf16().fold(0i32, |hash, unit| hash.wrapping_mul(31).wrapping_add(unit as i32))
}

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
    fn linear_fragments_stop_at_pinned_and_forks() {
        // 0 - 1 - 2 - 3 - 4 - 5, then 5 forks to 6 and 7, which join at 8; 0 pinned (a head).
        let parents: Vec<Vec<(usize, bool)>> = vec![
            vec![(1, false)],
            vec![(2, false)],
            vec![(3, false)],
            vec![(4, false)],
            vec![(5, false)],
            vec![(6, false), (7, false)],
            vec![(8, false)],
            vec![(8, false)],
            vec![],
        ];
        let graph = LiteGraph::new(&parents);
        let pinned = std::collections::HashSet::from([0]);
        // An edge in the linear run highlights the run down through the fork's diamond.
        assert_eq!(graph.part_long_fragment(GraphElement::Edge(2, 3, false), &pinned), Some((0, 8)));
        assert_eq!(graph.middle_nodes(0, 8, true), (1..8).collect());
        assert_eq!(graph.middle_nodes(5, 8, false), std::collections::HashSet::from([5, 6, 7, 8]));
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
        assert_eq!(dotted_edges(&parents, &[true, false, false, true]), vec![(0, 3)]);
        // Nothing hidden: none.
        assert!(dotted_edges(&parents, &[true; 4]).is_empty());
        // A shown neighbour leads there too (0 - 1 - 2 with 0 - 2, 1 hidden): the walk compares
        // numbers, not nodes, so it adds the dotted edge beside the shown one.
        let parents = vec![vec![1, 2], vec![2], vec![]];
        assert_eq!(dotted_edges(&parents, &[true, false, true]), vec![(0, 2)]);
    }
}
