// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/MultiRowLayout.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayout.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayoutStrategy.java

//! Where tabs put their labels, what is beside them, and the content.

use gpui::{Bounds, Size, bounds, point, size};

use super::layout::{RowButtons, SingleRow, TabsLayout};
use super::rows::{Arrangement, RowLabel, Rows};
use super::{SidePlacement, TabsPosition};
use crate::action_toolbar::{BUTTON_HEIGHT, BUTTON_WIDTH};

/// `JBTabsImpl.tabHGap`.
const OVERLAP: f32 = 1.;
/// `JBTabsImpl.separatorWidth`.
const SEPARATOR: f32 = 1.;
/// `JBTabsImpl.toolbarInset`: `ARC_SIZE` and one more.
const TOOLBAR_INSET: f32 = 5.;
/// `JBTabsImpl.getActionsInsets`: left and right of the buttons in a row, and all around those below a column.
const ROW_BUTTONS: (f32, f32) = (5., 8.);
const COLUMN_BUTTONS: gpui::Edges<f32> = gpui::Edges { top: 4., right: 3., bottom: 4., left: 8. };

/// `centerMoreToolbarPosition`: how far the button in a row is moved to the right.
pub(super) const MORE_SHIFT: f32 = 2.;

type Rect = Bounds<f32>;

/// What the places depend on.
#[derive(Clone, Debug)]
pub(super) struct Arrangements {
    pub size: Size<f32>,
    pub position: TabsPosition,
    pub single_row: bool,
    pub hides_tabs: bool,
    pub side: SidePlacement,
    /// `setFirstTabOffset`.
    pub first_tab: f32,
    /// `TabSideSplitter.sideTabsLimit`.
    pub side_limit: f32,
    /// What each label prefers.
    pub labels: Vec<Size<f32>>,
    /// The one among them for a tab that is dragged over the tabs.
    pub target: Option<usize>,
    /// The title before the tabs (`titleWrapper`).
    pub title: Option<Size<f32>>,
    /// What is before the tabs and after them, with the size it prefers.
    pub before: Option<Size<f32>>,
    pub after: Option<Size<f32>>,
    /// The least that what is after them can be (`getMinimumSize`).
    pub after_least: f32,
}

/// The places, from the corner of the tabs.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Places {
    pub labels: Vec<Option<Rect>>,
    pub title: Option<Rect>,
    /// `LayoutPassInfo.getHeaderRectangle`: the part that counts as the tabs'.
    pub header: Rect,
    /// The line under the tabs.
    pub line: Option<Rect>,
    /// The button that lists the hidden tabs.
    pub more: Option<Rect>,
    pub before: Option<Rect>,
    pub after: Option<Rect>,
    pub separator: Option<Rect>,
    pub content: Rect,
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    bounds(point(x, y), size(width.max(0.), height.max(0.)))
}

impl Arrangements {
    fn is_side(&self) -> bool {
        self.position.is_side()
    }

    /// `computeHeaderFitSize`: how high a row of labels is, or how wide a column.
    pub fn header(&self) -> f32 {
        // One that is dragged over them doesn't count (`getVisibleInfos`).
        let labels = self.labels.iter().enumerate().filter(|(label, _)| Some(*label) != self.target).map(|(_, label)| label);
        if self.is_side() {
            return labels.map(|label| label.width).fold(0., f32::max).min(self.side_limit);
        }
        // `JBTabsImpl.Toolbar.getPreferredSize`: a toolbar on the tabs is as high as they are.
        labels.map(|label| label.height).fold(0., f32::max)
    }

    /// What is above the content or on the tabs, or only beside it.
    fn beside(&self) -> (Option<Size<f32>>, Option<Size<f32>>) {
        if self.side.vertical { (None, None) } else { (self.before, self.after) }
    }

    pub fn layout(&self) -> TabsLayout {
        if !self.single_row && !self.is_side() {
            let label = |label: &Size<f32>| RowLabel { length: label.width, ..Default::default() };
            return TabsLayout::Rows(Rows {
                arrangement: Arrangement::Wrapped,
                pinned_apart: false,
                room: self.size.width,
                title: self.title.map_or(0., |title| title.width),
                actions: ROW_BUTTONS,
                has_entry: false,
                labels: self.labels.iter().map(label).collect(),
            });
        }
        let (before, after) = self.beside();
        let side = self.is_side();
        TabsLayout::Single(SingleRow {
            vertical: side,
            room: if side { self.size.height } else { self.size.width },
            // Only a row is moved by what is before it.
            start: if side { 0. } else { self.first_tab + before.map_or(0., |before| before.width) },
            title: self.title.map_or(0., |title| if side { title.height } else { title.width }),
            actions: if side { (COLUMN_BUTTONS.top, COLUMN_BUTTONS.bottom) } else { ROW_BUTTONS },
            labels: self.labels.iter().map(|label| if side { label.height } else { label.width }).collect(),
            buttons: RowButtons::List {
                across: if side { COLUMN_BUTTONS.left + COLUMN_BUTTONS.right } else { ROW_BUTTONS.0 + ROW_BUTTONS.1 },
                beside: if after.is_some() && !side { self.after_least } else { 0. },
            },
        })
    }

    /// Everything's place, with the labels scrolled by `offset`.
    pub fn places(&self, layout: &TabsLayout, offset: f32) -> Places {
        let mut places = Places::default();
        let (width, height) = (self.size.width, self.size.height);
        if self.hides_tabs {
            self.put_content(rect(0., 0., width, height), &mut places);
            return places;
        }
        let header = self.header();
        match layout {
            TabsLayout::Rows(_) => self.put_rows(layout, header, &mut places),
            TabsLayout::Single(_) if self.is_side() => {
                self.put_column(layout, offset, header, &mut places);
                let x = if self.position == TabsPosition::Left { header } else { 0. };
                self.put_content(rect(x, 0., width - header, height), &mut places);
            }
            TabsLayout::Single(row) => {
                let y = if self.position == TabsPosition::Top { 0. } else { height - header };
                let end = self.put_row(layout, offset, rect(0., y, width, header), &mut places);
                // `Horizontal.getMoreRect` and `centerMoreToolbarPosition`.
                let more = row.overflows().then_some(end + BUTTON_WIDTH);
                let top = if self.position == TabsPosition::Top { 1. } else { y };
                let centered = ((header - BUTTON_HEIGHT) / 2.).trunc();
                places.more = more.map(|_| rect(end + MORE_SHIFT, top + centered, BUTTON_WIDTH, BUTTON_HEIGHT));
                if self.position == TabsPosition::Bottom {
                    self.put_content(rect(0., 0., width, height - header), &mut places);
                } else {
                    self.put_below(header, more.unwrap_or(end), &mut places);
                }
            }
        }
        places.title = self.title.map(|title| self.place_title(title, header));
        // `JBDefaultTabsBorder`: at the first label's end, over all of the width; the content covers it.
        // A first label without any width left still has its height.
        places.line = match self.position {
            _ if self.labels.is_empty() => None,
            TabsPosition::Top => Some(rect(0., header - 1., width, 1.)),
            TabsPosition::Bottom => Some(rect(0., height - 1., width, 1.)),
            _ => places.labels[usize::from(self.target == Some(0) && self.labels.len() > 1)]
                .map(|first| rect(first.origin.x, first.origin.y + first.size.height - 1., first.size.width, 1.)),
        };
        places
    }

    /// `getTitleRect`, and the title in the middle of it (`JBTabsImpl.updateLayout`).
    fn place_title(&self, title: Size<f32>, header: f32) -> Rect {
        let (width, height) = (self.size.width, self.size.height);
        match self.position {
            TabsPosition::Top => rect(0., 0., title.width, header),
            // In rows it goes with the first one, which is the lowest.
            TabsPosition::Bottom => rect(0., height - header, title.width, header),
            TabsPosition::Left => rect(((header - title.width) / 2.).trunc(), 0., title.width, title.height),
            TabsPosition::Right => rect(width - header + ((header - title.width) / 2.).trunc(), 0., title.width, title.height),
        }
    }

    /// `SingleRowLayout.layoutLabels` in a row. Returns where the next one would go.
    fn put_row(&self, layout: &TabsLayout, offset: f32, row: Rect, places: &mut Places) -> f32 {
        let start = self.first_tab + self.beside().0.map_or(0., |before| before.width);
        let along = layout.places(offset);
        let mut end = start + self.title.map_or(0., |title| title.width);
        for place in along {
            let Some(place) = place else {
                places.labels.push(None);
                continue;
            };
            end = place.along.end - OVERLAP;
            // `applyTabLayout`: what is before the tabs cuts them off.
            let from = if self.beside().0.is_some() { place.along.start.max(start) } else { place.along.start };
            let label = rect(from, row.origin.y, place.along.end - from, row.size.height);
            places.labels.push((label.size.width > 0.).then_some(label));
        }
        let first = places.labels.iter().flatten().next().map_or(start, |label| label.origin.x);
        // The empty place of the buttons with the tabs' actions ends it, with what is free after those.
        places.header = rect(first, row.origin.y, end + ROW_BUTTONS.1 - first, row.size.height);
        end
    }

    /// The same in a column, whose buttons are at its bottom.
    fn put_column(&self, layout: &TabsLayout, offset: f32, header: f32, places: &mut Places) {
        let (width, height) = (self.size.width, self.size.height);
        let x = if self.position == TabsPosition::Left { 0. } else { width - header };
        if layout.more().is_some() {
            // `Left.getMoreRect` leaves out the line's pixel.
            let right = COLUMN_BUTTONS.right + if self.position == TabsPosition::Left { 1. } else { 0. };
            let (left, top) = (x + header - BUTTON_WIDTH - right, height - BUTTON_HEIGHT - COLUMN_BUTTONS.bottom);
            places.more = Some(rect(left, top, BUTTON_WIDTH, BUTTON_HEIGHT));
        }
        for (place, preferred) in layout.places(offset).into_iter().zip(&self.labels) {
            let label = place.map(|place| {
                let label = rect(x, place.along.start, header, place.along.end - place.along.start);
                // `Vertical.getLayoutRec`: one that reaches the button by more than that ends before it.
                let covered = places.more.map_or(0., |more| {
                    let (top, bottom) = (more.origin.y.max(label.origin.y), (more.origin.y + more.size.height).min(label.bottom()));
                    bottom - top
                });
                let end = places.more.filter(|_| covered > preferred.height * 0.4).map(|more| more.origin.x - COLUMN_BUTTONS.left);
                end.map_or(label, |end| rect(x, label.origin.y, end - x, label.size.height))
            });
            places.labels.push(label);
        }
        let shown: Vec<_> = places.labels.iter().flatten().collect();
        if let (Some(first), Some(last)) = (shown.first(), shown.last()) {
            // `tabRectangle.width`: up to the end of the button with the tabs' actions, which isn't there.
            let end = x + header - if self.position == TabsPosition::Left { 1. } else { 0. };
            places.header = rect(x, first.origin.y, end - x, last.bottom() - first.origin.y);
        }
    }

    /// `MultiRowLayout.layoutTable`. What goes above the content or on the tabs of a single row doesn't show with several.
    fn put_rows(&self, layout: &TabsLayout, row_height: f32, places: &mut Places) {
        let (width, height) = (self.size.width, self.size.height);
        let rows = layout.row_count() as f32 * row_height;
        let at_top = self.position == TabsPosition::Top;
        for place in layout.places(0.) {
            places.labels.push(place.map(|place| {
                let y = if at_top { place.row as f32 * row_height } else { height - (place.row + 1) as f32 * row_height };
                rect(place.along.start, y, place.along.end - place.along.start, row_height)
            }));
        }
        places.header = rect(0., if at_top { 0. } else { height - rows }, width, rows);
        let content = rect(0., if at_top { rows } else { 0. }, width, height - rows);
        if self.side.vertical { self.put_content(content, places) } else { places.content = content }
    }

    /// `SingleRowLayoutStrategy.Top.layoutComp`: the content under a row of tabs, the labels and their button up to `end`.
    fn put_below(&self, header: f32, end: f32, places: &mut Places) {
        let (width, height) = (self.size.width, self.size.height);
        let content = rect(0., header, width, height - header);
        let (before, after) = self.beside();
        if self.side.vertical {
            return self.put_content(content, places);
        }
        if self.side.on_tabs {
            // A pixel less than the tabs, for their line.
            places.before = before.map(|before| rect(self.first_tab, 0., before.width, header - 1.));
            let x = end + TOOLBAR_INSET;
            places.after = after.map(|_| rect(x, 0., width - self.first_tab - x, header - 1.));
            places.content = content;
            return;
        }
        // What is before the tabs shows only on them.
        let toolbar = after.map_or(0., |after| after.height);
        places.after = after.map(|_| rect(0., header, width, toolbar));
        places.content = rect(0., header + toolbar, width, height - header - toolbar);
    }

    /// `JBTabsImpl.layoutComp`: the content in `room`, with what is above or beside it.
    fn put_content(&self, room: Rect, places: &mut Places) {
        let (x, y, width, height) = (room.origin.x, room.origin.y, room.size.width, room.size.height);
        if self.side.vertical {
            let Some(side) = self.after.filter(|side| side.width > 0.) else {
                places.content = room;
                return;
            };
            let taken = side.width + SEPARATOR;
            let (side_x, content_x) = if self.side.before { (x, x + taken) } else { (x + width - side.width, x) };
            places.after = Some(rect(side_x, y, side.width, height));
            places.content = rect(content_x, y, width - taken, height);
            // `drawToolbarSeparator`.
            let line = if self.side.before { x + side.width } else { side_x - SEPARATOR };
            places.separator = (!self.side.on_tabs && self.hides_tabs).then(|| rect(line, y, SEPARATOR, height));
            return;
        }
        let above = self.before.into_iter().chain(self.after).map(|side| side.height).fold(0., f32::max);
        let before = self.before.map_or(0., |before| if self.after.is_some() { before.width } else { width });
        places.before = self.before.map(|_| rect(x, y, before, above));
        places.after = self.after.map(|_| rect(x + before, y, width - before, above));
        places.content = rect(x, y + above, width, height - above);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tabs 400 by 120 whose labels have these widths.
    fn tabs(labels: &[f32]) -> Arrangements {
        Arrangements {
            size: size(400., 120.),
            position: TabsPosition::Top,
            single_row: true,
            hides_tabs: false,
            side: SidePlacement::default(),
            first_tab: 3.,
            side_limit: 300.,
            labels: labels.iter().map(|&width| size(width, 29.)).collect(),
            target: None,
            title: None,
            before: None,
            after: None,
            after_least: 0.,
        }
    }

    /// The places as in a dump of IntelliJ's components: "x,y widthxheight".
    fn written(rect: Rect) -> String {
        format!("{},{} {}x{}", rect.origin.x, rect.origin.y, rect.size.width, rect.size.height)
    }

    fn placed(tabs: &Arrangements, offset: f32) -> (Vec<String>, Places) {
        let places = tabs.places(&tabs.layout(), offset);
        (places.labels.iter().flatten().map(|&label| written(label)).collect(), places)
    }

    /// As `RJbTabs4` recorded them, with icons: "Title", "Tab 1", "Tab 2 longer" and so on.
    #[test]
    fn a_title_moves_the_tabs() {
        let few = Arrangements { title: Some(size(58., 28.)), ..tabs(&[80., 124., 82.]) };
        let (labels, places) = placed(&few, 0.);
        assert_eq!(
            (labels, written(places.title.unwrap())),
            (vec!["61,0 80x29".into(), "140,0 124x29".into(), "263,0 82x29".into()], "0,0 58x29".into())
        );
        // It isn't counted in what the tabs need, so the last one may end beyond the edge.
        let (labels, places) = placed(
            &Arrangements {
                size: size(380., 120.),
                ..Arrangements { labels: vec![size(80., 29.), size(124., 29.), size(82., 29.), size(82., 29.)], ..few.clone() }
            },
            0.,
        );
        assert_eq!((&*labels[3], places.more), ("344,0 82x29", None));
        let many = Arrangements { title: few.title, ..tabs(&MANY) };
        let (labels, places) = placed(&many, 0.);
        assert_eq!((labels.len(), &*labels[3], written(places.more.unwrap())), (4, "344,0 17x29", "362,3 26x24".into()));
        // All rows start after it, but only the first is split with it.
        let (labels, _) = placed(&Arrangements { single_row: false, size: size(400., 160.), ..many }, 0.);
        assert_eq!((&*labels[0], &*labels[3], &*labels[6], &*labels[7]), ("58,0 80x29", "58,29 82x29", "343,29 81x29", "58,58 124x29"));
        for (position, title, label) in
            [(TabsPosition::Left, "33,0 58x28", "0,28 124x29"), (TabsPosition::Right, "309,0 58x28", "276,28 124x29")]
        {
            let (labels, places) = placed(&Arrangements { position, size: size(400., 160.), ..few.clone() }, 0.);
            assert_eq!((&*labels[0], written(places.title.unwrap()).as_str()), (label, title));
        }
    }

    /// The label for a tab that is dragged in moves the others, but the column is no wider for it.
    #[test]
    fn a_tab_dragged_in_has_a_label_among_them() {
        let row = Arrangements { target: Some(1), ..tabs(&[80., 114., 124., 82.]) };
        let (labels, places) = placed(&row, 0.);
        assert_eq!((&*labels[1], &*labels[2], &*labels[3]), ("82,0 114x29", "195,0 124x29", "318,0 43x29"));
        assert!(places.more.is_some());
        let column = Arrangements { position: TabsPosition::Left, target: Some(0), ..tabs(&[150., 80., 124.]) };
        let (labels, places) = placed(&column, 0.);
        assert_eq!((&*labels[0], written(places.line.unwrap())), ("0,0 124x29", "0,56 124x1".into()));
    }

    const FEW: [f32; 3] = [60., 104., 62.];
    const MANY: [f32; 9] = [80., 124., 82., 82., 124., 82., 81., 124., 82.];

    #[test]
    fn a_toolbar_goes_on_the_tabs_or_beside_the_content() {
        let toolbar = size(66., 34.);
        let with = |vertical, on_tabs, before, after| {
            let side = SidePlacement { vertical, on_tabs, before };
            let (labels, places) = placed(&Arrangements { side, after: Some(after), ..tabs(&FEW) }, 0.);
            assert_eq!(labels, ["3,0 60x29", "62,0 104x29", "165,0 62x29"]);
            (written(places.after.unwrap()), written(places.content))
        };
        let places = |after: &str, content: &str| (after.to_string(), content.to_string());
        assert_eq!(with(false, true, true, toolbar), places("231,0 166x28", "0,29 400x91"));
        assert_eq!(with(false, false, true, toolbar), places("0,29 400x34", "0,63 400x57"));
        assert_eq!(with(true, true, true, size(38., 0.)), places("0,29 38x91", "39,29 361x91"));
        let side = SidePlacement { vertical: true, on_tabs: false, before: false };
        let hidden = Arrangements { side, hides_tabs: true, after: Some(size(38., 0.)), ..tabs(&FEW) };
        let (labels, places) = placed(&hidden, 0.);
        assert_eq!((labels.len(), places.line), (0, None));
        assert_eq!((written(places.after.unwrap()), written(places.content)), ("362,0 38x120".into(), "0,0 361x120".into()));
    }

    #[test]
    fn components_go_around_the_tabs() {
        let around = Arrangements { before: Some(size(60., 20.)), after: Some(size(116., 34.)), after_least: 80., ..tabs(&FEW) };
        let (labels, places) = placed(&around, 0.);
        assert_eq!(labels, ["63,0 60x29", "122,0 104x29", "225,0 62x29"]);
        assert_eq!((written(places.before.unwrap()), written(places.after.unwrap())), ("3,0 60x28".into(), "291,0 106x28".into()));
        // The first ones are cut off where the component before them ends, and still leave their line.
        let crowded =
            Arrangements { labels: [76., 120., 78., 78., 120., 78., 77., 120., 78.].map(|width| size(width, 29.)).to_vec(), ..around };
        let (labels, places) = placed(&crowded, 269.);
        assert_eq!(labels, ["63,0 3x29", "65,0 78x29", "142,0 120x29", "261,0 20x29"]);
        assert_eq!((written(places.more.unwrap()), written(places.after.unwrap())), ("282,3 26x24".into(), "311,0 86x28".into()));
        assert_eq!(places.line.map(written).as_deref(), Some("0,28 400x1"));
    }

    #[test]
    fn a_row_ends_at_the_button_for_the_hidden_tabs() {
        let (labels, places) = placed(&tabs(&MANY), 0.);
        assert_eq!(labels, ["3,0 80x29", "82,0 124x29", "205,0 82x29", "286,0 75x29"]);
        assert_eq!(written(places.more.unwrap()), "362,3 26x24");
        let below = Arrangements { position: TabsPosition::Bottom, ..tabs(&FEW) };
        let (labels, places) = placed(&below, 0.);
        assert_eq!(labels[0], "3,91 60x29");
        assert_eq!((written(places.content), places.line.map(written)), ("0,0 400x91".into(), Some("0,119 400x1".into())));
    }

    #[test]
    fn more_rows_go_up_from_the_bottom() {
        let rows = Arrangements { single_row: false, size: size(400., 160.), ..tabs(&MANY) };
        let (labels, places) = placed(&rows, 0.);
        assert_eq!((&*labels[3], &*labels[4], &*labels[8]), ("283,0 82x29", "0,29 124x29", "123,58 82x29"));
        assert_eq!(written(places.content), "0,87 400x73");
        let (labels, places) = placed(&Arrangements { position: TabsPosition::Bottom, ..rows }, 0.);
        assert_eq!((&*labels[0], &*labels[4], &*labels[8]), ("0,131 80x29", "0,102 124x29", "123,73 82x29"));
        assert_eq!(written(places.content), "0,0 400x73");
    }

    #[test]
    fn a_column_is_as_wide_as_its_widest_tab_or_as_it_may_be() {
        let left = Arrangements { position: TabsPosition::Left, size: size(400., 160.), ..tabs(&MANY) };
        let (labels, places) = placed(&left, 0.);
        assert_eq!((&*labels[0], &*labels[1], &*labels[4], &*labels[5]), ("0,0 124x29", "0,28 124x29", "0,112 124x29", "0,140 86x29"));
        assert_eq!((written(places.content), written(places.more.unwrap())), ("124,0 276x160".into(), "94,132 26x24".into()));
        assert_eq!(places.line.map(written).as_deref(), Some("0,28 124x1"));
        let right = Arrangements { position: TabsPosition::Right, ..left };
        let (labels, places) = placed(&right, 0.);
        assert_eq!((&*labels[0], written(places.content)), ("276,0 124x29", "0,0 276x160".into()));
        let (labels, places) = placed(&Arrangements { side_limit: 90., ..right }, 0.);
        assert_eq!((&*labels[0], written(places.content)), ("310,0 90x29", "0,0 310x160".into()));
    }
}
