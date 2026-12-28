// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/CompressibleMultiRowLayout.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/CompressibleTabsRow.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/MultiRowLayout.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/MultiRowPassInfo.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/ScrollableMultiRowLayout.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/ScrollableTabsRow.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/SimpleTabsRow.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/TabsRow.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/WrapMultiRowLayout.kt

//! Where the labels of a group's tabs go when they are squeezed into their row, wrap into several, or have the pinned ones in a
//! row of their own.

use std::ops::Range;

use crate::action_toolbar::BUTTON_WIDTH;

/// `JBTabsImpl.tabHGap`: labels overlap by the border's thickness.
const OVERLAP: f32 = 1.;

/// What is free around the parts of a label (`CompressibleTabsRow.TabInsets`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TabInsets {
    pub corner_to_text: f32,
    pub icon: f32,
    pub actions: f32,
    pub corner_to_actions: f32,
}

impl TabInsets {
    /// `CORNER_TO_TEXT_INSET_MIN`, `CORNER_TO_ACTIONS_INSET_MIN`.
    const LEAST_CORNER: f32 = 4.;

    pub fn sum(self) -> f32 {
        self.corner_to_text + self.icon + self.actions + self.corner_to_actions
    }

    /// `getMiddleTabInsets`.
    fn middle(self) -> Self {
        let corner_to_actions = (self.corner_to_actions * 0.75).round_ties_even().max(Self::LEAST_CORNER);
        Self { corner_to_actions, actions: 0., ..self }
    }

    /// `getMinTabInsets`.
    fn least(self) -> Self {
        Self {
            corner_to_text: (self.corner_to_text * 0.33).round_ties_even().max(Self::LEAST_CORNER),
            icon: (self.icon * 0.5).round_ties_even(),
            actions: 0.,
            corner_to_actions: (self.corner_to_actions * 0.5).round_ties_even().max(Self::LEAST_CORNER),
        }
    }

    /// `calculateDecreasedInsets`: those at the button give way first.
    fn decreased(self, by: f32) -> Self {
        let (middle, least) = (self.middle(), self.least());
        let to_middle = self.sum() - middle.sum();
        let to_least = self.sum() - least.sum();
        if by <= to_middle {
            let lengths = [(self.actions, middle.actions), (self.corner_to_actions, middle.corner_to_actions)];
            let [actions, corner_to_actions] = decrease_proportionally(by, to_middle, lengths);
            Self { actions, corner_to_actions, ..self }
        } else if by <= to_least {
            let lengths = [
                (self.corner_to_text, least.corner_to_text),
                (middle.corner_to_actions, least.corner_to_actions),
                (self.icon, least.icon),
                (middle.actions, least.actions),
            ];
            let [corner_to_text, corner_to_actions, icon, actions] = decrease_proportionally(by - to_middle, to_least - to_middle, lengths);
            Self { corner_to_text, corner_to_actions, icon, actions }
        } else {
            least
        }
    }
}

/// `decreaseProportionally`: each length with its least one.
fn decrease_proportionally<const N: usize>(by: f32, limit: f32, lengths: [(f32, f32); N]) -> [f32; N] {
    let ratio = 1. - by / limit;
    // Kotlin's `toInt` makes 0 of the ratio of nothing.
    let mut result = lengths.map(|(length, least)| ((length * ratio) as i32 as f32).max(least));
    let mut remaining = lengths.iter().map(|(length, _)| length).sum::<f32>() - by - result.iter().sum::<f32>();
    while remaining > 0. {
        for length in &mut result {
            if remaining > 0. {
                remaining -= 1.;
                *length += 1.;
            }
        }
    }
    result
}

/// `decreaseMaxLengths`: the longest give way first, until all fit into `most`.
fn decrease_longest(lengths: &[f32], most: f32) -> Vec<f32> {
    let count = lengths.len();
    let mut order: Vec<_> = (0..count).collect();
    order.sort_by(|&a, &b| lengths[a].total_cmp(&lengths[b]));
    // The length of all if none was longer than the one at the place.
    let (mut before, mut sum, mut first) = (0., 0., count);
    for (place, &index) in order.iter().enumerate() {
        sum += (lengths[index] - before) * (count - place) as f32;
        before = lengths[index];
        if sum >= most {
            first = place;
            break;
        }
    }
    let mut result = lengths.to_vec();
    if first == count {
        return result;
    }
    let shared = most - order[..first].iter().map(|&index| lengths[index]).sum::<f32>();
    let left = (count - first) as f32;
    let average = (shared / left).trunc();
    let mut remaining = shared % left;
    for &index in &order[first..] {
        result[index] = average.max(0.);
        if remaining > 0. {
            result[index] += 1.;
            remaining -= 1.;
        }
    }
    result
}

/// `EditorTabs.createRowLayout`, for tabs above or below the editor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arrangement {
    /// `ScrollableMultiRowLayout`.
    Scrolled,
    /// `CompressibleMultiRowLayout`.
    Squeezed,
    /// `WrapMultiRowLayout`.
    Wrapped,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RowLabel {
    /// The one it prefers.
    pub length: f32,
    pub insets: TabInsets,
    pub pinned: bool,
    /// The label for a dragged tab.
    pub is_target: bool,
}

/// Where a label is: in which row, and from where to where along it.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub row: usize,
    pub along: Range<f32>,
    /// Those of a label in a row that is squeezed.
    pub insets: Option<TabInsets>,
}

/// The rows of a group's tabs.
#[derive(Clone)]
pub struct Rows {
    pub arrangement: Arrangement,
    /// `TabLayout.showPinnedTabsSeparately`.
    pub pinned_apart: bool,
    pub room: f32,
    /// The title before the first row, which moves the others as well (`TabsRow.layoutTitleAndEntryPoint`).
    pub title: f32,
    /// `getActionsInsets` before and after the buttons.
    pub actions: (f32, f32),
    /// Whether the first row ends with the button with the tabs' actions, as an editor's does (`entryPointToolbar`).
    pub has_entry: bool,
    pub labels: Vec<RowLabel>,
}

/// `LayoutPassInfo`.
pub struct RowsLayout {
    pub places: Vec<Place>,
    /// The row of the button that lists the hidden tabs, and where it starts (`moreRect`).
    pub more: Option<(usize, f32)>,
    /// How long the row that scrolls is, and how much of it shows.
    pub required: f32,
    pub extent: f32,
}

struct Row {
    labels: Range<usize>,
    arrangement: Arrangement,
}

impl Rows {
    /// `layoutTitleAndEntryPoint`: the first row has the button with the tabs' actions at its end.
    fn row_room(&self, row: usize) -> f32 {
        if row == 0 && self.has_entry { self.room - BUTTON_WIDTH - self.actions.0 - self.actions.1 } else { self.room }
    }

    /// `splitToPinnedUnpinned`: where the ones that aren't pinned start. A label for a dragged tab right after the pinned ones is
    /// with them.
    fn pinned_end(&self) -> usize {
        let Some(last) = self.labels.iter().rposition(|label| label.pinned) else { return 0 };
        if self.labels.get(last + 1).is_some_and(|label| label.is_target) { last + 2 } else { last + 1 }
    }

    /// `splitToRows`.
    fn split(&self) -> Vec<Row> {
        let end = if self.pinned_apart { self.pinned_end() } else { 0 };
        let count = self.labels.len();
        let mut rows = vec![];
        if end > 0 {
            rows.push(Row { labels: 0..end, arrangement: Arrangement::Squeezed });
        }
        if self.arrangement != Arrangement::Wrapped {
            if end < count {
                rows.push(Row { labels: end..count, arrangement: self.arrangement });
            }
            return rows;
        }
        // `doSplitToRows`.
        let (mut start, mut length) = (end, 0.);
        for index in end..count {
            let label = self.labels[index].length;
            // Only the first row is split with the title in it, so that the next ones may end beyond the edge.
            let title = if rows.is_empty() { self.title } else { 0. };
            if length + label > self.row_room(rows.len()) - title {
                rows.push(Row { labels: start..index, arrangement: Arrangement::Wrapped });
                (start, length) = (index, 0.);
            }
            length += label - OVERLAP;
        }
        if start < count {
            rows.push(Row { labels: start..count, arrangement: Arrangement::Wrapped });
        }
        rows
    }

    pub fn count(&self) -> usize {
        self.split().len()
    }

    /// `layoutRows`, with the row that scrolls scrolled by `offset`.
    pub fn lay_out(&self, offset: f32) -> RowsLayout {
        let mut layout = RowsLayout { places: vec![], more: None, required: self.room, extent: self.room };
        for (index, row) in self.split().into_iter().enumerate() {
            let labels = &self.labels[row.labels];
            let room = self.row_room(index) - self.title;
            match row.arrangement {
                Arrangement::Wrapped => layout.add(index, self.title, labels.iter().map(|label| (label.length, None))),
                Arrangement::Squeezed => layout.add(index, self.title, squeeze(labels, room).into_iter()),
                Arrangement::Scrolled => self.lay_out_scrolled(index, labels, room, offset, &mut layout),
            }
        }
        layout
    }

    /// `ScrollableTabsRow.layoutTabs`.
    fn lay_out_scrolled(&self, row: usize, labels: &[RowLabel], room: f32, offset: f32, layout: &mut RowsLayout) {
        let required = labels.iter().map(|label| label.length - OVERLAP).sum::<f32>() + OVERLAP;
        let mut extent = room;
        if required > room {
            let more = room - BUTTON_WIDTH + if row == 0 { self.actions.0 } else { -self.actions.1 };
            layout.more = Some((row, more));
            extent = more - self.actions.0;
        }
        (layout.required, layout.extent) = (required, extent);
        let mut start = self.title - offset;
        for label in labels {
            let end = self.title + extent;
            let length = if start + label.length > end { (end - start).max(0.) } else { label.length };
            let shown = if length <= OVERLAP { 0. } else { length };
            layout.places.push(Place { row, along: start..start + shown, insets: None });
            start += length - OVERLAP;
        }
    }

    /// `scrollToSelectedTab`.
    pub fn scrolled_to(&self, selected: usize, offset: f32) -> f32 {
        let scrolled = |row: &Row| row.arrangement == Arrangement::Scrolled;
        let Some(row) = self.split().into_iter().find(scrolled).filter(|row| row.labels.contains(&selected)) else { return offset };
        let before: f32 = self.labels[row.labels.start..selected].iter().map(|label| label.length - OVERLAP).sum();
        let length = self.labels[selected].length;
        let extent = self.lay_out(offset).extent;
        if before <= offset {
            before
        } else if before - offset + length > extent {
            before + length - extent
        } else {
            offset
        }
    }

    /// The length that a label at `place` prefers with the insets it has there.
    pub fn preferred(&self, index: usize, place: &Place) -> f32 {
        let label = &self.labels[index];
        label.length - place.insets.map_or(0., |insets| label.insets.sum() - insets.sum())
    }
}

impl RowsLayout {
    /// Puts labels into `row`, each with its length and what is left of its insets.
    fn add(&mut self, row: usize, title: f32, labels: impl Iterator<Item = (f32, Option<TabInsets>)>) {
        let mut start = title;
        for (length, insets) in labels {
            self.places.push(Place { row, along: start..start + length, insets });
            start += length - OVERLAP;
        }
    }
}

/// `CompressibleTabsRow.layoutTabs`: each label's length in `room`, and its insets if they are less than usual.
fn squeeze(labels: &[RowLabel], room: f32) -> Vec<(f32, Option<TabInsets>)> {
    let count = labels.len();
    let required: f32 = labels.iter().map(|label| label.length).sum();
    let most = room + OVERLAP * (count - 1) as f32;
    if required <= most {
        return labels.iter().map(|label| (label.length, None)).collect();
    }
    // `decreaseInsets`: all by the same, the first ones by what is left over.
    let extra = required - most;
    let (each, over) = ((extra / count as f32).trunc(), extra % count as f32);
    let insets = |(index, label): (usize, &RowLabel)| label.insets.decreased(if (index as f32) < over { each + 1. } else { each });
    let insets: Vec<_> = labels.iter().enumerate().map(insets).collect();
    let shorter = |(label, insets): (&RowLabel, &TabInsets)| label.length - (label.insets.sum() - insets.sum());
    let mut lengths: Vec<_> = labels.iter().zip(&insets).map(shorter).collect();
    if lengths.iter().sum::<f32>() > most {
        lengths = decrease_longest(&lengths, most);
    }
    lengths.into_iter().zip(insets.into_iter().map(Some)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As in the Islands themes, with the button on the right.
    const INSETS: TabInsets = TabInsets { corner_to_text: 12., icon: 4., actions: 2., corner_to_actions: 8. };

    fn rows(arrangement: Arrangement, pinned: usize, lengths: &[f32], room: f32) -> Rows {
        let label = |(index, &length): (usize, &f32)| RowLabel { length, insets: INSETS, pinned: index < pinned, is_target: false };
        let labels = lengths.iter().enumerate().map(label).collect();
        Rows { arrangement, pinned_apart: pinned > 0, room, title: 0., actions: (5., 8.), has_entry: true, labels }
    }

    fn places(rows: &Rows, offset: f32) -> Vec<(usize, Range<f32>)> {
        rows.lay_out(offset).places.into_iter().map(|place| (place.row, place.along)).collect()
    }

    #[test]
    fn insets_give_way_at_the_button_first() {
        let by = |by: f32| INSETS.decreased(by);
        assert_eq!(by(0.), INSETS);
        // 2 beside the button and 2 at the corner behind it.
        assert_eq!(by(4.), TabInsets { actions: 0., corner_to_actions: 6., ..INSETS });
        assert_eq!(by(3.).sum(), INSETS.sum() - 3.);
        assert_eq!(by(9.).sum(), INSETS.sum() - 9.);
        let least = TabInsets { corner_to_text: 4., icon: 2., actions: 0., corner_to_actions: 4. };
        assert_eq!(by(16.), least);
        assert_eq!(by(100.), least);
    }

    #[test]
    fn the_longest_labels_give_way_first() {
        assert_eq!(decrease_longest(&[50., 100., 80.], 200.), [50., 75., 75.]);
        assert_eq!(decrease_longest(&[50., 100., 80.], 201.), [50., 75., 76.]);
        assert_eq!(decrease_longest(&[50., 100., 80.], 100.), [34., 33., 33.]);
        assert_eq!(decrease_longest(&[50., 100., 80.], 230.), [50., 100., 80.]);
    }

    #[test]
    fn a_squeezed_row_fills_its_room() {
        // The button and what is beside it leave 200.
        let room = 200. + BUTTON_WIDTH + 13.;
        let row = rows(Arrangement::Squeezed, 0, &[100., 90., 80.], room);
        assert_eq!(row.count(), 1);
        let layout = row.lay_out(0.);
        assert_eq!(layout.places.last().map(|place| place.along.end), Some(200.));
        assert_eq!(layout.places[0].insets, Some(INSETS.least()));
        // One that fits stays as it is.
        let row = rows(Arrangement::Squeezed, 0, &[100., 90.], room);
        assert_eq!(places(&row, 0.), [(0, 0. ..100.), (0, 99. ..189.)]);
        assert_eq!(row.lay_out(0.).places[0].insets, None);
    }

    #[test]
    fn labels_wrap_into_rows_of_which_the_first_is_shorter() {
        let room = 200. + BUTTON_WIDTH + 13.;
        let row = rows(Arrangement::Wrapped, 0, &[100., 101., 100., 100., 60.], room);
        assert_eq!(places(&row, 0.), [(0, 0. ..100.), (0, 99. ..200.), (1, 0. ..100.), (1, 99. ..199.), (2, 0. ..60.)]);
        let row = rows(Arrangement::Wrapped, 2, &[60., 60., 100., 100.], room);
        assert_eq!(places(&row, 0.), [(0, 0. ..60.), (0, 59. ..119.), (1, 0. ..100.), (1, 99. ..199.)]);
    }

    #[test]
    fn a_label_for_a_dragged_tab_after_the_pinned_ones_is_in_their_row() {
        let mut row = rows(Arrangement::Scrolled, 1, &[60., 60., 60.], 400.);
        assert_eq!(places(&row, 0.).iter().map(|place| place.0).collect::<Vec<_>>(), [0, 1, 1]);
        row.labels[1].is_target = true;
        assert_eq!(places(&row, 0.).iter().map(|place| place.0).collect::<Vec<_>>(), [0, 0, 1]);
    }

    #[test]
    fn the_row_below_the_pinned_tabs_scrolls() {
        let row = rows(Arrangement::Scrolled, 1, &[60., 100., 100., 100.], 250.);
        let layout = row.lay_out(0.);
        // Beside the end of the row, as the other button is above.
        let more = 250. - BUTTON_WIDTH - 8.;
        assert_eq!((layout.more, layout.required, layout.extent), (Some((1, more)), 298., more - 5.));
        assert_eq!(row.scrolled_to(3, 0.), 298. - layout.extent);
        assert_eq!(row.scrolled_to(1, 50.), 0.);
        // The pinned one stays.
        assert_eq!(row.scrolled_to(0, 50.), 50.);
        assert_eq!(places(&row, 50.)[..2], [(0, 0. ..60.), (1, -50. ..50.)]);
        assert_eq!(rows(Arrangement::Scrolled, 1, &[60., 100.], 250.).lay_out(0.).more, None);
    }
}
