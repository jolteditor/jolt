// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/MouseDragHelper.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/DragHelper.java

//! Which tab a dragged one changes places with.

use std::ops::Range;

/// `MouseDragHelper.DRAG_START_DEADZONE`.
pub const START_DISTANCE: f64 = 7.;
/// Registry key `ide.tabbedPane.dragOutMultiplier`: how far a tab goes aside, in parts of its size, before it leaves its row.
pub const OUT_RATIO: f32 = 0.1;

/// A label that a dragged one can meet: where it is on the axis of its row, and the top of that row.
pub struct MetLabel {
    pub tab: usize,
    pub bounds: Range<f32>,
    pub top: f32,
    /// Its buttons, over which it isn't met.
    pub button: Option<Range<f32>>,
}

/// The label of a dragged tab.
pub struct Dragged {
    pub tab: usize,
    /// Where it gets to (`dragRec`).
    pub along: Range<f32>,
    pub top: f32,
    pub height: f32,
    /// The place that it has among the others (`dragOriginalRec`).
    pub place: Range<f32>,
    pub place_top: f32,
}

/// `DragHelper.findMostOverlapping`: the tab to change places with, looked for at both ends of the dragged one, else above and
/// below it.
pub fn most_overlapping(labels: &[MetLabel], dragged: &Dragged) -> Option<usize> {
    let &Dragged { along: Range { start, end }, top, height, ref place, .. } = dragged;
    // `findLabel`: what is on top there, but neither the dragged label, where it was until now, nor a button.
    let label_at = |(at, across): (f32, f32)| {
        let is_there = |label: &&MetLabel| label.bounds.contains(&at) && (label.top..label.top + height).contains(&across);
        let label = labels.iter().find(is_there)?;
        (label.tab != dragged.tab && !label.button.as_ref().is_some_and(|button| button.contains(&at))).then_some(label)
    };
    let overlap = |label: &MetLabel| {
        let along = end.min(label.bounds.end) - start.max(label.bounds.start);
        along.max(0.) * ((top + height).min(label.top + height) - top.max(label.top)).max(0.)
    };
    let most = |points: [(f32, f32); 2], length: &dyn Fn(&MetLabel) -> f32, free: f32| {
        // Not one that is much longer than the way it went.
        let labels = points.into_iter().filter_map(label_at).filter(|label| length(label) <= free + free * 0.3);
        labels.reduce(|most, other| if overlap(other) > overlap(most) { other } else { most }).map(|label| label.tab)
    };
    let free = if start < place.start { place.end - end } else { start - place.start };
    let middle = top + (height / 2.).floor();
    let beside = most([(start, middle), (end, middle)], &|label| label.bounds.end - label.bounds.start, free);
    let center = start + ((end - start) / 2.).floor();
    beside.or_else(|| most([(center, top), (center, top + height)], &|_| height, (top - dragged.place_top).abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tabs 100 long with their buttons at 78, overlapping by 1; the later ones on top. The tab 1 was at `before` until now.
    fn labels(before: f32) -> Vec<MetLabel> {
        let bounds = |tab: usize| if tab == 1 { before..before + 100. } else { tab as f32 * 99. ..tab as f32 * 99. + 100. };
        let button = |tab: usize| bounds(tab).start + 78. ..bounds(tab).start + 94.;
        let label = |tab| MetLabel { tab, bounds: bounds(tab), top: 0., button: Some(button(tab)) };
        (0..4).rev().map(label).collect()
    }

    /// The tab 1 dragged to `start`, and down to `top`.
    fn dragged(start: f32, top: f32) -> Dragged {
        Dragged { tab: 1, along: start..start + 100., top, height: 41., place: 99. ..199., place_top: 0. }
    }

    #[test]
    fn a_tab_takes_the_place_of_one_that_it_covers_most_of() {
        let at = |start: f32| most_overlapping(&labels(start - 1.), &dragged(start, 0.));
        assert_eq!(at(130.), None);
        // 77 to the right are enough for 100.
        assert_eq!(at(99. + 76.), None);
        // Its end is over the other's button then.
        assert_eq!(at(99. + 77.), None);
        assert_eq!(at(99. + 95.), Some(2));
        let back = |start: f32| most_overlapping(&labels(start + 1.), &dragged(start, 0.));
        assert_eq!(back(99. - 76.), None);
        assert_eq!(back(99. - 77.), Some(0));
    }

    #[test]
    fn a_tab_takes_the_place_of_one_in_the_next_row() {
        let mut labels = labels(99.);
        labels.push(MetLabel { tab: 4, bounds: 0. ..200., top: 41., button: None });
        // 32 down are enough for 41.
        assert_eq!(most_overlapping(&labels, &dragged(99., 31.)), None);
        assert_eq!(most_overlapping(&labels, &dragged(99., 32.)), Some(4));
    }
}
