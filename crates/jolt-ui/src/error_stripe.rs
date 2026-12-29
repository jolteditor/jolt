// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/stripe/ErrorStripe.java
// - platform/platform-impl/src/com/intellij/ui/stripe/ErrorStripePainter.java
// - platform/platform-impl/src/com/intellij/ui/stripe/Updater.java

//! Marks in the track of a scroll bar (`ErrorStripePainter`): one for each row that has something
//! to show, such as an error in a file of a tree. They are spread over the whole track, whatever part
//! of the rows is in view, and share the room when there are more rows than fit.

use std::collections::BTreeMap;

use gpui::{App, Global};
use jolt_theme::Color;

/// `Updater`'s `setErrorStripeGap`.
const GAP: i32 = 1;
/// The most that `errorStripeMarkMinHeight` counts for.
const MOST_MINIMAL_THICKNESS: i32 = 4;

/// `errorStripeMarkMinHeight`, which the editor's settings have.
struct MarkMinHeight(i32);

impl Global for MarkMinHeight {}

/// Tells the marks how high the settings want them at least.
pub fn set_mark_min_height(height: u32, cx: &mut App) {
    cx.set_global(MarkMinHeight(height as i32));
}

fn minimal_thickness(cx: &App) -> i32 {
    cx.try_global::<MarkMinHeight>().map_or(2, |height| height.0).clamp(1, MOST_MINIMAL_THICKNESS)
}

/// A mark's color, and its layer: where there is no room for all marks, those of the highest show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorStripe {
    pub color: Color,
    pub layer: i32,
}

impl ErrorStripe {
    pub fn new(color: Color, layer: i32) -> Self {
        Self { color, layer }
    }

    /// `compareTo`: higher layers first, then higher colors, as Java's signed `getRGB` has them.
    fn order(&self) -> (std::cmp::Reverse<i32>, std::cmp::Reverse<i32>) {
        let Color { r, g, b, a } = self.color;
        (std::cmp::Reverse(self.layer), std::cmp::Reverse(i32::from_be_bytes([a, r, g, b])))
    }
}

/// Where a mark is in the room of its row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Alignment {
    Top,
    #[default]
    Center,
    Bottom,
    /// As high as the row's room.
    Fill,
}

/// The marks of a number of rows.
#[derive(Clone, Debug, PartialEq)]
pub struct ErrorStripes {
    count: usize,
    marks: BTreeMap<usize, Vec<ErrorStripe>>,
    /// One mark for a row, or as many as there is room for.
    single: bool,
    alignment: Alignment,
    maximal: i32,
}

/// A mark to paint: its top and height in the track, and its color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Mark {
    pub(crate) top: i32,
    pub(crate) height: i32,
    pub(crate) color: Color,
}

impl ErrorStripes {
    /// For `count` rows, with one mark for each row at most.
    pub fn new(count: usize) -> Self {
        Self { count, marks: BTreeMap::new(), single: true, alignment: Alignment::default(), maximal: i32::MAX }
    }

    /// Several marks for a row, under each other as long as there is room.
    pub fn several(mut self) -> Self {
        self.single = false;
        self
    }

    pub fn alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// `setMaximalThickness`: the most room for a row. Without it the rows share the whole track.
    pub fn maximal_thickness(mut self, thickness: i32) -> Self {
        self.maximal = thickness;
        self
    }

    /// `addErrorStripe`: a mark for the row at `index`. A row with one mark keeps the first in order.
    pub fn add(&mut self, index: usize, stripe: ErrorStripe) {
        if index >= self.count {
            return;
        }
        let marks = self.marks.entry(index).or_default();
        if let Err(place) = marks.binary_search_by_key(&stripe.order(), ErrorStripe::order) {
            marks.insert(place, stripe);
        }
        if self.single {
            marks.truncate(1);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.marks.is_empty()
    }

    /// `getErrorStripe`: the mark of a row, the first of them if it has several.
    pub fn stripe(&self, index: usize) -> Option<ErrorStripe> {
        self.marks.get(&index)?.first().copied()
    }

    /// The room of a row, and that of all, in a track of `height` (`updateImage`). A row's room is
    /// less than `least` where several rows share one.
    fn rooms(&self, height: i32, least: i32) -> Rooms {
        if self.count == 0 || height <= 0 {
            return Rooms { shared: false, count: 0, room: 0 };
        }
        let room = (height as usize / self.count) as i32;
        if room < least {
            return Rooms { shared: true, count: (height / least).max(1) as usize, room: least };
        }
        Rooms { shared: false, count: self.count, room: if room > self.maximal { self.maximal.max(least) } else { room } }
    }

    /// The marks in a track of `height`.
    pub(crate) fn layout(&self, height: i32, cx: &App) -> Vec<Mark> {
        let least = minimal_thickness(cx) + GAP;
        let rooms = self.rooms(height, least);
        let mut marks = Vec::new();
        if rooms.count == 0 {
            return marks;
        }
        if rooms.shared {
            let mut shown: BTreeMap<usize, ErrorStripe> = BTreeMap::new();
            for (&index, stripes) in &self.marks {
                let stripe = stripes[0];
                let first = shown.entry(index * rooms.count / self.count).or_insert(stripe);
                if stripe.order() < first.order() {
                    *first = stripe;
                }
            }
            for (place, stripe) in shown {
                self.place(place as i32 * least, least, least, &[stripe], &mut marks);
            }
        } else {
            for (&index, stripes) in &self.marks {
                self.place(index as i32 * rooms.room, rooms.room, least, stripes, &mut marks);
            }
        }
        marks
    }

    /// `SingleValue.paint` and `ComplexValue.paint`: a row's marks in its room.
    fn place(&self, top: i32, room: i32, least: i32, stripes: &[ErrorStripe], marks: &mut Vec<Mark>) {
        let thickness = if self.alignment == Alignment::Fill { room } else { least };
        let count = (room / thickness).clamp(1, stripes.len() as i32);
        let left = (room - thickness * count).max(0);
        let top = top
            + match self.alignment {
                Alignment::Center => left / 2,
                Alignment::Bottom => left,
                Alignment::Top | Alignment::Fill => 0,
            };
        marks.extend((0..count).zip(stripes).map(|(index, stripe)| Mark {
            top: top + index * thickness,
            height: thickness - GAP,
            color: stripe.color,
        }));
    }

    /// `ErrorStripePainter.findIndex`: the row whose room has `y`.
    fn index_at(&self, y: i32, rooms: &Rooms) -> Option<usize> {
        let all = rooms.count as i64 * i64::from(rooms.room);
        if all == 0 || y < 0 {
            return None;
        }
        let index = (self.count as i64 * i64::from(y) / all) as usize;
        (index < self.count).then_some(index)
    }

    /// `Updater.findErrorStripeIndex`: the row whose mark is at `y` in a track of `height`, or just beside it.
    pub(crate) fn marked_at(&self, y: i32, height: i32, cx: &App) -> Option<usize> {
        let rooms = self.rooms(height, minimal_thickness(cx) + GAP);
        [0, 1, -1, 2].into_iter().filter_map(|by| self.index_at(y + by, &rooms)).find(|index| self.marks.contains_key(index))
    }

    /// `findNextIndex`: the next row after `current` with a mark of the highest layer there is, from the top again after the last.
    pub fn next(&self, current: Option<usize>) -> Option<usize> {
        let split = current.filter(|&current| current + 1 < self.count).map_or(0, |current| current + 1);
        self.highest(self.marks.range(split..).chain(self.marks.range(..split)))
    }

    /// `findPreviousIndex`: the same upwards.
    pub fn previous(&self, current: Option<usize>) -> Option<usize> {
        let split = current.filter(|&current| current > 0 && current < self.count).unwrap_or(self.count);
        self.highest(self.marks.range(..split).rev().chain(self.marks.range(split..).rev()))
    }

    fn highest<'a>(&self, marks: impl Iterator<Item = (&'a usize, &'a Vec<ErrorStripe>)>) -> Option<usize> {
        let mut found = (0, None);
        for (&index, stripes) in marks {
            if stripes[0].layer > found.0 {
                found = (stripes[0].layer, Some(index));
            }
        }
        found.1
    }
}

/// How many rooms a track has and how high each is, and whether rows share them.
struct Rooms {
    shared: bool,
    count: usize,
    room: i32,
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    const RED: Color = Color::from_rgb(0xFF0000);
    const YELLOW: Color = Color::from_rgb(0xFFFF00);

    fn places(stripes: &ErrorStripes, height: i32, cx: &TestAppContext) -> Vec<(i32, i32, bool)> {
        cx.read(|cx| stripes.layout(height, cx)).iter().map(|mark| (mark.top, mark.height, mark.color == RED)).collect()
    }

    #[gpui::test]
    fn rows_share_the_track(cx: &mut TestAppContext) {
        let mut stripes = ErrorStripes::new(4);
        stripes.add(1, ErrorStripe::new(RED, 1));
        // 25 for each row, the mark of 2 with its gap in the middle of it.
        assert_eq!(places(&stripes, 100, cx), [(36, 2, true)]);
        assert_eq!(places(&stripes.clone().alignment(Alignment::Top), 100, cx), [(25, 2, true)]);
        assert_eq!(places(&stripes.clone().alignment(Alignment::Bottom), 100, cx), [(47, 2, true)]);
        assert_eq!(places(&stripes.clone().alignment(Alignment::Fill), 100, cx), [(25, 24, true)]);
        assert_eq!(places(&stripes.clone().maximal_thickness(9), 100, cx), [(12, 2, true)]);
        cx.update(|cx| set_mark_min_height(10, cx));
        assert_eq!(places(&stripes, 100, cx), [(35, 4, true)]);
    }

    #[gpui::test]
    fn the_first_in_order_shows_where_rows_share_a_place(cx: &mut TestAppContext) {
        let mut stripes = ErrorStripes::new(100);
        stripes.add(10, ErrorStripe::new(YELLOW, 1));
        stripes.add(11, ErrorStripe::new(RED, 2));
        stripes.add(99, ErrorStripe::new(YELLOW, 1));
        // 10 places of 3 for 10 rows each.
        assert_eq!(places(&stripes, 30, cx), [(3, 2, true), (27, 2, false)]);
        cx.read(|cx| {
            assert_eq!(stripes.marked_at(3, 30, cx), Some(10));
            assert_eq!(stripes.marked_at(15, 30, cx), None);
        });
    }

    #[gpui::test]
    fn several_marks_of_a_row(cx: &mut TestAppContext) {
        let mut stripes = ErrorStripes::new(2).several();
        for (color, layer) in [(YELLOW, 1), (RED, 2), (YELLOW, 1)] {
            stripes.add(0, ErrorStripe::new(color, layer));
        }
        assert_eq!(places(&stripes, 40, cx), [(7, 2, true), (10, 2, false)]);
        assert_eq!(places(&stripes, 10, cx), [(1, 2, true)]);
        assert_eq!(stripes.stripe(0), Some(ErrorStripe::new(RED, 2)));
    }

    #[test]
    fn next_and_previous_go_round() {
        let mut stripes = ErrorStripes::new(10);
        for index in [2, 5, 9] {
            stripes.add(index, ErrorStripe::new(RED, 1));
        }
        stripes.add(6, ErrorStripe::new(YELLOW, 0));
        let next = |from| stripes.next(from).unwrap_or(100);
        assert_eq!([next(None), next(Some(2)), next(Some(5)), next(Some(9))], [2, 5, 9, 2]);
        let previous = |from| stripes.previous(from).unwrap_or(100);
        assert_eq!([previous(None), previous(Some(9)), previous(Some(2)), previous(Some(0))], [9, 5, 9, 9]);
        stripes.add(7, ErrorStripe::new(RED, 3));
        assert_eq!((stripes.next(Some(7)), stripes.previous(Some(2))), (Some(7), Some(7)));
        assert_eq!(ErrorStripes::new(3).next(None), None);
    }
}
