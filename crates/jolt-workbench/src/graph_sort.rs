// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/sort/bek/BekSorter.java
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/sort/bek/BekBranchCreator.java
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/sort/bek/BekBranch.java
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/sort/bek/BekBranchMerger.java
// - platform/vcs-log/graph/src/com/intellij/vcs/log/graph/impl/facade/sort/bek/BekEdgeRestrictions.java
// - platform/vcs-log/graph/test/com/intellij/vcs/log/graph/linearBek/BekTest.kt

//! The order of the log that shows what a merge brought in right below it (`PermanentGraph.SortType.Bek`), where the usual one
//! mixes all branches by their commits' times.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use crate::log_graph::Edges;

/// The rows of `graph` in that order. `layout` and `heads` are the graph's (`GraphLayoutImpl`), and `times` when each commit was
/// made, in seconds.
pub(crate) fn sorted_rows(graph: &Edges, layout: &[i32], heads: &[usize], times: &[i64]) -> Vec<u32> {
    let (branches, restrictions) = Creator::new(graph, layout).branches(heads);
    let sorted = Merger::new(graph, times, branches, restrictions).merge();
    // `SortChecker`. Never seen to fail; the usual order is a right one.
    sorted.unwrap_or_else(|| (0..graph.len() as u32).collect())
}

/// Commits that have to be below others as those are in branches further left (`BekEdgeRestrictions`): the lower ones of each upper
/// one, and the other way round.
#[derive(Default)]
struct Restrictions {
    of_upper: HashMap<usize, Vec<usize>>,
    of_lower: HashMap<usize, Vec<usize>>,
}

impl Restrictions {
    fn add(&mut self, up: usize, down: usize) {
        let lower = self.of_upper.entry(up).or_default();
        if !lower.contains(&down) {
            lower.push(down);
            self.of_lower.entry(down).or_default().push(up);
        }
    }

    fn holds(&self, up: usize) -> bool {
        self.of_upper.contains_key(&up)
    }

    /// `down` has its place. The commits that nothing else holds.
    fn release(&mut self, down: usize) -> Vec<usize> {
        let mut upper = self.of_lower.remove(&down).unwrap_or_default();
        upper.retain(|up| {
            let Some(lower) = self.of_upper.get_mut(up) else { return false };
            lower.retain(|it| *it != down);
            let is_free = lower.is_empty();
            if is_free {
                self.of_upper.remove(up);
            }
            is_free
        });
        upper
    }
}

/// Divides the graph into branches (`BekBranchCreator`).
struct Creator<'a> {
    graph: &'a Edges,
    layout: &'a [i32],
    done: Vec<bool>,
    restrictions: Restrictions,
}

impl<'a> Creator<'a> {
    fn new(graph: &'a Edges, layout: &'a [i32]) -> Self {
        Self { graph, layout, done: vec![false; graph.len()], restrictions: Restrictions::default() }
    }

    fn branches(mut self, heads: &[usize]) -> (Vec<Vec<usize>>, Restrictions) {
        let mut branches = Vec::new();
        for &head in heads {
            if !self.done[head] {
                branches.push(self.branch(head));
            }
        }
        (branches, self.restrictions)
    }

    /// `createNextBranch`.
    fn branch(&mut self, head: usize) -> Vec<usize> {
        self.done[head] = true;
        let mut nodes = vec![head];
        let mut way = vec![head];
        while let Some(&current) = way.last() {
            match self.next(current, self.layout[head]) {
                Some(next) => {
                    self.done[next] = true;
                    nodes.push(next);
                    way.push(next);
                }
                None => _ = way.pop(),
            }
        }
        nodes
    }

    fn next(&mut self, current: usize, start_layout: i32) -> Option<usize> {
        let (graph, layout) = (self.graph, self.layout);
        let down_nodes: Vec<usize> = graph.nodes(current, false).collect();
        for &down in down_nodes.iter().rev() {
            if self.done[down] {
                if layout[down] < start_layout {
                    self.restrictions.add(current, down);
                }
            } else if layout[current] <= layout[down] {
                let waits_for = |up: usize| !self.done[up] && layout[up] <= layout[down];
                if !graph.nodes(down, true).any(waits_for) {
                    return Some(down);
                }
            }
        }
        None
    }
}

/// Puts the branches together from the bottom up, a part of one after the other, always the one with the oldest commit at its top
/// (`BekBranchMerger`).
struct Merger<'a> {
    graph: &'a Edges,
    times: &'a [i64],
    branches: Vec<Vec<usize>>,
    /// How many commits of each branch have no place yet, its first ones, and where the part of them starts that comes next.
    left: Vec<usize>,
    prepared: Vec<Option<usize>>,
    restrictions: Restrictions,
    branch_of: Vec<usize>,
    /// The branches with such a part, by the time of its first commit.
    queue: BinaryHeap<Reverse<(i64, usize)>>,
}

impl<'a> Merger<'a> {
    fn new(graph: &'a Edges, times: &'a [i64], branches: Vec<Vec<usize>>, restrictions: Restrictions) -> Self {
        let mut branch_of = vec![0; graph.len()];
        for (index, branch) in branches.iter().enumerate() {
            branch.iter().for_each(|node| branch_of[*node] = index);
        }
        let left = branches.iter().map(Vec::len).collect();
        let prepared = vec![None; branches.len()];
        Self { graph, times, branches, left, prepared, restrictions, branch_of, queue: BinaryHeap::new() }
    }

    /// All rows from the top to the bottom, or none if some have no place.
    fn merge(mut self) -> Option<Vec<u32>> {
        (0..self.branches.len()).for_each(|branch| self.prepare(branch));
        // From the bottom to the top.
        let mut rows: Vec<u32> = Vec::with_capacity(self.graph.len());
        while let Some(Reverse((_, branch))) = self.queue.pop() {
            let start = self.prepared[branch].take()?;
            let mut released = Vec::new();
            for &node in self.branches[branch][start..self.left[branch]].iter().rev() {
                rows.push(node as u32);
                released.extend(self.restrictions.release(node));
            }
            self.left[branch] = start;
            for node in released {
                let branch = self.branch_of[node];
                if self.current(branch) == Some(node) {
                    self.prepare(branch);
                }
            }
            self.prepare(branch);
        }
        rows.reverse();
        (rows.len() == self.graph.len()).then_some(rows)
    }

    /// The lowest commit of a branch that has no place yet.
    fn current(&self, branch: usize) -> Option<usize> {
        self.branches[branch][..self.left[branch]].last().copied()
    }

    /// `prepareAndEnqueue`.
    fn prepare(&mut self, branch: usize) {
        if self.prepared[branch].is_some() {
            return;
        }
        if let Some(start) = self.start_of_part(&self.branches[branch][..self.left[branch]]) {
            self.prepared[branch] = Some(start);
            self.queue.push(Reverse((self.times[self.branches[branch][start]], branch)));
        }
    }

    /// Where the part starts that goes up from the last of `nodes` (`updatePrepareForInsertPart`), unless that has to wait.
    fn start_of_part(&self, nodes: &[usize]) -> Option<usize> {
        const MOST_IN_BLOCK: usize = 20;
        const LONG: i64 = 60 * 60 * 24 * 3;
        const SHORT: i64 = 60 * 60 * 4;
        if self.restrictions.holds(*nodes.last()?) {
            return None;
        }
        let mut start = nodes.len() - 1;
        while start > 0 {
            let (up, down) = (nodes[start - 1], nodes[start]);
            if self.restrictions.holds(up) || !self.graph.nodes(up, false).any(|node| node == down) {
                break;
            }
            let is_merge = self.graph.nodes(up, false).nth(1).is_some();
            let between = (self.times[up] - self.times[down]).abs();
            if !is_merge && (between > LONG || start + MOST_IN_BLOCK < nodes.len() && between > SHORT) {
                break;
            }
            start -= 1;
        }
        Some(start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log_graph::{layout_indexes, usual_edges};

    /// The nodes with these parents in their new order, the heads laid out from the first to the last.
    fn sorted(parents: &[Vec<usize>], times: &[i64]) -> Vec<u32> {
        let edges = usual_edges(parents);
        let layout = layout_indexes(&edges, &[], |_| None);
        let rows = sorted_rows(&edges, &layout.indexes, &layout.heads, times);
        // `SortChecker`.
        let mut places = vec![None; parents.len()];
        rows.iter().enumerate().for_each(|(place, row)| places[*row as usize] = Some(place));
        for (row, parents) in parents.iter().enumerate() {
            assert!(parents.iter().all(|parent| places[*parent].unwrap() > places[row].unwrap()), "{row} in {rows:?}");
        }
        rows
    }

    /// `BekTest`.
    #[test]
    fn merged_commits_come_first() {
        let sorted = |parents: &[Vec<usize>]| sorted(parents, &vec![0; parents.len()]);
        // ea68497
        assert_eq!(sorted(&[vec![1, 3], vec![4, 2], vec![4, 3], vec![], vec![]]), [0, 1, 2, 3, 4]);
        assert_eq!(sorted(&[vec![1, 2], vec![3], vec![4], vec![5], vec![5], vec![]]), [0, 2, 4, 1, 3, 5]);
        assert_eq!(sorted(&[vec![2], vec![2], vec![]]), [1, 0, 2]);
        assert_eq!(sorted(&[vec![2, 3], vec![4], vec![4], vec![5], vec![6], vec![6], vec![]]), [1, 0, 3, 5, 2, 4, 6]);
    }

    #[test]
    fn branches_mix_after_a_long_time() {
        // Two branches side by side, each commit two days after its parent.
        const DAY: i64 = 60 * 60 * 24;
        let parents = [vec![2], vec![3], vec![4], vec![4], vec![]];
        assert_eq!(sorted(&parents, &[4, 3, 2, 1, 0].map(|days| days * DAY)), [1, 3, 0, 2, 4]);
        // Then each eight days after it.
        assert_eq!(sorted(&parents, &[16, 14, 8, 6, 0].map(|days| days * DAY)), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn every_edge_leads_down() {
        // Some hundred graphs as they come.
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut random = move |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % below as u64) as usize
        };
        for _ in 0..500 {
            let count = 1 + random(40);
            let mut parents = Vec::new();
            for row in 0..count {
                let below = count - row - 1;
                let mut of_row: Vec<usize> = (0..random(4).min(below)).map(|_| row + 1 + random(below.min(6))).collect();
                let mut seen = std::collections::HashSet::new();
                of_row.retain(|parent| seen.insert(*parent));
                parents.push(of_row);
            }
            let times: Vec<i64> = (0..count).map(|row| ((count - row) * 60 * 60 * random(9).max(1)) as i64).collect();
            assert_eq!(sorted(&parents, &times).len(), count);
        }
    }
}
