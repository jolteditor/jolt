// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/tabs/TabsUtil.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/TabLabel.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/MultiRowLayout.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayout.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayoutStrategy.java
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsUICustomization.kt

//! A tab that is dragged over the tabs from elsewhere: where it goes among them, and the place that they make for it.

use gpui::{AnyElement, Bounds, Context, Hsla, IntoElement as _, Pixels, Point, SharedString, Size, Styled as _, Window, div, point, px};

use super::{JbTabs, TabInfo};
use crate::Theme;

/// `TabsUtil.UNSCALED_DROP_TOLERANCE`: how far beside a row a tab still drops into it.
pub const DROP_TOLERANCE: f32 = 15.;

/// The part of the content that a tab is dropped on, which tells a split at that side from a tab among the others.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DropSide {
    Center,
    Left,
    Right,
    Top,
    Bottom,
}

impl DropSide {
    /// `TabsUtil.getDropSideFor`: `bounds` is cut into four trapezoids along its sides and a center. The registry key
    /// `ide.tabbedPane.dragToSplitRatio` is 0.2.
    pub fn at(position: Point<Pixels>, bounds: Bounds<Pixels>) -> Option<Self> {
        let by = position - bounds.origin;
        let (x, y) = (by.x / bounds.size.width, by.y / bounds.size.height);
        let sides = [(1. - x, Self::Right), (x, Self::Left), (1. - y, Self::Bottom), (y, Self::Top)];
        let nearest = sides.into_iter().min_by(|a, b| a.0.total_cmp(&b.0));
        bounds.contains(&position).then(|| nearest.filter(|(distance, _)| *distance < 0.2).map_or(Self::Center, |(_, side)| side))
    }

    /// `TabsUtil.updateBoundsWithDropSide`.
    pub fn part(self, bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        let mut part = bounds;
        let half = bounds.size.map(|length| (length / 2.).floor());
        match self {
            Self::Center => {}
            Self::Left => part.size.width = half.width,
            Self::Top => part.size.height = half.height,
            Self::Right => (part.origin.x, part.size.width) = (bounds.origin.x + half.width, bounds.size.width - half.width),
            Self::Bottom => (part.origin.y, part.size.height) = (bounds.origin.y + half.height, bounds.size.height - half.height),
        }
        part
    }
}

/// `JBUI.CurrentTheme.DragAndDrop.Area.BACKGROUND`.
pub fn drop_area_background(theme: &Theme) -> Hsla {
    theme.color_or("DragAndDrop.areaBackground", if theme.is_dark() { 0x404A57 } else { 0x3D7DCC })
}

/// The label that shows where a dragged tab would go (`TabLabel.paint`), rounded as with `isRoundedTabDuringDrag`.
pub fn drop_label(size: Size<Pixels>, theme: &Theme) -> gpui::Div {
    /// `getDropTargetTopOffset`, `getDropTargetBottomOffset`.
    const TOP: Pixels = px(6.);
    const BOTTOM: Pixels = px(6. * 2. + 1.);
    let radius = crate::current_theme::main_toolbar::button_radius(theme);
    let area = div().w(size.width).h(size.height - BOTTOM).mt(TOP).rounded(radius).bg(drop_area_background(theme));
    gpui::ParentElement::child(div().w(size.width).h(size.height), area)
}

/// How labels are laid out, for what is dropped on them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DropLayout {
    Row,
    Column,
    /// `MultiRowLayout`.
    Rows,
}

/// The labels as something is dropped on them, from the corner of the tabs.
#[derive(Debug)]
pub struct DropLabels {
    pub layout: DropLayout,
    /// Where each label is, the one for the dragged tab among them.
    pub labels: Vec<Option<Bounds<f32>>>,
    pub target: Option<usize>,
    /// `LayoutPassInfo.getHeaderRectangle`: the part that counts as the tabs'.
    pub header: Bounds<f32>,
    /// `moreRect` and `entryPointRect`.
    pub buttons: Vec<Bounds<f32>>,
    pub size: Size<f32>,
}

impl DropLabels {
    /// `JBTabsImpl.getDropIndexFor`: before which tab, not counting the label for the dragged one, a drop at a point goes.
    pub fn index(&self, at: Point<f32>) -> Option<usize> {
        let label = if self.layout == DropLayout::Rows {
            // `MultiRowLayout.getDropIndexFor`: beside the rows, but not far, is in them.
            [0., DROP_TOLERANCE, -DROP_TOLERANCE].into_iter().find_map(|by| self.label_in_rows(point(at.x, at.y + by)))
        } else {
            self.label_at(self.adjusted(at))
        };
        match label {
            Some(label) => Some(if self.target.is_some_and(|target| target < label) { label - 1 } else { label }),
            None => self.is_after_last(at).then(|| self.labels.len() - usize::from(self.target.is_some())),
        }
    }

    /// `adjustDropPoint`: beside the row, but not far, is in it.
    fn adjusted(&self, at: Point<f32>) -> Point<f32> {
        let near = |at: f32, start: f32, size: f32| {
            let is_near = at >= start - DROP_TOLERANCE && at <= start + size + DROP_TOLERANCE;
            if is_near { start + (size / 2.).trunc() } else { at }
        };
        let header = self.header;
        match self.layout {
            DropLayout::Column => point(near(at.x, header.origin.x, header.size.width), at.y),
            _ => point(at.x, near(at.y, header.origin.y, header.size.height)),
        }
    }

    fn label_at(&self, at: Point<f32>) -> Option<usize> {
        self.labels.iter().position(|label| label.is_some_and(|label| contains(label, at)))
    }

    /// `MultiRowLayout.doGetDropIndexFor`: the label at a point, or the one that a tab dropped between two or behind a row goes
    /// before.
    fn label_in_rows(&self, at: Point<f32>) -> Option<usize> {
        if let Some(label) = self.label_at(at) {
            return Some(label);
        }
        let rows = self.header.origin.y..self.header.origin.y + self.header.size.height;
        if !rows.contains(&at.y) || self.is_over_button(at) {
            return None;
        }
        let next = |(label, pair): (usize, &[Option<Bounds<f32>>])| {
            let &[Some(first), Some(second)] = pair else { return None };
            let is_between = first.right() < at.x && second.origin.x > at.x && first.origin.y < at.y && second.bottom() > at.y;
            let is_behind = first.origin.y != second.origin.y && (first.origin.y..=first.bottom()).contains(&at.y) && first.right() <= at.x;
            if is_between { Some(label) } else { is_behind.then_some(label + 1) }
        };
        self.labels.windows(2).enumerate().find_map(next)
    }

    fn is_over_button(&self, at: Point<f32>) -> bool {
        self.buttons.iter().any(|&button| contains(button, at))
    }

    /// `isAfterLastTab`: in the rest of the row, but not over its buttons.
    fn is_after_last(&self, at: Point<f32>) -> bool {
        let last = (0..self.labels.len()).rev().find(|&label| Some(label) != self.target);
        let Some(last) = last.and_then(|last| self.labels[last]).filter(|last| last.size.width > 0. && last.size.height > 0.) else {
            return false;
        };
        if self.is_over_button(at) {
            return false;
        }
        let beside = |start: f32, end: f32| start - DROP_TOLERANCE..end + DROP_TOLERANCE;
        if self.layout == DropLayout::Column {
            return (last.bottom()..self.size.height).contains(&at.y) && beside(last.origin.x, last.right()).contains(&at.x);
        }
        (last.right()..self.size.width).contains(&at.x) && beside(last.origin.y, last.bottom()).contains(&at.y)
    }
}

/// `Rectangle.contains`.
fn contains(rect: Bounds<f32>, at: Point<f32>) -> bool {
    (rect.origin.x..rect.right()).contains(&at.x) && (rect.origin.y..rect.bottom()).contains(&at.y)
}

/// `JBTabsImpl.dropInfo`: a tab that is dragged over the tabs.
pub(super) struct Dropping {
    pub tab: TabInfo,
    /// `dropInfoIndex`: before which of the tabs it would go.
    pub index: Option<usize>,
    /// `dropSide`: where it isn't over the tabs, or there is no other.
    pub side: Option<DropSide>,
}

impl Dropping {
    /// Where its label goes among those of the tabs `ids`.
    pub fn place(&self, ids: &[SharedString]) -> Option<usize> {
        label_place(self.index, ids.len(), ids.iter().position(|id| id == self.tab.id()))
    }
}

/// `JBTabsImpl.updateLayout`: where the label for the dragged tab goes among `count` others, which is dropped before the one at `index`
/// (`dropInfoIndex`). At the end if it doesn't go among them; nowhere if the one at `same` is the same tab and would stay in its place.
pub fn label_place(index: Option<usize>, count: usize, same: Option<usize>) -> Option<usize> {
    match index.filter(|&index| index < count) {
        Some(index) => same.is_none_or(|same| index != same && index != same + 1).then_some(index),
        None => same.is_none_or(|same| index.is_some() && same + 1 != count).then_some(count),
    }
}

impl JbTabs {
    /// `startDropOver` and `processDropOver`: a tab, maybe one of these, is dragged over them, at a point of the window. They make room
    /// where it would go. The owner tells where the pointer goes, and [when it is over](Self::reset_drop_over).
    pub fn drop_over(&mut self, tab: &TabInfo, at: Point<Pixels>, cx: &mut Context<Self>) {
        let index = self.laid_out.as_ref().and_then(|laid_out| {
            let at = (at - laid_out.bounds.origin).map(f32::from);
            laid_out.drop_labels().index(at)
        });
        let has_others = self.shown().iter().any(|&shown| self.tabs[shown].id() != tab.id());
        let bounds = self.laid_out.as_ref().map(|laid_out| laid_out.bounds);
        let side = match index {
            _ if !has_others => Some(DropSide::Center),
            Some(_) => None,
            None => bounds.and_then(|bounds| DropSide::at(at, bounds)),
        };
        let is_same =
            self.dropping.as_ref().is_some_and(|before| before.tab.id() == tab.id() && (before.index, before.side) == (index, side));
        if !is_same {
            self.dropping = Some(Dropping { tab: tab.clone(), index, side });
            cx.notify();
        }
    }

    /// `resetDropOver`: it left, or was dropped.
    pub fn reset_drop_over(&mut self, cx: &mut Context<Self>) {
        if self.dropping.take().is_some() {
            cx.notify();
        }
    }

    /// `dropInfoIndex`: before which of the tabs that show the one dragged over them would go.
    pub fn drop_index(&self) -> Option<usize> {
        self.dropping.as_ref()?.index
    }

    /// `dropSide`: where the one dragged over them is while that isn't among the tabs.
    pub fn drop_side(&self) -> Option<DropSide> {
        self.dropping.as_ref()?.side
    }

    /// The picture that `startDropOver` gives a tab dragged over these: its label as these would show it, and how large that is.
    pub fn dragged_label(&self, tab: &TabInfo, window: &Window, cx: &Context<Self>) -> (Size<Pixels>, AnyElement) {
        let geometry = Self::geometry(tab, window, cx);
        let size = gpui::size(geometry.width.min(super::label::MAX_PINNED_WIDTH), geometry.height);
        let rect = Bounds::new(point(0., 0.), size.map(f32::from));
        let label = self.draw_label(tab, &geometry, rect, false, false, window, cx);
        (size, gpui::ParentElement::child(div().relative().w(size.width).h(size.height), label).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use gpui::{bounds, size};

    use super::*;

    fn labels(layout: DropLayout, labels: &[(f32, f32, f32)], target: Option<usize>, header: Bounds<f32>) -> DropLabels {
        let labels = labels.iter().map(|&(x, y, width)| Some(bounds(point(x, y), size(width, 29.)))).collect();
        DropLabels { layout, labels, target, header, buttons: vec![], size: size(400., 160.) }
    }

    /// As `startDropOver` and `processDropOver` told in IntelliJ.
    #[test]
    fn a_tab_goes_before_the_label_that_it_is_over() {
        // The dragged one's label is before all.
        let header = bounds(point(3., 0.), size(397., 29.));
        let row = labels(DropLayout::Row, &[(3., 0., 114.), (116., 0., 80.), (195., 0., 124.), (318., 0., 43.)], Some(0), header);
        let index = |x, y| row.index(point(x, y));
        assert_eq!([index(2., 14.), index(66., 14.), index(150., 14.), index(250., 14.)], [None, Some(0), Some(0), Some(1)]);
        // A little above or below is still in the row, and the rest of it is after the last one.
        assert_eq!([index(30., 44.), index(30., 45.), index(150., -15.), index(150., -16.)], [Some(0), None, Some(0), None]);
        assert_eq!([index(399., 14.), index(399., 43.), index(399., 44.), index(400., 14.)], [Some(3), Some(3), None, None]);
        let column =
            labels(DropLayout::Column, &[(0., 0., 124.), (0., 28., 124.), (0., 56., 124.)], None, bounds(point(0., 0.), size(123., 85.)));
        let index = |x, y| column.index(point(x, y));
        assert_eq!([index(30., 40.), index(130., 40.), index(140., 40.), index(30., 150.)], [Some(1), Some(1), None, Some(3)]);
    }

    #[test]
    fn behind_a_row_is_before_the_first_of_the_next() {
        let labels = labels(
            DropLayout::Rows,
            &[(0., 0., 80.), (79., 0., 124.), (202., 0., 82.), (0., 29., 82.), (81., 29., 124.), (0., 58., 124.), (123., 58., 82.)],
            None,
            bounds(point(0., 0.), size(400., 87.)),
        );
        let index = |x, y| labels.index(point(x, y));
        assert_eq!([index(120., 14.), index(390., 14.), index(390., 40.), index(120., 70.)], [Some(1), Some(3), Some(5), Some(5)]);
        // The row above is nearer than the content.
        assert_eq!([index(30., 100.), index(390., 95.), index(390., 101.), index(390., 102.)], [Some(5), Some(7), Some(7), None]);
    }

    #[test]
    fn one_of_the_tabs_makes_no_room_where_it_is() {
        let ids = ["0", "1", "2"].map(SharedString::from);
        let place = |id: &str, index| Dropping { tab: TabInfo::new(id.to_string(), "Tab"), index, side: None }.place(&ids);
        assert_eq!([place("1", Some(0)), place("1", Some(1)), place("1", Some(2)), place("1", Some(3))], [Some(0), None, None, Some(3)]);
        assert_eq!([place("1", None), place("2", Some(3)), place("new", Some(1)), place("new", None)], [None, None, Some(1), Some(3)]);
    }

    #[test]
    fn the_sides_of_the_content_are_cut_at_an_angle() {
        let bounds = bounds(point(px(0.), px(0.)), size(px(400.), px(160.)));
        let side = |x: f32, y: f32| DropSide::at(point(px(x), px(y)), bounds);
        assert_eq!([side(2., 14.), side(366., 14.), side(200., 155.)], [DropSide::Left, DropSide::Right, DropSide::Bottom].map(Some));
        assert_eq!([side(200., 80.), side(200., 160.)], [Some(DropSide::Center), None]);
    }
}
