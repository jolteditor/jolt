// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayout.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/ScrollableSingleRowLayout.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayoutStrategy.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowPassInfo.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt (ScrollBarActivityTracker, updateScrollBarModel)

//! Where the labels of tabs go along their row or column: how far it scrolls, which labels are cut off, and which
//! count as hidden.

use std::ops::Range;
use std::time::Duration;

use crate::action_toolbar::BUTTON_WIDTH;

use super::rows::{Place, Rows};

/// `DEADZONE_FOR_DECLARE_TAB_HIDDEN`: a tab cut off by no more than this isn't hidden.
const HIDDEN_DEADZONE: f32 = 10.;
/// `JBTabsImpl.tabHGap`: labels overlap by the border's thickness.
const OVERLAP: f32 = 1.;
/// `Vertical.getAdditionalLength`: the room below the last tab in a column, for the buttons there.
const SIDE_ADDITIONAL_LENGTH: f32 = 32.;
/// `ScrollBarActivityTracker.RELAYOUT_DELAY`.
pub const RELAYOUT_DELAY: Duration = Duration::from_millis(2000);

/// Tabs in a row above or below their content, or in a column beside it.
#[derive(Clone, Debug)]
pub struct SingleRow {
    pub vertical: bool,
    /// The room for the row or column.
    pub room: f32,
    /// Before the first label, with what is on the tabs before it (`TabInfo.foreSideComponent`).
    pub start: f32,
    /// The title before the tabs (`layoutTitle`). It moves the labels, but isn't counted in what they need.
    pub title: f32,
    /// `getActionsInsets` before and after the buttons.
    pub actions: (f32, f32),
    /// The labels' preferred lengths.
    pub labels: Vec<f32>,
    pub buttons: RowButtons,
}

/// The buttons of a row or column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RowButtons {
    /// Those of an editor's tabs: one with the tabs' actions at its end (`JBTabsImpl.entryPointToolbar`), and before it the one that
    /// lists the hidden tabs.
    Editor,
    /// Only the list's, right after the last label.
    List {
        /// `getActionsInsets` on both sides of the buttons.
        across: f32,
        /// The least length of what is on the tabs after the labels (`SingleRowPassInfo.hToolbar`).
        beside: f32,
    },
}

impl SingleRow {
    /// `SingleRowLayoutStrategy.getToFitLength`: the buttons beside a row take their room; those below a column don't.
    fn to_fit(&self) -> f32 {
        match self.buttons {
            _ if self.vertical => self.room - self.start,
            RowButtons::Editor => self.room - BUTTON_WIDTH - self.actions.0 - self.actions.1,
            RowButtons::List { beside, .. } => self.room - beside,
        }
    }

    /// `calculateRequiredLength`.
    pub fn required(&self) -> f32 {
        let labels: f32 = self.labels.iter().map(|&length| self.counted(length)).sum();
        self.start + labels + if self.vertical { SIDE_ADDITIONAL_LENGTH } else { 0. }
    }

    /// `getRequiredLength`: how much of a label counts. Only an editor's tabs leave out what covers the label before.
    fn counted(&self, length: f32) -> f32 {
        if self.buttons == RowButtons::Editor { length - OVERLAP } else { length }
    }

    /// Whether the labels don't fit, which shows the button that lists the hidden ones (`layoutMoreButton`).
    pub fn overflows(&self) -> bool {
        self.required() > self.to_fit()
    }

    /// `getMoreRectAxisSize`: the list button's room in a row, a toolbar of one button (`JBTabsImpl.moreToolbarPreferredSize`).
    fn more(&self) -> f32 {
        if self.vertical { 0. } else { BUTTON_WIDTH }
    }

    /// Where the labels end (`applyTabLayout`).
    pub fn end(&self) -> f32 {
        let beside = match self.buttons {
            RowButtons::Editor => 0.,
            RowButtons::List { across, .. } => across,
        };
        self.to_fit() - if self.overflows() { self.more() + beside } else { 0. }
    }

    /// `SingleRowPassInfo.getScrollExtent`: how much of the length the scroll bar shows.
    pub fn extent(&self) -> f32 {
        if self.vertical {
            return self.room;
        }
        if self.buttons != RowButtons::Editor {
            // The list's button comes right after the labels.
            return if self.overflows() { self.end() - OVERLAP - self.actions.0 } else { self.room };
        }
        let buttons = if self.overflows() { 2. * BUTTON_WIDTH } else { BUTTON_WIDTH };
        self.room - self.actions.1 - buttons - self.actions.0
    }

    /// How far the scroll bar scrolls it.
    pub fn most(&self) -> f32 {
        if self.buttons != RowButtons::Editor {
            // The bar lets it go further than the layout does.
            return self.layout_most();
        }
        if self.overflows() { (self.required() - self.extent()).max(0.) } else { 0. }
    }

    /// `clampScrollOffsetToBounds`: how far the layout lets it go, which is further by what is beside the buttons.
    pub fn layout_most(&self) -> f32 {
        if self.overflows() { self.required() - self.to_fit() + self.more() + self.actions.0 + self.actions.1 } else { 0. }
    }

    /// `doScrollToSelectedTab`. It leaves out what is before the first label, so a tab scrolled to at the end is cut off by it.
    pub fn scrolled_to(&self, selected: usize, offset: f32) -> f32 {
        let before: f32 = self.labels[..selected].iter().map(|&length| self.counted(length)).sum();
        let length = self.counted(self.labels[selected]);
        let beside = if self.buttons == RowButtons::Editor { 0. } else { self.actions.0 + self.actions.1 };
        let most = self.to_fit() - self.more() - beside;
        let position = before - offset;
        let offset = if position < 0. || (position + length > most && length >= most) {
            before
        } else if position + length > most {
            before + length - most
        } else {
            offset
        };
        offset.clamp(0., self.layout_most())
    }

    /// `layoutLabels`: where each label starts and ends; none after the first that doesn't fit.
    pub fn places(&self, offset: f32) -> Vec<Option<Range<f32>>> {
        let (overflows, end) = (self.overflows(), self.end());
        let mut position = self.start + self.title - offset;
        let mut stopped = false;
        let place = |length: &f32| {
            if stopped {
                return None;
            }
            stopped = overflows && position + length > end;
            let cut = if stopped && !self.vertical { end } else { position + length };
            let place = position..cut.max(position);
            position = place.end - OVERLAP;
            Some(place)
        };
        self.labels.iter().map(place).collect()
    }

    /// `isTabHidden`: cut off by more than a little.
    pub fn is_hidden(&self, index: usize, place: Option<&Range<f32>>) -> bool {
        place.is_none_or(|place| place.start < -HIDDEN_DEADZONE || place.end - place.start < self.labels[index] - HIDDEN_DEADZONE)
    }
}

/// `JBTabsImpl.effectiveLayout`.
pub enum TabsLayout {
    Single(SingleRow),
    Rows(Rows),
}

impl TabsLayout {
    pub fn vertical(&self) -> bool {
        matches!(self, Self::Single(row) if row.vertical)
    }

    /// Along the row or column.
    pub fn room(&self) -> f32 {
        match self {
            Self::Single(row) => row.room,
            Self::Rows(rows) => rows.room,
        }
    }

    /// `getActionsInsets` before and after the buttons.
    pub fn actions(&self) -> (f32, f32) {
        match self {
            Self::Single(row) => row.actions,
            Self::Rows(rows) => rows.actions,
        }
    }

    pub fn row_count(&self) -> usize {
        match self {
            Self::Single(_) => 1,
            Self::Rows(rows) => rows.count(),
        }
    }

    /// The same with another length of the rows.
    pub fn row_count_in(&self, room: f32) -> usize {
        match self {
            Self::Single(_) => 1,
            Self::Rows(rows) => Rows { room, ..rows.clone() }.count(),
        }
    }

    /// The row with the button that lists the hidden labels, if there is one (`moreRect`).
    pub fn more(&self) -> Option<usize> {
        match self {
            Self::Single(row) => row.overflows().then_some(0),
            Self::Rows(rows) => rows.lay_out(0.).more.map(|(row, _)| row),
        }
    }

    /// How long the part that scrolls is, and how much of it shows (`LayoutPassInfo`).
    fn lengths(&self) -> (f32, f32) {
        match self {
            Self::Single(row) => (row.required(), row.extent()),
            Self::Rows(rows) => {
                let layout = rows.lay_out(0.);
                (layout.required, layout.extent)
            }
        }
    }

    /// How far the scroll bar scrolls it.
    pub fn most(&self) -> f32 {
        match self {
            Self::Single(row) => row.most(),
            Self::Rows(_) => {
                let (required, extent) = self.lengths();
                (required - extent).max(0.)
            }
        }
    }

    /// How far the layout lets it go. Rows leave that to the scroll bar.
    pub fn layout_most(&self) -> f32 {
        match self {
            Self::Single(row) => row.layout_most(),
            Self::Rows(_) => self.lengths().0,
        }
    }

    pub fn scrolled_to(&self, selected: usize, offset: f32) -> f32 {
        match self {
            Self::Single(row) => row.scrolled_to(selected, offset),
            Self::Rows(rows) => rows.scrolled_to(selected, offset),
        }
    }

    pub fn places(&self, offset: f32) -> Vec<Option<Place>> {
        match self {
            Self::Single(row) => {
                let place = |along| Place { row: 0, along, insets: None };
                row.places(offset).into_iter().map(|along| along.map(place)).collect()
            }
            Self::Rows(rows) => rows.lay_out(offset).places.into_iter().map(Some).collect(),
        }
    }

    /// `isTabHidden`: cut off by more than a little.
    pub fn is_hidden(&self, index: usize, place: Option<&Place>) -> bool {
        match self {
            Self::Single(row) => row.is_hidden(index, place.map(|place| &place.along)),
            Self::Rows(rows) => place.is_none_or(|place| {
                let length = place.along.end - place.along.start;
                place.along.start < -HIDDEN_DEADZONE || length < rows.preferred(index, place) - HIDDEN_DEADZONE
            }),
        }
    }
}

/// `JBTabsImpl.scrollBarModel`, a `BoundedRangeModel`: the value and the extent stay within the maximum, and each is set as far as
/// the others let it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollModel {
    pub maximum: f32,
    pub value: f32,
    pub extent: f32,
}

impl ScrollModel {
    /// `updateScrollBarModel`: takes over how far the layout has scrolled, or as much of it as the extent of the layout
    /// before allows. So a row that shrinks scrolls no further than the bar does (`SingleRow::most`), but one that grows may stay
    /// scrolled as far as its layout lets it, and then its extent is less.
    pub fn update(&mut self, layout: &TabsLayout, offset: f32) -> f32 {
        let (maximum, extent) = layout.lengths();
        self.maximum = maximum;
        self.extent = self.extent.min(self.maximum);
        self.value = offset.min(self.maximum - self.extent).max(0.);
        self.extent = extent.min(self.maximum - self.value);
        self.value
    }
}

/// `JBTabsImpl.groupPinnedFirst` (`editor.keep.pinned.tabs.on.left`): which tabs change
/// places. A pinned one doesn't go before the others: it takes the place of the first that isn't pinned, which takes its.
pub fn pinned_first(pinned: &[bool]) -> Vec<(usize, usize)> {
    let mut swaps = vec![];
    if !crate::advanced_settings::KEEP_PINNED_TABS_ON_LEFT.is_on() {
        return swaps;
    }
    let mut first_other = None;
    for (place, &pinned) in pinned.iter().enumerate() {
        match first_other.as_mut() {
            Some(first) if pinned => {
                swaps.push((*first, place));
                *first += 1;
            }
            None if !pinned => first_other = Some(place),
            _ => {}
        }
    }
    swaps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pinned_tab_changes_places_with_the_first_other_one() {
        assert_eq!(pinned_first(&[true, true, false]), []);
        assert_eq!(pinned_first(&[true, false, false, true]), [(1, 3)]);
        assert_eq!(pinned_first(&[false, true, true]), [(0, 1), (1, 2)]);
    }

    /// Eleven tabs in a frame 800 wide, as IntelliJ lays them out.
    fn row() -> SingleRow {
        let labels = [98., 91., 96., 86., 90., 86., 98., 96., 100., 98., 93.].to_vec();
        SingleRow { vertical: false, room: 720., start: 3., title: 0., actions: (5., 8.), labels, buttons: RowButtons::Editor }
    }

    #[test]
    fn a_row_that_fits_neither_scrolls_nor_cuts() {
        let row = SingleRow { room: 1120., ..row() };
        assert!(!row.overflows());
        assert_eq!(row.most(), 0.);
        assert_eq!(row.scrolled_to(10, 0.), 0.);
        assert_eq!(row.places(0.)[1], Some(100. ..191.));
        assert!((0..11).all(|index| !row.is_hidden(index, row.places(0.)[index].as_ref())));
    }

    #[test]
    fn scrolls_to_the_selected_tab_and_lists_the_hidden_ones() {
        let row = row();
        assert_eq!((row.end(), row.extent()), (655., 655.));
        let offset = row.scrolled_to(9, 0.);
        let places = row.places(offset);
        // Cut off by what is before the first label.
        assert_eq!(places[9].as_ref().map(|place| place.end), Some(655.));
        assert_eq!(places[9].as_ref().map(|place| place.end - place.start), Some(94.));
        assert_eq!(places[10], None);
        let hidden: Vec<_> = (0..11).filter(|&index| row.is_hidden(index, places[index].as_ref())).collect();
        assert_eq!(hidden, [0, 1, 2, 10]);
        // A tab in view stays where it is; one before it comes to the start.
        assert_eq!(row.scrolled_to(6, offset), offset);
        assert_eq!(row.scrolled_to(1, offset), 97.);
    }

    #[test]
    fn a_row_that_grows_stays_scrolled_beyond_its_end() {
        let sized = |room| SingleRow { room, ..row() };
        let mut model = ScrollModel::default();
        let mut show = |room, offset: f32| {
            let (most, extent, row) = (sized(room).most(), sized(room).extent(), TabsLayout::Single(sized(room)));
            (model.update(&row, offset.min(row.layout_most())) - most, extent - model.extent)
        };
        // At its end.
        let end = sized(720.).most();
        assert_eq!(show(720., end), (0., 0.));
        // It can't be scrolled further.
        assert_eq!(show(720., end + 13.), (0., 0.));
        // Wider by 5, then by 100: what is beside the buttons, 5 and 8, stays free.
        assert_eq!(show(725., end), (5., 5.));
        assert_eq!(show(825., end), (13., 13.));
        assert_eq!(show(825., end), (13., 13.));
        // Narrower again it stays where it was.
        assert_eq!(show(720., end), (13. - 105., 0.));
    }

    #[test]
    fn a_column_keeps_the_label_at_its_end_whole() {
        let column = SingleRow {
            vertical: true,
            room: 390.,
            start: 0.,
            title: 0.,
            actions: (4., 4.),
            labels: vec![39.; 12],
            buttons: RowButtons::Editor,
        };
        assert!(column.overflows());
        assert_eq!(column.most(), 12. * 38. + 32. - 390.);
        let places = column.places(0.);
        assert_eq!(places[9], Some(342. ..381.));
        assert_eq!(places[10], Some(380. ..419.));
        assert_eq!(places[11], None);
        assert!(!column.is_hidden(10, places[10].as_ref()));
        assert_eq!(column.scrolled_to(11, 0.), 12. * 38. - 390.);
    }
}
